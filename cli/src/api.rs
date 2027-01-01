use crate::cache::{utc_today, IdCache};
use crate::models::{json_number, json_string, json_tags, DiscoverHit, LookupRecord};
use crate::parse::{handle_key, normalize_handle};
use crate::tier::tier_label;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, OnceCell, Semaphore};
use tokio::time::{sleep, Instant};

const API_BASE: &str = "https://api.sorsa.io/v1/accounts";
const PROFILE_BASE: &str = "https://app.sorsa.io/profile/";
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
const LIVE_SPACING_FLOOR_MS: u64 = 150;
const MAX_ADAPTIVE_SPACING_MS: u64 = 2_000;
const RECOVER_AFTER_SUCCESSES: u32 = 12;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("rate limited or forbidden too many times (HTTP {0})")]
    HardStop(u16),
    #[error("request budget exhausted ({0})")]
    Budget(u64),
    #[error("rate limited (HTTP {0})")]
    RateLimited(u16),
    #[error("token expired, provide a new one")]
    TokenExpired,
    #[error("account search quota exhausted")]
    QuotaExhausted,
    #[error("HTTP {0}")]
    Http(u16),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupPath {
    /// Cache ids, skip suggest when possible, share the daily data_date.
    Fast,
    /// Always suggest + account + histories, matching the original request pattern.
    Slow,
    /// One `search` request per handle. The score date comes from one histories call per run.
    Search,
}

#[derive(Debug, Clone, Default)]
pub struct RequestStats {
    pub total: u64,
    pub suggest: u64,
    pub account: u64,
    pub histories: u64,
    pub http_429: u64,
}

#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    semaphore: Arc<Semaphore>,
    floor_spacing_ms: u64,
    current_spacing_ms: Arc<AtomicU64>,
    last_start: Arc<Mutex<Instant>>,
    consecutive_blocks: Arc<AtomicU32>,
    consecutive_successes: Arc<AtomicU32>,
    max_retries: u32,
    hard_stop_after: u32,
    api_base: String,
    cache: Option<Arc<IdCache>>,
    path: LookupPath,
    data_date: Arc<OnceCell<Option<String>>>,
    data_date_lock: Arc<Mutex<()>>,
    stats_total: Arc<AtomicU64>,
    stats_suggest: Arc<AtomicU64>,
    stats_account: Arc<AtomicU64>,
    stats_histories: Arc<AtomicU64>,
    budget: Option<u64>,
    skipped_fresh: Arc<AtomicU64>,
    scores: Option<Arc<crate::scores::ScoreStore>>,
    skip_if_fresh: bool,
    stats_429: Arc<AtomicU64>,
    soft_limit: bool,
    hourly_budget: Option<u64>,
    hour_starts: Arc<Mutex<Vec<Instant>>>,
    burst_guard: bool,
    burst_limit: usize,
    burst_window: Duration,
    burst_starts: Arc<Mutex<Vec<Instant>>>,
    long_limit: bool,
    auth_cookie: Option<String>,
}

#[derive(Debug)]
enum Fetched {
    Json(Value),
    NotFound,
    BadRequest,
}

impl ApiClient {
    pub fn new(concurrency: usize, spacing_ms: u64) -> Result<Self> {
        let base = std::env::var("SORSA_API_BASE").unwrap_or_else(|_| API_BASE.to_string());
        Self::with_base(&base, concurrency, spacing_ms)
    }

