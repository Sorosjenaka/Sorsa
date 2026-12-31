use chrono::Utc;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use tempfile::tempdir;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sorsa-lens"))
}

fn today() -> String {
    format!("{}T00:00:00Z", Utc::now().date_naive())
}

fn yesterday_epoch() -> i64 {
    (Utc::now().date_naive() - chrono::Duration::days(1))
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp()
}

struct Mock {
    base: String,
    hits: Arc<AtomicU64>,
    limited: Arc<AtomicBool>,
}

fn spawn_mock(limited: bool) -> Mock {
    spawn_mock_with_keyless_429(limited, 0)
}

fn spawn_mock_with_keyless_429(limited: bool, keyless_429: u64) -> Mock {
    let hits = Arc::new(AtomicU64::new(0));
    let flag = Arc::new(AtomicBool::new(limited));
    let keyless = Arc::new(AtomicU64::new(keyless_429));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread_hits = hits.clone();
    let thread_flag = flag.clone();
    let thread_keyless = keyless.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let hits = thread_hits.clone();
            let flag = thread_flag.clone();
            let keyless = thread_keyless.clone();
            thread::spawn(move || handle(stream, hits, flag, keyless));
        }
    });
    Mock {
        base: format!("http://{addr}"),
        hits,
        limited: flag,
    }
}

fn handle(
    stream: TcpStream,
    hits: Arc<AtomicU64>,
    limited: Arc<AtomicBool>,
    keyless_429: Arc<AtomicU64>,
) {
    handle_with_mode(stream, hits, limited, keyless_429, false);
}

