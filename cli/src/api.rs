use crate::models::{json_number, json_string, json_tags, DiscoverHit, LookupRecord};
use crate::parse::{handle_key, normalize_handle};
use crate::tier::tier_label;
use anyhow::{anyhow, Context, Result};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::{sleep, Instant};

const API_BASE: &str = "https://api.sorsa.io/v1/accounts";
const PROFILE_BASE: &str = "https://app.sorsa.io/profile/";
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("rate limited or forbidden too many times (HTTP {0})")]
    HardStop(u16),
    #[error("HTTP {0}")]
    Http(u16),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    semaphore: Arc<Semaphore>,
    spacing: Duration,
    last_start: Arc<Mutex<Instant>>,
    consecutive_blocks: Arc<AtomicU32>,
    max_retries: u32,
    hard_stop_after: u32,
    api_base: String,
}

impl ApiClient {
    pub fn new(concurrency: usize, spacing_ms: u64) -> Result<Self> {
        let base = std::env::var("SORSA_API_BASE").unwrap_or_else(|_| API_BASE.to_string());
        Self::with_base(&base, concurrency, spacing_ms)
    }

    pub fn with_base(api_base: &str, concurrency: usize, spacing_ms: u64) -> Result<Self> {
        let http = Client::builder()
            .user_agent("sorsa-lens/1.0 (+https://github.com/Sorosjenaka/Sorsa)")
            .timeout(Duration::from_secs(30))
            .build()
            .context("build HTTP client")?;
        Ok(Self {
            http,
            semaphore: Arc::new(Semaphore::new(concurrency.max(1))),
            spacing: Duration::from_millis(spacing_ms),
            last_start: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1))),
            consecutive_blocks: Arc::new(AtomicU32::new(0)),
            max_retries: 4,
            hard_stop_after: 6,
            api_base: api_base.trim_end_matches('/').to_string(),
        })
    }

    async fn throttle(&self) {
        let mut last = self.last_start.lock().await;
        let elapsed = last.elapsed();
        if elapsed < self.spacing {
            sleep(self.spacing - elapsed).await;
        }
        *last = Instant::now();
    }

    async fn get_json(&self, url: &str) -> Result<Value, ApiError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|err| ApiError::Other(anyhow!(err)))?;
        let mut attempt = 0;
        let mut delay = Duration::from_millis(800);
        loop {
            self.throttle().await;
            let response = match self
                .http
                .get(url)
                .header("Accept", "application/json")
                .send()
                .await
            {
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
            if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
                let count = self.consecutive_blocks.fetch_add(1, Ordering::SeqCst) + 1;
                if count >= self.hard_stop_after {
                    return Err(ApiError::HardStop(status.as_u16()));
                }
                if attempt >= self.max_retries {
                    return Err(ApiError::Http(status.as_u16()));
                }
                let retry_after = retry_wait(
                    response
                        .headers()
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok()),
                    delay,
                );
                sleep(retry_after).await;
                delay = (delay * 2).min(Duration::from_secs(16));
                attempt += 1;
                continue;
            }
            self.consecutive_blocks.store(0, Ordering::SeqCst);
            if status == StatusCode::NOT_FOUND {
                return Ok(Value::Null);
            }
            if !status.is_success() {
                return Err(ApiError::Http(status.as_u16()));
            }
            let value = response
                .json::<Value>()
                .await
                .map_err(|err| ApiError::Other(anyhow!(err)))?;
            return Ok(value);
        }
    }

    pub async fn lookup(&self, handle: &str) -> Result<LookupRecord, ApiError> {
        let Some(normalized) = normalize_handle(handle) else {
            return Ok(LookupRecord::empty(handle, "invalid_handle"));
        };
        let key = handle_key(&normalized).unwrap_or_else(|| normalized.to_ascii_lowercase());
        let suggest_url = format!(
            "{}/suggest?query={}",
            self.api_base,
            urlencoding::encode(&key)
        );
        let suggest = self.get_json(&suggest_url).await?;
        let matched = exact_suggest_match(&suggest, &key);
        let Some(account_stub) = matched else {
            let mut record = LookupRecord::empty(&normalized, "no_profile");
            record.profile_url = Some(format!("{PROFILE_BASE}{normalized}"));
            return Ok(record);
        };
        if account_stub.placeholder {
            let mut record = LookupRecord::empty(&normalized, "no_profile");
            record.screen_name = account_stub.screen_name;
            record.name = account_stub.name;
            record.profile_url = Some(format!("{PROFILE_BASE}{normalized}"));
            return Ok(record);
        }
        let id = account_stub
            .id
            .clone()
            .ok_or_else(|| ApiError::Other(anyhow!("matched account missing id")))?;
        let account = self
            .get_json(&format!("{}/{}", self.api_base, urlencoding::encode(&id)))
            .await?;
        if account.is_null() {
            let mut record = LookupRecord::empty(&normalized, "no_profile");
            record.profile_url = Some(format!("{PROFILE_BASE}{normalized}"));
            return Ok(record);
        }
        let histories = self
            .get_json(&format!(
                "{}/{}/histories",
                self.api_base,
                urlencoding::encode(&id)
            ))
            .await?;
        Ok(record_from_payloads(
            &normalized,
            &account_stub,
            &account,
            &histories,
        ))
    }

    pub async fn histories(&self, id: &str) -> Result<Value, ApiError> {
        self.get_json(&format!(
            "{}/{}/histories",
            self.api_base,
            urlencoding::encode(id)
        ))
        .await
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
        return Some(SuggestMatch {
            id,
            screen_name: Some(screen.to_string()),
            name: json_string(account.get("name").unwrap_or(&Value::Null)),
            placeholder,
        });
    }
    None
}

fn latest_history_date(histories: &Value) -> Option<String> {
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
    histories: &Value,
) -> LookupRecord {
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

pub fn retry_wait(retry_after: Option<&str>, fallback: Duration) -> Duration {
    retry_after
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(fallback)
        .min(MAX_RETRY_WAIT)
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
            Duration::from_secs(3)
        );
    }
}
