use crate::api::{discover_from_histories, is_auth_fallback, is_rate_limited, ApiClient, ApiError};
use crate::freshness::normalize_date_str;
use crate::fsutil::atomic_write;
use crate::models::LookupRecord;
use crate::parse::normalize_handle;
use crate::tier::tier_label;
use anyhow::{Context, Result};
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct DbRow {
    pub rank: Option<u32>,
    pub handle: String,
    pub name: Option<String>,
    pub score: Option<Value>,
    pub tier: Option<String>,
    pub followers: Option<Value>,
    pub tags: Vec<String>,
    pub status_x: Option<String>,
    pub score_date: Option<String>,
    pub source: Option<String>,
    pub profile_url: Option<String>,
    pub fresh: bool,
    pub score_raw: Option<Value>,
    pub score_source: Option<String>,
    pub headers: Vec<String>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RefreshOptions {
    pub seed_count: usize,
    pub deadline: Duration,
    pub cooldown: Duration,
    pub cooldown_cap: Duration,
    pub keyless_probe_secs: u64,
    pub account_probe_secs: u64,
    pub status_path: PathBuf,
    pub max_passes: u32,
    pub pass_cooldown: Duration,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefreshReport {
    pub fresh: usize,
    pub stale: usize,
    pub requests: u64,
    pub http_429: u64,
    pub passes: u32,
    pub data_date: Option<String>,
    pub deadline_reached: bool,
    pub last_good_path: String,
    pub quota_state: String,
    pub fallback_used: bool,
    pub served: std::collections::BTreeMap<String, String>,
    pub auth_requests: u64,
    pub recovery: crate::recover::PathRecovery,
}

pub fn last_good_path(db: &Path) -> PathBuf {
    crate::fsutil::with_suffix(db, ".last-good.csv")
}

pub fn report_path(db: &Path) -> PathBuf {
    crate::fsutil::with_suffix(db, ".refresh.json")
}

pub fn load_db(path: &Path) -> Result<Vec<DbRow>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut reader = csv::Reader::from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let mut rows = Vec::new();
    for item in reader.records() {
        let record = item?;
        let get = |name: &str| {
            headers
                .iter()
                .position(|header| header.eq_ignore_ascii_case(name))
                .and_then(|pos| record.get(pos))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let handle = get("handle");
        if handle.is_empty() {
            continue;
        }
        let score_raw = parse_number(&get("score_raw"))
            .or_else(|| parse_number(&get("score")))
            .or_else(|| parse_number(&get("score_value")));
        let score = score_raw.clone();
        let score_date = normalize_date_str(&get("score_date"))
            .or_else(|| normalize_date_str(&get("data_date")));
        rows.push(DbRow {
            rank: get("rank").parse().ok(),
            handle,
            name: empty_to_none(get("name")),
            score,
            tier: empty_to_none(get("tier")),
            followers: parse_number(&get("followers")),
            tags: split_tags(&get("tags")),
            status_x: empty_to_none(get("status_x")),
            score_date,
            source: empty_to_none(get("source")),
            profile_url: empty_to_none(get("profile_url")),
            fresh: get("fresh").eq_ignore_ascii_case("true"),
            score_raw,
            score_source: empty_to_none(get("score_source")),
            headers: headers.iter().map(ToString::to_string).collect(),
            fields: record.iter().map(ToString::to_string).collect(),
        });
    }
    if rows.is_empty() {
        anyhow::bail!("{} has no account rows", path.display());
    }
    Ok(rows)
}

pub fn write_db(path: &Path, rows: &[DbRow]) -> Result<()> {
    let mut headers = rows
        .first()
        .map(|row| row.headers.clone())
        .unwrap_or_default();
    if headers.is_empty() {
        headers = [
            "rank",
            "handle",
            "name",
            "score",
            "tier",
            "followers",
            "tags",
            "status_x",
            "score_date",
            "source",
            "profile_url",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
    }
    for extra in ["score", "score_raw", "score_date", "score_source", "fresh"] {
        if !headers
            .iter()
            .any(|header| header.eq_ignore_ascii_case(extra))
        {
            headers.push(extra.to_string());
        }
    }
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(&headers)?;
    for row in rows {
        let mut record = Vec::new();
        for header in &headers {
            record.push(field_for(row, header));
        }
        writer.write_record(&record)?;
    }
    writer.flush()?;
    atomic_write(path, &writer.into_inner()?)
}

fn field_for(row: &DbRow, header: &str) -> String {
    match header.to_ascii_lowercase().as_str() {
        "rank" => row.rank.map(|rank| rank.to_string()).unwrap_or_default(),
        "handle" => row.handle.clone(),
        "name" => row.name.clone().unwrap_or_default(),
        "score" => two_decimals(row.score_raw.as_ref().or(row.score.as_ref())),
        "score_raw" => raw_number(&row.score_raw.clone().or_else(|| row.score.clone())),
        "tier" => row.tier.clone().unwrap_or_default(),
        "followers" => raw_number(&row.followers),
        "tags" => row.tags.join("|"),
        "status_x" => row.status_x.clone().unwrap_or_default(),
        "score_date" => row.score_date.clone().unwrap_or_default(),
        "source" => row.source.clone().unwrap_or_default(),
        "score_source" => row.score_source.clone().unwrap_or_default(),
        "profile_url" => row.profile_url.clone().unwrap_or_default(),
        "fresh" => {
            if row.fresh {
                "true".into()
            } else {
                "false".into()
            }
        }
        other => row
            .headers
            .iter()
            .position(|name| name.eq_ignore_ascii_case(other))
            .and_then(|index| row.fields.get(index).cloned())
            .unwrap_or_default(),
    }
}

fn two_decimals(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_f64)
        .map(|number| format!("{number:.2}"))
        .unwrap_or_default()
}

pub fn write_report(path: &Path, report: &RefreshReport) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(report)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

/// Keep the previous score. A missing update never blanks a row or writes 0.
pub fn keep_last_good(row: &mut DbRow) {
    row.fresh = false;
}

pub fn row_is_fresh_for(row: &DbRow, update_date: &str) -> bool {
    row.score.is_some()
        && row
            .score_date
            .as_deref()
            .and_then(normalize_date_str)
            .as_deref()
            == Some(update_date)
}

pub async fn refresh_db(
    client: &ApiClient,
    db_path: &Path,
    options: &RefreshOptions,
) -> Result<RefreshReport> {
    refresh_db_with_fallback(client, None, db_path, options).await
}

pub async fn refresh_db_with_fallback(
    keyless: &ApiClient,
    account: Option<&ApiClient>,
    db_path: &Path,
    options: &RefreshOptions,
) -> Result<RefreshReport> {
    let mut rows = load_db(db_path)?;
    let kept = last_good_path(db_path);
    if db_path.exists() {
        let original = fs::read(db_path)?;
        atomic_write(&kept, &original)?;
    }

    let started = Instant::now();
    let mut passes = 0;
    let mut cooldown = options.cooldown;
    let mut data_date = None;
    let mut deadline_reached = false;
    let mut recovery = load_recovery(&options.status_path);
    let today_key = Utc::now().date_naive().to_string();
    if recovery.requests_day.as_deref() != Some(today_key.as_str()) {
        recovery.keyless_requests_today = 0;
        recovery.account_requests_today = 0;
        recovery.requests_day = Some(today_key);
    }
    let keyless_before = recovery.keyless_requests_today;
    let account_before = recovery.account_requests_today;
    let mut progress = ProgressClock::new();
    let mut active = keyless;
    let mut using_account = false;
    let mut quota_state = "keyless".to_string();
    let mut fallback_used = false;
    let seed = highest_seeds(&rows, 1)
        .into_iter()
        .next()
        .unwrap_or_else(|| rows[0].handle.clone());

    loop {
        passes += 1;
        let now = Utc::now();
        if let Some(account_client) = account {
            if recovery.account_probe_due(now) {
                match account_client.probe(&seed).await {
                    Ok(()) => recovery.clear_account(),
                    Err(_) => recovery.mark_account_limited(
                        now,
                        options.account_probe_secs,
                        options
                            .account_probe_secs
                            .saturating_mul(2)
                            .max(options.account_probe_secs),
                    ),
                }
            }
        }
        if recovery.keyless_probe_due(now) {
            match keyless.probe(&seed).await {
                Ok(()) => {
                    recovery.clear_keyless();
                    active = keyless;
                    using_account = false;
                    quota_state = "keyless".into();
                }
                Err(_) => recovery.mark_keyless_limited(
                    now,
                    options.keyless_probe_secs,
                    options.cooldown_cap.as_secs(),
                ),
            }
        }
        if recovery.keyless_blocked(Utc::now()) {
            if let Some(account_client) = account.filter(|_| !recovery.account_blocked(Utc::now()))
            {
                active = account_client;
                using_account = true;
                fallback_used = true;
                recovery.path_in_use = "account".into();
                quota_state = "account".into();
            } else {
                recovery.path_in_use = "waiting".into();
                quota_state = "waiting".into();
                mark_unfresh(&mut rows, data_date.as_deref());
                write_db(db_path, &rows)?;
                write_recovery_status(&options.status_path, &recovery)?;
                if started.elapsed() >= options.deadline {
                    deadline_reached = true;
                    break;
                }
                wait_for_probe(
                    &recovery,
                    options.deadline.saturating_sub(started.elapsed()),
                )
                .await;
                continue;
            }
        } else if !using_account {
            active = keyless;
            recovery.path_in_use = "keyless".into();
        }
        write_recovery_status(&options.status_path, &recovery)?;
        match probe_update_date(active, &rows).await {
            Ok(Some(date)) => data_date = Some(date),
            Ok(None) => {}
            Err(err)
                if is_rate_limited(&err)
                    || is_auth_fallback(&err)
                    || matches!(err, ApiError::Budget(_)) =>
            {
                note_limit(&mut recovery, using_account, &err, options);
                if using_account {
                    using_account = false;
                    active = keyless;
                }
                mark_unfresh(&mut rows, data_date.as_deref());
                write_db(db_path, &rows)?;
                write_recovery_status(&options.status_path, &recovery)?;
                if started.elapsed() >= options.deadline {
                    deadline_reached = true;
                    break;
                }
                continue;
            }
            Err(err) => return Err(err.into()),
        }

        let today = Utc::now().date_naive().to_string();
        let update_is_today = data_date.as_deref() == Some(today.as_str());
        if update_is_today {
            let update = data_date.clone().unwrap_or(today.clone());
            for row in &mut rows {
                row.fresh = row_is_fresh_for(row, &update);
            }
            if rows.iter().all(|row| row.fresh) {
                write_db(db_path, &rows)?;
                break;
            }
            if let Err(err) = harvest_into(active, &mut rows, &update, options.seed_count).await {
                if is_rate_limited(&err)
                    || is_auth_fallback(&err)
                    || matches!(err, ApiError::Budget(_))
                {
                    note_limit(&mut recovery, using_account, &err, options);
                    if using_account {
                        using_account = false;
                    }
                    mark_unfresh(&mut rows, Some(&update));
                    write_db(db_path, &rows)?;
                    write_recovery_status(&options.status_path, &recovery)?;
                    if started.elapsed() >= options.deadline {
                        deadline_reached = true;
                        break;
                    }
                    continue;
                }
                return Err(err.into());
            }
            if let Err(err) = lookup_remaining(
                active,
                &mut rows,
                &update,
                &mut LookupCheckpoint {
                    db_path,
                    status_path: &options.status_path,
                    recovery: &mut recovery,
                    progress: &mut progress,
                    keyless,
                    account,
                    keyless_before,
                    account_before,
                },
            )
            .await
            {
                if is_rate_limited(&err)
                    || is_auth_fallback(&err)
                    || matches!(err, ApiError::Budget(_))
                {
                    note_limit(&mut recovery, using_account, &err, options);
                    if using_account {
                        using_account = false;
                    }
                    mark_unfresh(&mut rows, Some(&update));
                    write_db(db_path, &rows)?;
                    write_recovery_status(&options.status_path, &recovery)?;
                    if started.elapsed() >= options.deadline {
                        deadline_reached = true;
                        break;
                    }
                    continue;
                }
                return Err(err.into());
            }
        } else {
            mark_unfresh(&mut rows, data_date.as_deref());
        }

        write_db(db_path, &rows)?;
        active.flush_scores().ok();
        active.flush_cache().ok();
        sync_request_counts(
            &mut recovery,
            keyless,
            account,
            keyless_before,
            account_before,
        );
        write_progress(
            &options.status_path,
            &recovery,
            &rows,
            keyless.stats().total + account.map(|client| client.stats().total).unwrap_or(0),
        )?;
        write_db(db_path, &rows)?;

        let pending = rows.iter().filter(|row| !row.fresh).count();
        if pending == 0 && update_is_today {
            break;
        }
        if started.elapsed() >= options.deadline {
            deadline_reached = true;
            break;
        }
        if !update_is_today {
            sleep_cooldown(cooldown).await;
            cooldown = (cooldown * 2).min(options.cooldown_cap).max(cooldown);
            continue;
        }
        // Accounts can stay unfresh without a rate limit, for example a missing
        // profile. Do not start the next pass immediately.
        if passes >= options.max_passes.max(1) {
            break;
        }
        sleep_cooldown(options.pass_cooldown).await;
    }

    write_db(db_path, &rows)?;
    let keyless_stats = keyless.stats();
    let account_stats = account.map(|client| client.stats());
    let auth_requests = account_stats.as_ref().map(|stats| stats.total).unwrap_or(0);
    sync_request_counts(
        &mut recovery,
        keyless,
        account,
        keyless_before,
        account_before,
    );
    write_progress(
        &options.status_path,
        &recovery,
        &rows,
        keyless_stats.total + auth_requests,
    )?;
    let mut served = std::collections::BTreeMap::new();
    for row in &rows {
        served.insert(
            row.handle.clone(),
            row.score_source
                .clone()
                .or_else(|| row.source.clone())
                .unwrap_or_else(|| "unknown".into()),
        );
    }
    let report = RefreshReport {
        fresh: rows.iter().filter(|row| row.fresh).count(),
        stale: rows.iter().filter(|row| !row.fresh).count(),
        requests: keyless_stats.total + auth_requests,
        http_429: keyless_stats.http_429
            + account_stats
                .as_ref()
                .map(|stats| stats.http_429)
                .unwrap_or(0),
        passes,
        data_date,
        deadline_reached,
        last_good_path: kept.display().to_string(),
        quota_state,
        fallback_used,
        served,
        auth_requests,
        recovery,
    };
    write_report(&report_path(db_path), &report)?;
    if report.stale == 0 {
        let bytes = fs::read(db_path)?;
        atomic_write(&kept, &bytes)?;
    }
    Ok(report)
}

fn note_limit(
    recovery: &mut crate::recover::PathRecovery,
    using_account: bool,
    err: &ApiError,
    options: &RefreshOptions,
) {
    let now = Utc::now();
    if using_account || is_auth_fallback(err) {
        recovery.mark_account_limited(
            now,
            options.account_probe_secs,
            options
                .account_probe_secs
                .saturating_mul(2)
                .max(options.account_probe_secs),
        );
    } else {
        recovery.mark_keyless_limited(
            now,
            options.keyless_probe_secs,
            options.cooldown_cap.as_secs(),
        );
    }
}

async fn wait_for_probe(recovery: &crate::recover::PathRecovery, remaining: Duration) {
    let Some(next) = recovery.next_probe_at() else {
        return;
    };
    let wait = (next - Utc::now()).to_std().unwrap_or(Duration::ZERO);
    let wait = wait.min(remaining);
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

struct ProgressClock {
    last: Instant,
}

impl ProgressClock {
    fn new() -> Self {
        Self {
            last: Instant::now(),
        }
    }

    fn due(&mut self, done: usize) -> bool {
        if done > 0 && (done % 25 == 0 || self.last.elapsed() >= Duration::from_secs(60)) {
            self.last = Instant::now();
            true
        } else {
            false
        }
    }
}

fn sync_request_counts(
    recovery: &mut crate::recover::PathRecovery,
    keyless: &ApiClient,
    account: Option<&ApiClient>,
    keyless_before: u64,
    account_before: u64,
) {
    recovery.keyless_requests_today = keyless_before + keyless.stats().total;
    recovery.account_requests_today =
        account_before + account.map(|client| client.stats().total).unwrap_or(0);
    recovery.requests_day = Some(Utc::now().date_naive().to_string());
}

fn write_progress(
    path: &Path,
    recovery: &crate::recover::PathRecovery,
    rows: &[DbRow],
    requests: u64,
) -> Result<()> {
    write_recovery_status(path, recovery)?;
    let done = rows.iter().filter(|row| row.fresh).count();
    let remaining = rows.len().saturating_sub(done);
    let mut value = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    value["progress"] = serde_json::json!({
        "done": done,
        "remaining": remaining,
        "requests": requests,
        "path": recovery.path_in_use,
    });
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)?;
    eprintln!(
        "progress done {done} remaining {remaining} requests {requests} path {}",
        recovery.path_in_use
    );
    Ok(())
}

fn load_recovery(path: &Path) -> crate::recover::PathRecovery {
    let Ok(text) = fs::read_to_string(path) else {
        return crate::recover::PathRecovery::default();
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| serde_json::from_value(value.get("recovery")?.clone()).ok())
        .unwrap_or_default()
}

pub fn write_recovery_status(path: &Path, recovery: &crate::recover::PathRecovery) -> Result<()> {
    let mut value = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    value["recovery"] = serde_json::to_value(recovery)?;
    value["path_in_use"] = serde_json::json!(recovery.path_in_use);
    value["keyless_blocked_since"] = serde_json::json!(recovery.keyless_blocked_since);
    value["keyless_next_probe_at"] = serde_json::json!(recovery.keyless_next_probe_at);
    value["account_limited_since"] = serde_json::json!(recovery.account_limited_since);
    value["account_next_probe_at"] = serde_json::json!(recovery.account_next_probe_at);
    value["keyless_requests_today"] = serde_json::json!(recovery.keyless_requests_today);
    value["account_requests_today"] = serde_json::json!(recovery.account_requests_today);
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

async fn probe_update_date(client: &ApiClient, rows: &[DbRow]) -> Result<Option<String>, ApiError> {
    let Some(seed) = highest_seeds(rows, 1).into_iter().next() else {
        return Ok(None);
    };
    let record = client.lookup(&seed).await?;
    Ok(record
        .data_date
        .as_deref()
        .and_then(normalize_date_str)
        .or_else(|| {
            client
                .shared_data_date()
                .as_deref()
                .and_then(normalize_date_str)
        }))
}

async fn harvest_into(
    client: &ApiClient,
    rows: &mut [DbRow],
    update_date: &str,
    seed_count: usize,
) -> Result<(), ApiError> {
    let seeds = highest_seeds(rows, seed_count);
    let mut index = index_by_handle(rows);
    for seed in seeds {
        let record = client.lookup(&seed).await?;
        apply_lookup(rows, &mut index, &record, update_date);
        let Some(id) = record.id.clone() else {
            continue;
        };
        let histories = client.histories(&id).await?;
        // Histories items carry the current score. The follower/feed date is
        // when the event happened, often not today's update, so the score date
        // comes from histories[0].date for this run.
        let payload_date = crate::api::latest_history_date(&histories)
            .as_deref()
            .and_then(normalize_date_str);
        if payload_date.as_deref() != Some(update_date) {
            break;
        }
        let mut gained = 0usize;
        for hit in discover_from_histories(&histories) {
            let Some(score) = hit.score_value.clone() else {
                continue;
            };
            let key = handle_key(&hit.handle);
            let Some(&slot) = index.get(&key) else {
                continue;
            };
            if rows[slot].fresh {
                continue;
            }
            rows[slot].score_raw = Some(score.clone());
            rows[slot].score = Some(score);
            rows[slot].tier = tier_label(rows[slot].score.as_ref().and_then(Value::as_f64));
            if hit.followers_value.is_some() {
                rows[slot].followers = hit.followers_value;
            }
            if !hit.tags.is_empty() {
                rows[slot].tags = hit.tags;
            }
            if hit.name.is_some() {
                rows[slot].name = hit.name;
            }
            rows[slot].score_date = Some(update_date.to_string());
            rows[slot].score_source = Some("harvest".into());
            rows[slot].fresh = true;
            gained += 1;
            if rows[slot].profile_url.is_none() {
                rows[slot].profile_url =
                    Some(format!("https://app.sorsa.io/profile/{}", hit.handle));
            }
        }
        if gained == 0 {
            break;
        }
    }
    Ok(())
}

struct LookupCheckpoint<'a> {
    db_path: &'a Path,
    status_path: &'a Path,
    recovery: &'a mut crate::recover::PathRecovery,
    progress: &'a mut ProgressClock,
    keyless: &'a ApiClient,
    account: Option<&'a ApiClient>,
    keyless_before: u64,
    account_before: u64,
}

async fn lookup_remaining(
    client: &ApiClient,
    rows: &mut [DbRow],
    update_date: &str,
    checkpoint: &mut LookupCheckpoint<'_>,
) -> Result<(), ApiError> {
    let pending: Vec<String> = rows
        .iter()
        .filter(|row| !row.fresh)
        .map(|row| row.handle.clone())
        .collect();
    let mut index = index_by_handle(rows);
    let mut done = 0usize;
    for handle in pending {
        match client.lookup(&handle).await {
            Ok(record) => apply_lookup(rows, &mut index, &record, update_date),
            Err(err) if is_rate_limited(&err) || matches!(err, ApiError::Budget(_)) => {
                if let Some(&slot) = index.get(&handle_key(&handle)) {
                    keep_last_good(&mut rows[slot]);
                }
                return Err(err);
            }
            Err(_) => {
                if let Some(&slot) = index.get(&handle_key(&handle)) {
                    keep_last_good(&mut rows[slot]);
                }
            }
        }
        done += 1;
        if checkpoint.progress.due(done) {
            sync_request_counts(
                checkpoint.recovery,
                checkpoint.keyless,
                checkpoint.account,
                checkpoint.keyless_before,
                checkpoint.account_before,
            );
            let requests = checkpoint.keyless.stats().total
                + checkpoint
                    .account
                    .map(|item| item.stats().total)
                    .unwrap_or(0);
            let _ = write_db(checkpoint.db_path, rows);
            let _ = write_progress(checkpoint.status_path, checkpoint.recovery, rows, requests);
        }
    }
    Ok(())
}

fn apply_lookup(
    rows: &mut [DbRow],
    index: &mut HashMap<String, usize>,
    record: &LookupRecord,
    update_date: &str,
) {
    let key = handle_key(&record.handle);
    let Some(&slot) = index.get(&key) else {
        return;
    };
    let date = record.data_date.as_deref().and_then(normalize_date_str);
    if record.status == "ok" && record.score_value.is_some() && date.as_deref() == Some(update_date)
    {
        rows[slot].score_raw = record.score_value.clone();
        rows[slot].score = record.score_value.clone();
        rows[slot].tier = record
            .tier
            .clone()
            .or_else(|| tier_label(record.score_f64()));
        if record.followers.is_some() {
            rows[slot].followers = record.followers.clone();
        }
        if !record.tags.is_empty() {
            rows[slot].tags = record.tags.clone();
        }
        if record.name.is_some() {
            rows[slot].name = record.name.clone();
        }
        if record.profile_url.is_some() {
            rows[slot].profile_url = record.profile_url.clone();
        }
        rows[slot].score_date = Some(update_date.to_string());
        rows[slot].score_source = Some(
            record
                .score_source
                .clone()
                .unwrap_or_else(|| "lookup".into()),
        );
        rows[slot].fresh = true;
    } else if !rows[slot].fresh {
        keep_last_good(&mut rows[slot]);
    }
    let _ = index;
}

fn mark_unfresh(rows: &mut [DbRow], update_date: Option<&str>) {
    for row in rows {
        let fresh = update_date
            .map(|date| row_is_fresh_for(row, date) && row.fresh)
            .unwrap_or(false);
        if !fresh {
            keep_last_good(row);
        }
    }
}

fn highest_seeds(rows: &[DbRow], count: usize) -> Vec<String> {
    let mut ranked: Vec<&DbRow> = rows.iter().filter(|row| row.score.is_some()).collect();
    ranked.sort_by(|a, b| {
        b.score
            .as_ref()
            .and_then(Value::as_f64)
            .partial_cmp(&a.score.as_ref().and_then(Value::as_f64))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seen = HashSet::new();
    ranked
        .into_iter()
        .filter(|row| seen.insert(row.handle.to_ascii_lowercase()))
        .take(count.max(1))
        .map(|row| row.handle.clone())
        .collect()
}

fn handle_key(handle: &str) -> String {
    normalize_handle(handle)
        .unwrap_or_else(|| handle.trim().trim_start_matches('@').to_string())
        .to_ascii_lowercase()
}

fn index_by_handle(rows: &[DbRow]) -> HashMap<String, usize> {
    rows.iter()
        .enumerate()
        .map(|(index, row)| (handle_key(&row.handle), index))
        .collect()
}

async fn sleep_cooldown(cooldown: Duration) {
    if !cooldown.is_zero() {
        tokio::time::sleep(cooldown).await;
    }
}

fn parse_number(value: &str) -> Option<Value> {
    if value.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(value)
        .ok()
        .filter(Value::is_number)
}

fn raw_number(value: &Option<Value>) -> String {
    value.as_ref().map(ToString::to_string).unwrap_or_default()
}

fn split_tags(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value
            .split(['|', ','])
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(ToString::to_string)
            .collect()
    }
}

fn empty_to_none(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

pub fn normalize_db_handle(handle: &str) -> Option<String> {
    normalize_handle(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn last_good_keeps_score_and_date() {
        let mut row = DbRow {
            rank: Some(1),
            handle: "alice".into(),
            name: Some("Alice".into()),
            score: Some(json!(4416.25)),
            tier: Some("Supreme".into()),
            followers: Some(json!(10)),
            tags: vec!["Influencer".into()],
            status_x: Some("aktif".into()),
            score_date: Some("2026-12-30".into()),
            source: Some("daftar kamu".into()),
            profile_url: None,
            fresh: true,
            score_raw: Some(json!(4416.25)),
            score_source: Some("search".into()),
            headers: Vec::new(),
            fields: Vec::new(),
        };
        keep_last_good(&mut row);
        assert_eq!(row.score, Some(json!(4416.25)));
        assert_eq!(row.score_date.as_deref(), Some("2026-12-30"));
        assert!(!row.fresh);
        assert_eq!(row.source.as_deref(), Some("daftar kamu"));
        assert_eq!(row.status_x.as_deref(), Some("aktif"));
    }

    #[test]
    fn csv_round_trip_keeps_raw_score() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("db.csv");
        fs::write(
            &path,
            "rank,handle,name,score,tier,followers,tags,status_x,score_date,source,profile_url\n1,alice,Alice,5230.5547,Supreme,10,Influencer,aktif,2026-12-30,lookup,https://app.sorsa.io/profile/alice\n",
        )
        .unwrap();
        let rows = load_db(&path).unwrap();
        assert_eq!(rows[0].score.as_ref().unwrap().to_string(), "5230.5547");
        write_db(&path, &rows).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("5230.55"), "{written}");
        assert!(written.contains("5230.5547"), "{written}");
        assert!(written.contains("lookup"), "{written}");
        let again = load_db(&path).unwrap();
        assert_eq!(
            again[0].score_raw.as_ref().unwrap().to_string(),
            "5230.5547"
        );
        assert_eq!(again[0].status_x.as_deref(), Some("aktif"));
        assert_eq!(again[0].source.as_deref(), Some("lookup"));
        assert_eq!(again[0].rank, Some(1));
    }
}