fn handle_with_mode(
    mut stream: TcpStream,
    hits: Arc<AtomicU64>,
    limited: Arc<AtomicBool>,
    keyless_429: Arc<AtomicU64>,
    premium: bool,
) {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let request = String::from_utf8_lossy(&buf[..n]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    hits.fetch_add(1, Ordering::SeqCst);
    let cookie_present = request
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("cookie:"));
    let remaining = keyless_429.load(Ordering::SeqCst);
    if !cookie_present && remaining > 0 {
        if remaining != u64::MAX {
            keyless_429.fetch_sub(1, Ordering::SeqCst);
        }
        let body = "{}";
        let header = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        return;
    }
    if limited.load(Ordering::SeqCst) {
        let body = "{}";
        let header = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        return;
    }
    let cookie = request
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("cookie:"))
        .unwrap_or("");
    if cookie.to_ascii_lowercase().contains("expired=1") {
        let body = r#"{"error":"Cookie is missing"}"#;
        let header = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        return;
    }
    if cookie.to_ascii_lowercase().contains("quota=1") && path.contains("/search") {
        let body = r#"{"error":"please buy premium for unlimit searches"}"#;
        let header = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        return;
    }
    if premium && path.contains("/search") {
        let body = r#"{"error":"please buy premium for unlimit searches"}"#;
        let header = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        return;
    }
    let body = catalog(path);
    let status = if body.contains("please first login") {
        "400 Bad Request"
    } else {
        "200 OK"
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn catalog(path: &str) -> String {
    let accounts = catalog_accounts();
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.ends_with("/search") {
        let query = path
            .split("query=")
            .nth(1)
            .unwrap_or("")
            .to_ascii_lowercase();
        if query == "fuzzy" {
            return json!({
                "id": "id-other",
                "screen_name": "someoneelse",
                "name": "Other",
                "score_value": 12.5,
                "tags": []
            })
            .to_string();
        }
        if let Some(account) = accounts.get(&query) {
            return json!({
                "id": account.0,
                "screen_name": query,
                "name": account.1,
                "category": "influencer",
                "tags": ["Influencer"],
                "score_value": account.2,
                "score_delta": 0.11201369,
                "followers": account.3,
                "friends": 2,
                "tweets": 3,
                "register_date": 1304870583
            })
            .to_string();
        }
        return json!({ "error": "please first login" }).to_string();
    }
    if path_only.ends_with("/suggest") {
        let query = path
            .split("query=")
            .nth(1)
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(account) = accounts.get(&query) {
            return json!({
                "accounts": [{
                    "id": account.0,
                    "screen_name": query,
                    "name": account.1,
                    "twitter_account": false
                }]
            })
            .to_string();
        }
        return json!({ "accounts": [] }).to_string();
    }
    if let Some(id) = path_only.strip_suffix("/histories") {
        let id = id.trim_start_matches('/');
        let followers = if id == "id-seedhigh" {
            json!([{
                "date": yesterday_epoch(),
                "followers": [{
                    "screen_name": "Harvested1",
                    "name": "Harvested One",
                    "score_value": 910.25123,
                    "followers_value": 41,
                    "tags": ["Influencer"]
                }]
            }])
        } else {
            json!([])
        };
        return json!({
            "histories": [{ "date": today(), "score_delta": 0.11201369 }],
            "feeds": [],
            "followers": followers
        })
        .to_string();
    }
    let id = path_only.trim_start_matches('/');
    for (handle, account) in accounts {
        if account.0 == id {
            return json!({
                "id": account.0,
                "screen_name": handle,
                "name": account.1,
                "category": "influencer",
                "tags": ["Influencer"],
                "score_value": account.2,
                "score_delta": 0.11201369,
                "followers": account.3,
                "friends": 2,
                "tweets": 3,
                "register_date": 1304870583
            })
            .to_string();
        }
    }
    json!({}).to_string()
}

fn catalog_accounts() -> HashMap<String, (&'static str, &'static str, f64, i64)> {
    HashMap::from([
        ("seedhigh".into(), ("id-seedhigh", "Seed High", 2600.5, 110)),
        (
            "harvested1".into(),
            ("id-harvested1", "Harvested One", 999.0, 99),
        ),
        (
            "lookuponly".into(),
            ("id-lookuponly", "Lookup Only", 150.5, 12),
        ),
    ])
}

fn run_refresh(mock: &Mock, db: &std::path::Path, cache: &std::path::Path) -> std::process::Output {
    bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", cache)
        .env("SORSA_NO_BURST", "1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "8",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--keyless-probe-secs",
            "0",
            "--account-probe-secs",
            "0",
            "--max-passes",
            "3",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap()
}

fn score_of(csv: &str, handle: &str) -> String {
    let mut lines = csv.lines();
    let header = lines.next().unwrap();
    let cols: Vec<&str> = header.split(',').collect();
    let handle_at = cols.iter().position(|col| *col == "handle").unwrap();
    let score_at = cols.iter().position(|col| *col == "score").unwrap();
    for line in lines {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.get(handle_at) == Some(&handle) {
            return parts.get(score_at).unwrap_or(&"").to_string();
        }
    }
    String::new()
}

#[test]
fn refresh_harvests_then_looks_up_and_keeps_raw_scores() {
    let mock = spawn_mock(false);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let output = run_refresh(&mock, &db, &dir.path().join("ids.json"));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "seedhigh"), "2600.50");
    assert_eq!(score_of(&csv, "harvested1"), "910.25");
    assert_eq!(score_of(&csv, "lookuponly"), "150.50");
    assert!(csv.contains("910.25123"), "{csv}");
    assert!(csv.contains("harvest"), "{csv}");
    assert!(csv.contains("daftar kamu"), "{csv}");
    assert!(csv.contains("sampel 200"), "{csv}");
    assert!(csv.contains("keduanya"), "{csv}");
    assert!(csv.contains("aktif"), "{csv}");
    assert!(
        csv.lines().nth(1).unwrap().starts_with("1,seedhigh,"),
        "{csv}"
    );
    assert!(csv.contains(",true"));
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("db.csv.refresh.json")).unwrap())
            .unwrap();
    assert_eq!(report["fresh"], 3);
    assert_eq!(report["stale"], 0);
    assert!(report["requests"].as_u64().unwrap() > 0);
}