    pub fn with_base(api_base: &str, concurrency: usize, spacing_ms: u64) -> Result<Self> {
        let timeout = std::env::var("SORSA_HTTP_TIMEOUT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_secs(30));
        Self::with_options(api_base, concurrency, spacing_ms, timeout)
    }

    pub fn with_options(
        api_base: &str,
        concurrency: usize,
        spacing_ms: u64,
        timeout: Duration,
    ) -> Result<Self> {
        let api_base = api_base.trim_end_matches('/').to_string();
        let live_host = api_base.contains("api.sorsa.io");
        let spacing_ms = clamp_spacing_ms(&api_base, spacing_ms);
        let http = Client::builder()
            .user_agent("sorsa-lens/1.0 (+https://github.com/Sorosjenaka/Sorsa)")
            .timeout(timeout)
            .build()
            .context("build HTTP client")?;
        Ok(Self {
            http,
            semaphore: Arc::new(Semaphore::new(concurrency.max(1))),
            floor_spacing_ms: spacing_ms,
            current_spacing_ms: Arc::new(AtomicU64::new(spacing_ms)),
            last_start: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1))),
            consecutive_blocks: Arc::new(AtomicU32::new(0)),
            consecutive_successes: Arc::new(AtomicU32::new(0)),
            max_retries: 4,
            hard_stop_after: 6,
            api_base,
            cache: None,
            path: LookupPath::Fast,
            data_date: Arc::new(OnceCell::new()),
            data_date_lock: Arc::new(Mutex::new(())),
            stats_total: Arc::new(AtomicU64::new(0)),
            stats_suggest: Arc::new(AtomicU64::new(0)),
            stats_account: Arc::new(AtomicU64::new(0)),
            stats_histories: Arc::new(AtomicU64::new(0)),
            budget: None,
            skipped_fresh: Arc::new(AtomicU64::new(0)),
            scores: None,
            skip_if_fresh: true,
            stats_429: Arc::new(AtomicU64::new(0)),
            soft_limit: false,
            hourly_budget: None,
            hour_starts: Arc::new(Mutex::new(Vec::new())),
            burst_guard: live_host,
            burst_limit: 10,
            burst_window: Duration::from_secs(30),
            burst_starts: Arc::new(Mutex::new(Vec::new())),
            long_limit: false,
            auth_cookie: None,
        })
    }

    pub fn with_auth_cookie(mut self, cookie: Option<String>) -> Self {
        self.auth_cookie = cookie.filter(|value| !value.is_empty());
        self
    }

    pub fn has_auth(&self) -> bool {
        self.auth_cookie.is_some()
    }

    pub fn with_burst_guard(mut self, enabled: bool) -> Self {
        self.burst_guard = enabled;
        self
    }

    pub fn with_burst_limits(mut self, limit: usize, window: Duration) -> Self {
        self.burst_limit = limit.max(1);
        self.burst_window = window;
        self
    }

    pub fn with_long_limit(mut self, long_limit: bool) -> Self {
        self.long_limit = long_limit;
        self
    }

    pub fn with_soft_limit(mut self, soft_limit: bool) -> Self {
        self.soft_limit = soft_limit;
        self
    }

    pub fn with_hourly_budget(mut self, hourly_budget: Option<u64>) -> Self {
        self.hourly_budget = hourly_budget;
        self
    }

    pub fn blocks_seen(&self) -> u64 {
        self.stats_429.load(Ordering::SeqCst)
    }

    pub fn with_budget(mut self, budget: Option<u64>) -> Self {
        self.budget = budget;
        self
    }

    pub fn with_scores(
        mut self,
        scores: Arc<crate::scores::ScoreStore>,
        skip_if_fresh: bool,
    ) -> Self {
        self.scores = Some(scores);
        self.skip_if_fresh = skip_if_fresh;
        self
    }

    pub fn skipped_fresh(&self) -> u64 {
        self.skipped_fresh.load(Ordering::SeqCst)
    }

    pub fn reset_after_limit(&self) {
        self.consecutive_blocks.store(0, Ordering::SeqCst);
        let current = self.current_spacing_ms.load(Ordering::SeqCst);
        let slowed = current.saturating_mul(2).max(self.floor_spacing_ms);
        self.current_spacing_ms.store(slowed, Ordering::SeqCst);
    }

    pub fn flush_scores(&self) -> Result<()> {
        if let Some(scores) = &self.scores {
            scores.flush()?;
        }
        Ok(())
    }

    pub fn with_cache(mut self, cache: Arc<IdCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    pub fn with_lookup_path(mut self, path: LookupPath) -> Self {
        self.path = path;
        self
    }

    pub fn stats(&self) -> RequestStats {
        RequestStats {
            total: self.stats_total.load(Ordering::SeqCst),
            suggest: self.stats_suggest.load(Ordering::SeqCst),
            account: self.stats_account.load(Ordering::SeqCst),
            histories: self.stats_histories.load(Ordering::SeqCst),
            http_429: self.stats_429.load(Ordering::SeqCst),
        }
    }

    pub fn current_spacing_ms(&self) -> u64 {
        self.current_spacing_ms.load(Ordering::SeqCst)
    }

    pub fn flush_cache(&self) -> Result<()> {
        if let Some(cache) = &self.cache {
            cache.flush()?;
        }
        Ok(())
    }

    async fn wait_burst(&self) {
        if !self.burst_guard {
            return;
        }
        loop {
            let mut starts = self.burst_starts.lock().await;
            let cutoff = Instant::now() - self.burst_window;
            starts.retain(|started| *started > cutoff);
            if starts.len() < self.burst_limit {
                starts.push(Instant::now());
                return;
            }
            let wait = starts
                .first()
                .map(|started| self.burst_window.saturating_sub(started.elapsed()))
                .unwrap_or(Duration::from_millis(20));
            drop(starts);
            sleep(wait.max(Duration::from_millis(5))).await;
        }
    }

    async fn wait_hourly(&self) {
        let Some(budget) = self.hourly_budget else {
            return;
        };
        if budget == 0 {
            return;
        }
        loop {
            let mut starts = self.hour_starts.lock().await;
            let cutoff = Instant::now() - Duration::from_secs(3600);
            starts.retain(|started| *started > cutoff);
            if (starts.len() as u64) < budget {
                starts.push(Instant::now());
                return;
            }
            let wait = starts
                .first()
                .map(|started| Duration::from_secs(3600).saturating_sub(started.elapsed()))
                .unwrap_or(Duration::from_secs(1));
            drop(starts);
            sleep(wait.max(Duration::from_millis(20))).await;
        }
    }

    async fn throttle(&self) {
        let spacing = Duration::from_millis(self.current_spacing_ms.load(Ordering::SeqCst));
        let mut last = self.last_start.lock().await;
        let elapsed = last.elapsed();
        if elapsed < spacing {
            sleep(spacing - elapsed).await;
        }
        *last = Instant::now();
    }

    fn note_success(&self) {
        self.consecutive_blocks.store(0, Ordering::SeqCst);
        let successes = self.consecutive_successes.fetch_add(1, Ordering::SeqCst) + 1;
        if successes >= RECOVER_AFTER_SUCCESSES {
            self.consecutive_successes.store(0, Ordering::SeqCst);
            let current = self.current_spacing_ms.load(Ordering::SeqCst);
            if current > self.floor_spacing_ms {
                let recovered = ((current * 9) / 10).max(self.floor_spacing_ms);
                self.current_spacing_ms.store(recovered, Ordering::SeqCst);
            }
        }
    }

    fn note_block(&self) {
        self.consecutive_successes.store(0, Ordering::SeqCst);
        let current = self.current_spacing_ms.load(Ordering::SeqCst);
        let slowed = current
            .saturating_mul(2)
            .max(self.floor_spacing_ms.saturating_mul(2))
            .min(MAX_ADAPTIVE_SPACING_MS)
            .max(self.floor_spacing_ms);
        self.current_spacing_ms.store(slowed, Ordering::SeqCst);
    }

    fn count_request(&self, url: &str) {
        self.stats_total.fetch_add(1, Ordering::SeqCst);
        if url.contains("/suggest?") {
            self.stats_suggest.fetch_add(1, Ordering::SeqCst);
        } else if url.ends_with("/histories") {
            self.stats_histories.fetch_add(1, Ordering::SeqCst);
        } else {
            self.stats_account.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn get_json(&self, url: &str) -> Result<Value, ApiError> {
        match self.fetch(url).await? {
            Fetched::Json(value) => Ok(value),
            Fetched::NotFound | Fetched::BadRequest => Ok(Value::Null),
        }
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, ApiError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|err| ApiError::Other(anyhow!(err)))?;
        let mut attempt = 0;
        let mut delay = Duration::from_millis(800);
        loop {
            if let Some(budget) = self.budget {
                if self.stats_total.load(Ordering::SeqCst) >= budget {
                    return Err(ApiError::Budget(budget));
                }
            }
            self.wait_hourly().await;
            self.wait_burst().await;
            self.throttle().await;
            self.count_request(url);
            let mut request = self.http.get(url).header("Accept", "application/json");
            if let Some(cookie) = &self.auth_cookie {
                request = request.header("Cookie", cookie);
            }
            let response = match request.send().await {
                Ok(response) => response,
                Err(err) => {
                    if attempt >= self.max_retries {
                        return Err(ApiError::Other(anyhow!(err)));
                    }
                    sleep(delay.min(MAX_RETRY_WAIT)).await;
                    delay = (delay * 2).min(Duration::from_secs(16));
                    attempt += 1;
                    continue;
                }
            };
            let status = response.status();
            let retry_after_header = response
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            if status == StatusCode::UNAUTHORIZED
                || (status == StatusCode::FORBIDDEN && self.auth_cookie.is_some())
            {
                let bytes = response.bytes().await.unwrap_or_default();
                let body = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                let auth_failure = status == StatusCode::UNAUTHORIZED
                    || body.contains("cookie is missing")
                    || body.contains("unauthorized")
                    || body.contains("token")
                    || body.contains("account is blocked");
                if self.auth_cookie.is_some() && auth_failure {
                    return Err(ApiError::TokenExpired);
                }
                if status == StatusCode::UNAUTHORIZED {
                    return Err(ApiError::Http(401));
                }
                self.stats_429.fetch_add(1, Ordering::SeqCst);
                self.note_block();
                if self.long_limit {
                    return Err(ApiError::RateLimited(403));
                }
                return Err(ApiError::Http(403));
            }
            if status == StatusCode::TOO_MANY_REQUESTS
                || (status == StatusCode::FORBIDDEN && self.auth_cookie.is_none())
            {
                self.stats_429.fetch_add(1, Ordering::SeqCst);
                self.note_block();
                if self.long_limit {
                    return Err(ApiError::RateLimited(status.as_u16()));
                }
                let count = self.consecutive_blocks.fetch_add(1, Ordering::SeqCst) + 1;
                if count >= self.hard_stop_after {
                    if self.soft_limit {
                        return Err(ApiError::RateLimited(status.as_u16()));
                    }
                    return Err(ApiError::HardStop(status.as_u16()));
                }
                if attempt >= self.max_retries {
                    return Err(ApiError::Http(status.as_u16()));
                }
                let retry_after = retry_wait(retry_after_header.as_deref(), delay);
                sleep(retry_after).await;
                delay = (delay * 2).min(Duration::from_secs(16));
                attempt += 1;
                continue;
            }
            if is_retryable_status(status) {
                if attempt >= self.max_retries {
                    return Err(ApiError::Http(status.as_u16()));
                }
                sleep(delay.min(MAX_RETRY_WAIT)).await;
                delay = (delay * 2).min(Duration::from_secs(16));
                attempt += 1;
                continue;
            }
            if status == StatusCode::NOT_FOUND {
                self.note_success();
                return Ok(Fetched::NotFound);
            }
            if status == StatusCode::BAD_REQUEST {
                let bytes = response
                    .bytes()
                    .await
                    .map_err(|err| ApiError::Other(anyhow!(err)))?;
                let body = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                if body.contains("please buy premium") {
                    if self.auth_cookie.is_some() {
                        return Err(ApiError::QuotaExhausted);
                    }
                    self.stats_429.fetch_add(1, Ordering::SeqCst);
                    self.note_block();
                    if self.soft_limit || self.long_limit {
                        return Err(ApiError::RateLimited(400));
                    }
                    return Err(ApiError::HardStop(400));
                }
                self.note_success();
                return Ok(Fetched::BadRequest);
            }
            if !status.is_success() {
                return Err(ApiError::Http(status.as_u16()));
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|err| ApiError::Other(anyhow!(err)))?;
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) => {
                    self.note_success();
                    return Ok(Fetched::Json(value));
                }
                Err(err) => {
                    if attempt >= self.max_retries {
                        return Err(ApiError::Other(anyhow!("malformed JSON: {err}")));
                    }
                    sleep(delay.min(MAX_RETRY_WAIT)).await;
                    delay = (delay * 2).min(Duration::from_secs(16));
                    attempt += 1;
                }
            }
        }
    }

    pub async fn lookup(&self, handle: &str) -> Result<LookupRecord, ApiError> {
        let Some(normalized) = normalize_handle(handle) else {
            return Ok(LookupRecord::empty(handle, "invalid_handle"));
        };
        let key = handle_key(&normalized).unwrap_or_else(|| normalized.to_ascii_lowercase());
        let today = utc_today(Utc::now());

        if self.skip_if_fresh {
            if let Some(scores) = &self.scores {
                if let Some(record) = scores.fresh_today(&key) {
                    self.skipped_fresh.fetch_add(1, Ordering::SeqCst);
                    return Ok(record);
                }
            }
        }

        if self.path == LookupPath::Search {
            return self.lookup_via_search(&normalized, &key, &today).await;
        }

        if self.path == LookupPath::Fast {
            if let Some(cache) = &self.cache {
                if cache.is_negative_today(&key, &today) {
                    return Ok(no_profile_record(&normalized, None, None));
                }
                if let Some((id, _cached_screen)) = cache.get_profile_id(&key) {
                    match self.lookup_cached(&normalized, &key, &id).await? {
                        Some(record) => return Ok(record),
                        None => cache.forget(&key),
                    }
                }
            }
        }

        self.lookup_via_suggest(&normalized, &key, &today).await
    }

    async fn lookup_cached(
        &self,
        normalized: &str,
        key: &str,
        id: &str,
    ) -> Result<Option<LookupRecord>, ApiError> {
        let fetched = self
            .fetch(&format!("{}/{}", self.api_base, urlencoding::encode(id)))
            .await?;
        let account = match fetched {
            Fetched::NotFound | Fetched::BadRequest => return Ok(None),
            Fetched::Json(value) if value.is_null() => return Ok(None),
            Fetched::Json(value) => value,
        };
        let screen = account
            .get("screen_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if screen.is_empty() || !screen.eq_ignore_ascii_case(key) {
            return Ok(None);
        }
        let stub = SuggestMatch {
            id: Some(id.to_string()),
            screen_name: Some(screen.to_string()),
            name: json_string(account.get("name").unwrap_or(&Value::Null)),
            placeholder: false,
        };
        let record = self.finish_profile(normalized, &stub, &account, id).await?;
        if let Some(cache) = &self.cache {
            cache.remember_profile(key, id, screen);
        }
        if let Some(scores) = &self.scores {
            scores.remember(&record);
        }
        Ok(Some(record))
    }

    async fn lookup_via_search(
        &self,
        normalized: &str,
        key: &str,
        today: &str,
    ) -> Result<LookupRecord, ApiError> {
        let url = format!(
            "{}/search?query={}",
            self.api_base,
            urlencoding::encode(key)
        );
        let fetched = self.fetch(&url).await?;
        let account = match fetched {
            Fetched::NotFound | Fetched::BadRequest => {
                if let Some(cache) = &self.cache {
                    cache.remember_no_profile(key, today);
                }
                return Ok(no_profile_record(normalized, None, None));
            }
            Fetched::Json(value) if value.is_null() => {
                return Ok(no_profile_record(normalized, None, None));
            }
            Fetched::Json(value) => value,
        };
        let screen = account
            .get("screen_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_placeholder = account
            .get("twitter_account")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_placeholder || screen.is_empty() || !screen.eq_ignore_ascii_case(key) {
            return Ok(no_profile_record(normalized, None, None));
        }
        let id = account
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(cache) = &self.cache {
            if !id.is_empty() {
                cache.remember_profile(key, &id, screen);
            }
        }
        let stub = SuggestMatch {
            id: (!id.is_empty()).then_some(id.clone()),
            screen_name: Some(screen.to_string()),
            name: json_string(account.get("name").unwrap_or(&Value::Null)),
            placeholder: false,
        };
        let mut record = record_from_payloads(normalized, &stub, &account, None);
        record.score_source = Some(if self.auth_cookie.is_some() {
            "search_auth".into()
        } else {
            crate::freshness::SOURCE_SEARCH.into()
        });
        if record.data_date.is_none() && !id.is_empty() {
            record.data_date = self.resolve_data_date(&id).await?;
        } else if record.data_date.is_none() {
            record.data_date = self.shared_data_date();
        }
        if let Some(scores) = &self.scores {
            scores.remember(&record);
        }
        Ok(record)
    }

    async fn lookup_via_suggest(
        &self,
        normalized: &str,
        key: &str,
        today: &str,
    ) -> Result<LookupRecord, ApiError> {
        let suggest_url = format!(
            "{}/suggest?query={}",
            self.api_base,
            urlencoding::encode(key)
        );
        let suggest = self.get_json(&suggest_url).await?;
        let matched = exact_suggest_match(&suggest, key);
        let Some(account_stub) = matched else {
            if should_fallback_to_search(&suggest, key) {
                return self.lookup_via_search(normalized, key, today).await;
            }
            if let Some(cache) = &self.cache {
                cache.remember_no_profile(key, today);
            }
            return Ok(no_profile_record(normalized, None, None));
        };
        if account_stub.placeholder {
            if should_fallback_to_search(&suggest, key) {
                let searched = self.lookup_via_search(normalized, key, today).await?;
                if searched.status != "no_profile" {
                    return Ok(searched);
                }
            } else if let Some(cache) = &self.cache {
                cache.remember_no_profile(key, today);
            }
            return Ok(no_profile_record(
                normalized,
                account_stub.screen_name,
                account_stub.name,
            ));
        }
        let id = account_stub
            .id
            .clone()
            .ok_or_else(|| ApiError::Other(anyhow!("matched account missing id")))?;
        let account = self
            .get_json(&format!("{}/{}", self.api_base, urlencoding::encode(&id)))
            .await?;
        if account.is_null() {
            return self.lookup_via_search(normalized, key, today).await;
        }
        let screen = account
            .get("screen_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if screen.is_empty() || !screen.eq_ignore_ascii_case(key) {
            if let Some(cache) = &self.cache {
                cache.forget(key);
            }
            return Ok(no_profile_record(normalized, None, None));
        }
        if let Some(cache) = &self.cache {
            cache.remember_profile(key, &id, screen);
        }
        let record = self
            .finish_profile(normalized, &account_stub, &account, &id)
            .await?;
        if let Some(scores) = &self.scores {
            scores.remember(&record);
        }
        Ok(record)
    }

    async fn finish_profile(
        &self,
        handle: &str,
        stub: &SuggestMatch,
        account: &Value,
        id: &str,
    ) -> Result<LookupRecord, ApiError> {
        let need_histories_for_delta = account.get("score_delta").and_then(json_number).is_none();
        let histories = if self.path == LookupPath::Slow || need_histories_for_delta {
            Some(self.histories(id).await?)
        } else {
            None
        };
        let data_date = if let Some(histories) = histories.as_ref() {
            latest_history_date(histories)
        } else {
            self.resolve_data_date(id).await?
        };
        let mut record = record_from_payloads(handle, stub, account, histories.as_ref());
        if record.data_date.is_none() {
            record.data_date = data_date;
        }
        Ok(record)
    }

    async fn resolve_data_date(&self, id: &str) -> Result<Option<String>, ApiError> {
        if let Some(date) = self.data_date.get() {
            return Ok(date.clone());
        }
        let _guard = self.data_date_lock.lock().await;
        if let Some(date) = self.data_date.get() {
            return Ok(date.clone());
        }
        let histories = self.histories(id).await?;
        let date = latest_history_date(&histories);
        if date.is_some() {
            let _ = self.data_date.set(date.clone());
        }
        Ok(date)
    }

    pub async fn histories(&self, id: &str) -> Result<Value, ApiError> {
        self.get_json(&format!(
            "{}/{}/histories",
            self.api_base,
            urlencoding::encode(id)
        ))
        .await
    }

    pub fn shared_data_date(&self) -> Option<String> {
        self.data_date.get().cloned().flatten()
    }

    /// One search request. Used only as a recovery probe.
    pub async fn probe(&self, handle: &str) -> Result<(), ApiError> {
        let key = handle_key(handle).unwrap_or_else(|| handle.to_ascii_lowercase());
        let url = format!(
            "{}/search?query={}",
            self.api_base,
            urlencoding::encode(&key)
        );
        match self.fetch(&url).await? {
            Fetched::Json(value) if !value.is_null() => Ok(()),
            _ => Err(ApiError::Http(404)),
        }
    }
}