#[test]
fn rate_limit_keeps_last_good_scores_and_does_not_exit_3() {
    let mock = spawn_mock(true);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let before = std::fs::read_to_string(&db).unwrap();
    let output = run_refresh(&mock, &db, &dir.path().join("ids.json"));
    assert_ne!(output.status.code(), Some(3));
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "seedhigh"), "2500.50");
    assert_eq!(score_of(&csv, "harvested1"), "800.25");
    assert_eq!(score_of(&csv, "lookuponly"), "120.00");
    assert!(!csv.contains(",0,") && !score_of(&csv, "seedhigh").is_empty());
    assert!(csv.contains("false"));
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("db.csv.refresh.json")).unwrap())
            .unwrap();
    assert!(report["http_429"].as_u64().unwrap() > 0, "{report}");
    assert_eq!(report["stale"], 3);
    let last_good = std::fs::read_to_string(dir.path().join("db.csv.last-good.csv")).unwrap();
    assert!(last_good.contains("2500.5"));
    assert!(before.contains("2500.5"));
    let _ = mock.limited;
    let _ = mock.hits;
}

#[test]
fn check_and_merge_export_text() {
    let dir = tempdir().unwrap();
    let export = dir.path().join("export.txt");
    std::fs::write(
        &export,
        "  1. @garyvee          | Skor 4416 | Influencer | aktif\n2. @GaryVee | Skor 4400 | Influencer | aktif\n",
    )
    .unwrap();
    let check = bin()
        .args(["check", export.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&check.stdout);
    assert!(stdout.contains("duplicates:"), "{stdout}");
    assert!(stdout.contains("no date in source"), "{stdout}");
    assert!(stdout.contains("stale: 0"), "{stdout}");

    let merged = dir.path().join("merged.csv");
    let today = Utc::now().date_naive();
    let fresh = dir.path().join("fresh.csv");
    std::fs::write(
        &fresh,
        format!(
            "handle,score_value,followers,score_date,tags\nalice,10.5,3,{today},Influencer\nbob,20,4,{today},\n"
        ),
    )
    .unwrap();
    let merge = bin()
        .args([
            "merge",
            fresh.to_str().unwrap(),
            "--out",
            merged.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        merge.status.success(),
        "{}",
        String::from_utf8_lossy(&merge.stderr)
    );
    let csv = std::fs::read_to_string(&merged).unwrap();
    assert!(csv.starts_with("rank,handle,score,score_raw"));
    assert!(csv.contains("1,bob,20.00,20"));
}

#[tokio::test]
async fn search_keeps_exact_match_and_treats_login_400_as_missing() {
    let mock = spawn_mock(false);
    let client = sorsa_lens::api::ApiClient::with_base(&mock.base, 1, 0)
        .unwrap()
        .with_lookup_path(sorsa_lens::api::LookupPath::Search);
    let found = client.lookup("lookuponly").await.unwrap();
    assert_eq!(found.status, "ok");
    assert_eq!(found.score_value.as_ref().unwrap().to_string(), "150.5");
    assert_eq!(found.score_source.as_deref(), Some("search"));
    assert!(found.data_date.is_some());

    let fuzzy = client.lookup("fuzzy").await.unwrap();
    assert_eq!(fuzzy.status, "no_profile");
    assert!(fuzzy.score_value.is_none());

    let missing = client.lookup("nobody").await.unwrap();
    assert_eq!(missing.status, "no_profile");
}

#[tokio::test]
async fn premium_search_limit_is_a_rate_limit() {
    let mock = spawn_premium_mock();
    let client = sorsa_lens::api::ApiClient::with_base(&mock.base, 1, 0)
        .unwrap()
        .with_lookup_path(sorsa_lens::api::LookupPath::Search)
        .with_long_limit(true);
    let err = client.lookup("lookuponly").await.unwrap_err();
    assert!(sorsa_lens::api::is_rate_limited(&err), "{err}");
}

#[tokio::test]
async fn burst_guard_blocks_the_request_after_the_limit() {
    let mock = spawn_mock(false);
    let client = sorsa_lens::api::ApiClient::with_base(&mock.base, 1, 0)
        .unwrap()
        .with_lookup_path(sorsa_lens::api::LookupPath::Search)
        .with_burst_guard(true)
        .with_burst_limits(3, std::time::Duration::from_millis(350));
    client.lookup("lookuponly").await.unwrap();
    let started = std::time::Instant::now();
    client.lookup("seedhigh").await.unwrap();
    client.lookup("harvested1").await.unwrap();
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(200),
        "burst guard should delay requests past the window, elapsed {:?}",
        started.elapsed()
    );
}

#[test]
fn expired_token_falls_back_to_keyless_and_is_not_written() {
    let mock = spawn_mock(false);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .env("SORSA_TOKEN", "expired=1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "8",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--keyless-probe-secs",
            "0",
            "--account-probe-secs",
            "0",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "lookuponly"), "150.50");
    let status = std::fs::read_to_string(dir.path().join("db.csv.status.json")).unwrap();
    let report = std::fs::read_to_string(dir.path().join("db.csv.refresh.json")).unwrap();
    assert!(!status.contains("expired=1"), "{status}");
    assert!(!report.contains("expired=1"), "{report}");
    assert!(status.contains("\"path_in_use\": \"keyless\"") || status.contains("keyless"));
}