fn no_profile_record(
    handle: &str,
    screen_name: Option<String>,
    name: Option<String>,
) -> LookupRecord {
    let mut record = LookupRecord::empty(handle, "no_profile");
    record.screen_name = screen_name;
    record.name = name;
    record.profile_url = Some(format!("{PROFILE_BASE}{handle}"));
    record
}

fn is_retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::REQUEST_TIMEOUT
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

pub fn clamp_spacing_ms(api_base: &str, spacing_ms: u64) -> u64 {
    if api_base.contains("api.sorsa.io") {
        spacing_ms.max(LIVE_SPACING_FLOOR_MS)
    } else {
        spacing_ms
    }
}

#[derive(Debug, Clone)]
pub struct SuggestMatch {
    pub id: Option<String>,
    pub screen_name: Option<String>,
    pub name: Option<String>,
    pub placeholder: bool,
}

pub fn exact_suggest_match(payload: &Value, handle: &str) -> Option<SuggestMatch> {
    let wanted = handle_key(handle)?;
    let accounts = payload.get("accounts")?.as_array()?;
    let mut placeholder_match = None;
    for account in accounts {
        let Some(screen) = account.get("screen_name").and_then(Value::as_str) else {
            continue;
        };
        if !screen.eq_ignore_ascii_case(&wanted) {
            continue;
        }
        let twitter_account = account
            .get("twitter_account")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = json_string(account.get("id").unwrap_or(&Value::Null));
        let placeholder = twitter_account || id.is_none();
        let matched = SuggestMatch {
            id,
            screen_name: Some(screen.to_string()),
            name: json_string(account.get("name").unwrap_or(&Value::Null)),
            placeholder,
        };
        if placeholder {
            if placeholder_match.is_none() {
                placeholder_match = Some(matched);
            }
            continue;
        }
        return Some(matched);
    }
    placeholder_match
}

pub const SUGGEST_CAP: usize = 10;

pub fn suggest_has_candidates(payload: &Value) -> bool {
    payload
        .get("accounts")
        .and_then(Value::as_array)
        .is_some_and(|accounts| accounts.len() >= SUGGEST_CAP)
}

pub fn should_fallback_to_search(payload: &Value, key: &str) -> bool {
    suggest_has_candidates(payload) || key.len() <= 2
}

pub fn latest_history_date(histories: &Value) -> Option<String> {
    histories
        .get("histories")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("date"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
}

fn record_from_payloads(
    handle: &str,
    stub: &SuggestMatch,
    account: &Value,
    histories: Option<&Value>,
) -> LookupRecord {
    let empty = Value::Null;
    let histories = histories.unwrap_or(&empty);
    let score = account.get("score_value").and_then(json_number);
    let delta = account
        .get("score_delta")
        .and_then(json_number)
        .or_else(|| {
            histories
                .get("histories")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(|item| item.get("score_delta"))
                .and_then(json_number)
        });
    let screen = account
        .get("screen_name")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .or_else(|| stub.screen_name.clone());
    let status = if score.is_some() { "ok" } else { "no_score" };
    LookupRecord {
        handle: handle.to_string(),
        status: status.to_string(),
        id: account
            .get("id")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .or_else(|| stub.id.clone()),
        screen_name: screen.clone(),
        name: account
            .get("name")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .or_else(|| stub.name.clone()),
        category: account
            .get("category")
            .and_then(Value::as_str)
            .map(|s| s.to_string()),
        description: account
            .get("description")
            .or_else(|| account.get("bio"))
            .and_then(Value::as_str)
            .map(|s| s.to_string()),
        tags: account.get("tags").map(json_tags).unwrap_or_default(),
        score_value: score.clone(),
        score_delta: delta,
        followers: account.get("followers").and_then(json_number),
        friends: account.get("friends").and_then(json_number),
        tweets: account.get("tweets").and_then(json_number),
        register_date: account.get("register_date").and_then(json_number),
        data_date: latest_history_date(histories),
        tier: tier_label(score.as_ref().and_then(Value::as_f64)),
        profile_url: screen
            .as_ref()
            .map(|name| format!("{PROFILE_BASE}{name}"))
            .or_else(|| Some(format!("{PROFILE_BASE}{handle}"))),
        error: None,
        score_date: None,
        age_days: None,
        score_source: None,
        fresh: None,
        stale_reason: None,
        rank: None,
    }
}

pub fn discover_from_histories(payload: &Value) -> Vec<DiscoverHit> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push = |item: &Value, source: &str, date: Option<Value>| {
        let raw = item
            .get("screen_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(handle) = normalize_handle(raw) else {
            return;
        };
        let key = handle.to_ascii_lowercase();
        if !seen.insert(key) {
            return;
        }
        found.push(DiscoverHit {
            handle: handle.clone(),
            screen_name: raw.trim_start_matches('@').to_string(),
            name: item
                .get("name")
                .and_then(Value::as_str)
                .map(|s| s.to_string()),
            score_value: item.get("score_value").and_then(json_number),
            followers_value: item.get("followers_value").and_then(json_number),
            tags: item.get("tags").map(json_tags).unwrap_or_default(),
            source: source.to_string(),
            seen_date: date,
            bio: None,
            category: None,
            score_date: None,
            age_days: None,
            score_source: None,
            fresh: None,
            stale_reason: None,
        });
    };

    if let Some(days) = payload.get("followers").and_then(Value::as_array) {
        for day in days {
            let date = day.get("date").cloned();
            if let Some(list) = day.get("followers").and_then(Value::as_array) {
                for item in list {
                    push(item, "recent_follower", date.clone());
                }
            }
        }
    }
    if let Some(feeds) = payload.get("feeds").and_then(Value::as_array) {
        for feed in feeds {
            let date = feed.get("date").cloned();
            if let Some(list) = feed.get("follows").and_then(Value::as_array) {
                for item in list {
                    push(item, "feed_follow", date.clone());
                }
            }
            if let Some(list) = feed.get("unfollows").and_then(Value::as_array) {
                for item in list {
                    push(item, "feed_unfollow", date.clone());
                }
            }
        }
    }
    found
}