#[test]
fn account_quota_falls_back_to_paced_keyless() {
    let mock = spawn_mock_with_keyless_429(false, u64::MAX);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .env("SORSA_TOKEN", "quota=1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "2",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--keyless-probe-secs",
            "0",
            "--account-probe-secs",
            "0",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(3));
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "seedhigh"), "2500.50");
    let status = std::fs::read_to_string(dir.path().join("db.csv.status.json")).unwrap();
    assert!(status.contains("account_limited_since"), "{status}");
    assert!(!status.contains("quota=1"), "{status}");
}

#[test]
fn keyless_limit_recovers_and_switches_back() {
    let mock = spawn_mock_with_keyless_429(false, 1);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .env("SORSA_TOKEN", "ok=1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "8",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--keyless-probe-secs",
            "0",
            "--account-probe-secs",
            "0",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "lookuponly"), "150.50");
    let status = std::fs::read_to_string(dir.path().join("db.csv.status.json")).unwrap();
    assert!(status.contains("\"path_in_use\": \"keyless\""), "{status}");
    let shown = bin()
        .args(["status", db.to_str().unwrap()])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&shown.stdout);
    assert!(stdout.contains("path keyless"), "{stdout}");
}

#[test]
fn both_paths_limited_keep_last_good() {
    let mock = spawn_mock(true);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .env("SORSA_TOKEN", "ok=1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "2",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--keyless-probe-secs",
            "1",
            "--account-probe-secs",
            "1",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(3));
    let csv = std::fs::read_to_string(&db).unwrap();
    assert_eq!(score_of(&csv, "seedhigh"), "2500.50");
    assert_eq!(score_of(&csv, "lookuponly"), "120.00");
    let status = std::fs::read_to_string(dir.path().join("db.csv.status.json")).unwrap();
    assert!(status.contains("keyless_blocked_since"), "{status}");
    assert!(status.contains("account_limited_since"), "{status}");
}