pub fn is_hard_stop(err: &ApiError) -> bool {
    matches!(err, ApiError::HardStop(_))
}

pub fn is_budget_stop(err: &ApiError) -> bool {
    matches!(err, ApiError::Budget(_))
}

pub fn is_rate_limited(err: &ApiError) -> bool {
    matches!(
        err,
        ApiError::RateLimited(_)
            | ApiError::HardStop(_)
            | ApiError::Http(429)
            | ApiError::Http(403)
    )
}

pub fn is_auth_fallback(err: &ApiError) -> bool {
    matches!(err, ApiError::TokenExpired | ApiError::QuotaExhausted)
}

pub fn retry_wait(retry_after: Option<&str>, fallback: Duration) -> Duration {
    let parsed = retry_after.and_then(parse_retry_after);
    parsed.unwrap_or(fallback).min(MAX_RETRY_WAIT)
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    let trimmed = value.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    DateTime::parse_from_rfc2822(trimmed).ok().map(|when| {
        let now = Utc::now();
        let delta = when.with_timezone(&Utc).signed_duration_since(now);
        if delta.num_milliseconds() <= 0 {
            Duration::from_secs(0)
        } else {
            Duration::from_millis(delta.num_milliseconds() as u64)
        }
    })
}

pub fn data_date_is_today(data_date: Option<&str>, now: DateTime<Utc>) -> bool {
    let Some(data_date) = data_date else {
        return false;
    };
    data_date.starts_with(&now.date_naive().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn suggest_match_skips_entries_without_screen_name() {
        let payload = json!({
            "accounts": [
                { "id": "skip-me" },
                { "id": "2", "screen_name": "Alice", "twitter_account": false }
            ]
        });
        let matched = exact_suggest_match(&payload, "alice").expect("exact match");
        assert_eq!(matched.id.as_deref(), Some("2"));
        assert_eq!(matched.screen_name.as_deref(), Some("Alice"));
        assert!(!matched.placeholder);
    }

    #[test]
    fn suggest_prefers_real_profile_over_placeholder() {
        let payload = json!({
            "accounts": [
                { "id": "ph", "screen_name": "alice", "twitter_account": true },
                { "id": "real", "screen_name": "Alice", "twitter_account": false }
            ]
        });
        let matched = exact_suggest_match(&payload, "alice").expect("exact match");
        assert_eq!(matched.id.as_deref(), Some("real"));
        assert!(!matched.placeholder);
    }

    #[test]
    fn score_json_keeps_api_decimals() {
        let raw = r#"{"score_value":0.11201369,"score_delta":1.3061551}"#;
        let value: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(value["score_value"].to_string(), "0.11201369");
        assert_eq!(value["score_delta"].to_string(), "1.3061551");
    }

    #[test]
    fn retry_after_is_capped() {
        assert_eq!(
            retry_wait(Some("99999"), Duration::from_millis(800)),
            MAX_RETRY_WAIT
        );
        assert_eq!(
            retry_wait(Some("2"), Duration::from_millis(800)),
            Duration::from_secs(2)
        );
        assert_eq!(
            retry_wait(None, Duration::from_millis(800)),
            Duration::from_millis(800)
        );
        assert_eq!(
            retry_wait(
                Some("Wed, 21 Oct 2015 07:28:00 GMT"),
                Duration::from_secs(3)
            ),
            Duration::from_secs(0)
        );
    }

    #[test]
    fn live_spacing_has_a_floor() {
        assert_eq!(clamp_spacing_ms("https://api.sorsa.io/v1/accounts", 0), 150);
        assert_eq!(
            clamp_spacing_ms("https://api.sorsa.io/v1/accounts", 200),
            200
        );
        assert_eq!(clamp_spacing_ms("http://127.0.0.1:9", 0), 0);
    }
}