#[test]
fn refresh_keeps_daily_request_totals_and_status_json() {
    let mock = spawn_mock(false);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::copy("tests/fixtures/sample-db.csv", &db).unwrap();
    let first = run_refresh(&mock, &db, &dir.path().join("ids.json"));
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let status_path = dir.path().join("db.csv.status.json");
    let first_status: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&status_path).unwrap()).unwrap();
    let first_total = first_status["keyless_requests_today"].as_u64().unwrap();
    assert!(first_total > 0, "{first_status}");
    assert!(
        String::from_utf8_lossy(&first.stderr).contains("progress"),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );

    let second = run_refresh(&mock, &db, &dir.path().join("ids.json"));
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second_status: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&status_path).unwrap()).unwrap();
    let second_total = second_status["keyless_requests_today"].as_u64().unwrap();
    assert!(
        second_total >= first_total,
        "first {first_total} second {second_total} {second_status}"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("db.csv.refresh.json")).unwrap())
            .unwrap();
    assert_eq!(report["requests"], 0);

    let shown = bin()
        .args(["status", db.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(shown.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(payload["path_in_use"], "keyless");
    assert_eq!(payload["keyless_requests_today"], second_total);
}

#[test]
fn unfresh_rows_stop_after_max_passes_without_a_rate_limit() {
    let mock = spawn_mock(false);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::write(
        &db,
        "rank,handle,name,score,tier,followers,tags,status_x,score_date,source,profile_url\n1,seedhigh,Seed High,2500.5,Supreme,100,Influencer,aktif,2026-12-30,daftar kamu,https://app.sorsa.io/profile/seedhigh\n2,nobody,Nobody,10,Unknown,1,,aktif,2026-12-30,sampel 200,https://app.sorsa.io/profile/nobody\n",
    )
    .unwrap();
    let started = std::time::Instant::now();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "8",
            "--cooldown-secs",
            "0",
            "--seeds",
            "1",
            "--max-passes",
            "2",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert_ne!(output.status.code(), Some(3));
    assert!(started.elapsed() < std::time::Duration::from_secs(6));
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("db.csv.refresh.json")).unwrap())
            .unwrap();
    assert_eq!(report["passes"], 2);
    assert_eq!(report["stale"], 1);
    let csv = std::fs::read_to_string(&db).unwrap();
    assert!(csv.contains("sampel 200"), "{csv}");
    assert_eq!(score_of(&csv, "nobody"), "10.00");
    assert_eq!(score_of(&csv, "seedhigh"), "2600.50");
}

#[test]
fn harvest_stops_after_a_seed_adds_nothing() {
    let mock = spawn_mock(false);
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.csv");
    std::fs::write(
        &db,
        "rank,handle,name,score,tier,followers,tags,status_x,score_date,source,profile_url\n1,lookuponly,Lookup Only,3000,Supreme,9,,aktif,2026-12-30,daftar kamu,https://app.sorsa.io/profile/lookuponly\n2,harvested1,Harvested One,800.25,Credible,40,Influencer,aktif,2026-12-30,sampel 200,https://app.sorsa.io/profile/harvested1\n3,seedhigh,Seed High,2500.5,Supreme,100,Influencer,aktif,2026-12-30,keduanya,https://app.sorsa.io/profile/seedhigh\n",
    )
    .unwrap();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .args([
            "refresh-db",
            db.to_str().unwrap(),
            "--pace-ms",
            "0",
            "--hourly-budget",
            "10000",
            "--deadline-secs",
            "8",
            "--cooldown-secs",
            "0",
            "--seeds",
            "2",
            "--pass-cooldown-secs",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&db).unwrap();
    // lookuponly is the top seed and its histories add no DB rows, so harvest stops
    // before seedhigh. harvested1 is then filled by search (999), not harvest (910.25123).
    assert_eq!(score_of(&csv, "harvested1"), "999.00");
    assert!(!csv.contains("910.25123"), "{csv}");
}

fn spawn_premium_mock() -> Mock {
    let hits = Arc::new(AtomicU64::new(0));
    let flag = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread_hits = hits.clone();
    let thread_flag = flag.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let hits = thread_hits.clone();
            let flag = thread_flag.clone();
            thread::spawn(move || {
                handle_with_mode(stream, hits, flag, Arc::new(AtomicU64::new(0)), true)
            });
        }
    });
    Mock {
        base: format!("http://{addr}"),
        hits,
        limited: flag,
    }
}
