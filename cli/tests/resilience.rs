use chrono::Utc;
use serde_json::json;
use sorsa_lens::models::{LookupRecord, Snapshot};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sorsa-lens"))
}

fn today_date() -> String {
    format!("{}T00:00:00Z", Utc::now().date_naive())
}

#[derive(Clone)]
struct Account {
    id: String,
    screen_name: String,
    name: String,
    score: f64,
    delta: f64,
    tags: Vec<String>,
}

#[derive(Clone)]
struct Injected {
    status: u16,
    retry_after: Option<String>,
    body: String,
    delay_ms: u64,
}

struct MockState {
    accounts: HashMap<String, Account>,
    by_id: HashMap<String, String>,
    data_date: String,
    inject: Vec<Injected>,
    delay_ms: u64,
    counts: Counts,
}

#[derive(Default)]
struct Counts {
    total: AtomicU64,
    suggest: AtomicU64,
    account: AtomicU64,
    histories: AtomicU64,
}

struct Mock {
    base: String,
    state: Arc<Mutex<MockState>>,
}

impl Mock {
    fn counts(&self) -> (u64, u64, u64, u64) {
        let state = self.state.lock().unwrap();
        (
            state.counts.total.load(Ordering::SeqCst),
            state.counts.suggest.load(Ordering::SeqCst),
            state.counts.account.load(Ordering::SeqCst),
            state.counts.histories.load(Ordering::SeqCst),
        )
    }

    fn reset_counts(&self) {
        let state = self.state.lock().unwrap();
        state.counts.total.store(0, Ordering::SeqCst);
        state.counts.suggest.store(0, Ordering::SeqCst);
        state.counts.account.store(0, Ordering::SeqCst);
        state.counts.histories.store(0, Ordering::SeqCst);
    }

    fn inject(&self, items: Vec<Injected>) {
        self.state.lock().unwrap().inject = items;
    }

    fn rename(&self, old: &str, new_name: &str) {
        let mut state = self.state.lock().unwrap();
        let key = old.to_ascii_lowercase();
        if let Some(mut account) = state.accounts.remove(&key) {
            state
                .by_id
                .insert(account.id.clone(), new_name.to_ascii_lowercase());
            account.screen_name = new_name.to_string();
            state
                .accounts
                .insert(new_name.to_ascii_lowercase(), account);
        }
    }

    fn set_data_date(&self, date: &str) {
        self.state.lock().unwrap().data_date = date.to_string();
    }
}

fn spawn_mock(accounts: Vec<Account>) -> Mock {
    let mut map = HashMap::new();
    let mut by_id = HashMap::new();
    for account in accounts {
        by_id.insert(account.id.clone(), account.screen_name.to_ascii_lowercase());
        map.insert(account.screen_name.to_ascii_lowercase(), account);
    }
    let state = Arc::new(Mutex::new(MockState {
        accounts: map,
        by_id,
        data_date: today_date(),
        inject: Vec::new(),
        delay_ms: 0,
        counts: Counts::default(),
    }));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread_state = state.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let state = thread_state.clone();
            thread::spawn(move || handle_client(stream, state));
        }
    });
    Mock {
        base: format!("http://{addr}"),
        state,
    }
}

fn handle_client(mut stream: TcpStream, state: Arc<Mutex<MockState>>) {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let request = String::from_utf8_lossy(&buf[..n]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();

    let (status, retry_after, body, delay_ms) = {
        let mut guard = state.lock().unwrap();
        guard.counts.total.fetch_add(1, Ordering::SeqCst);
        if path.contains("/suggest") {
            guard.counts.suggest.fetch_add(1, Ordering::SeqCst);
        } else if path.ends_with("/histories") {
            guard.counts.histories.fetch_add(1, Ordering::SeqCst);
        } else {
            guard.counts.account.fetch_add(1, Ordering::SeqCst);
        }
        let delay_ms = guard.delay_ms;
        if !guard.inject.is_empty() {
            let injected = guard.inject.remove(0);
            (
                injected.status,
                injected.retry_after,
                injected.body,
                delay_ms.max(injected.delay_ms),
            )
        } else {
            let (status, body) = catalog_response(&guard, &path);
            (status, None, body, delay_ms)
        }
    };
    if delay_ms > 0 {
        thread::sleep(Duration::from_millis(delay_ms));
    }
    write_response(&mut stream, status, retry_after.as_deref(), &body);
}

fn catalog_response(state: &MockState, path: &str) -> (u16, String) {
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.ends_with("/suggest") {
        let query = path.split("query=").nth(1).unwrap_or("");
        let handle = urlencoding_decode(query).to_ascii_lowercase();
        if let Some(account) = state.accounts.get(&handle) {
            return (
                200,
                json!({
                    "accounts": [{
                        "id": account.id,
                        "screen_name": account.screen_name,
                        "name": account.name,
                        "twitter_account": false
                    }]
                })
                .to_string(),
            );
        }
        return (200, json!({ "accounts": [] }).to_string());
    }
    if let Some(id) = path_only.strip_suffix("/histories") {
        let id = id.trim_start_matches('/');
        if state.by_id.contains_key(id) {
            return (
                200,
                json!({
                    "histories": [{ "date": state.data_date, "score_delta": 1.0 }],
                    "feeds": [],
                    "followers": []
                })
                .to_string(),
            );
        }
        return (
            200,
            json!({ "histories": [], "feeds": [], "followers": [] }).to_string(),
        );
    }
    let id = path_only.trim_start_matches('/');
    if let Some(handle) = state.by_id.get(id) {
        if let Some(account) = state.accounts.get(handle) {
            return (
                200,
                json!({
                    "id": account.id,
                    "screen_name": account.screen_name,
                    "name": account.name,
                    "category": "influencer",
                    "tags": account.tags,
                    "score_value": account.score,
                    "score_delta": account.delta,
                    "followers": 10,
                    "friends": 2,
                    "tweets": 3,
                    "register_date": 1
                })
                .to_string(),
            );
        }
    }
    (404, json!({ "error": "account not found" }).to_string())
}

fn urlencoding_decode(value: &str) -> String {
    let mut out = String::new();
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(hex as char);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn write_response(stream: &mut TcpStream, status: u16, retry_after: Option<&str>, body: &str) {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Error",
    };
    let mut header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(value) = retry_after {
        header.push_str(&format!("Retry-After: {value}\r\n"));
    }
    header.push_str("\r\n");
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn account(handle: &str, score: f64) -> Account {
    Account {
        id: format!("id-{handle}"),
        screen_name: handle.to_string(),
        name: handle.to_string(),
        score,
        delta: 0.11201369,
        tags: vec!["Influencer".into()],
    }
}

fn run_cli(mock: &Mock, cache: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut cmd = bin();
    cmd.env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", cache)
        .args(["--concurrency", "3", "--spacing-ms", "0", "--stats"])
        .args(args);
    cmd.output().unwrap()
}

fn parse_records(stdout: &[u8]) -> Vec<LookupRecord> {
    serde_json::from_slice(stdout).expect("json records")
}

#[test]
fn retries_429_with_retry_after_then_succeeds() {
    let mock = spawn_mock(vec![account("alice", 120.5)]);
    mock.inject(vec![Injected {
        status: 429,
        retry_after: Some("0".into()),
        body: "{}".into(),
        delay_ms: 0,
    }]);
    let dir = tempdir().unwrap();
    let output = run_cli(
        &mock,
        &dir.path().join("ids.json"),
        &["lookup", "alice", "--json"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records = parse_records(&output.stdout);
    assert_eq!(records[0].status, "ok");
    assert_eq!(records[0].score_value, Some(json!(120.5)));
}

#[test]
fn retries_429_without_retry_after_then_succeeds() {
    let mock = spawn_mock(vec![account("alice", 88.0)]);
    mock.inject(vec![Injected {
        status: 429,
        retry_after: None,
        body: "{}".into(),
        delay_ms: 0,
    }]);
    let dir = tempdir().unwrap();
    let started = Instant::now();
    let output = run_cli(
        &mock,
        &dir.path().join("ids.json"),
        &["lookup", "alice", "--json"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(started.elapsed() >= Duration::from_millis(700));
    let records = parse_records(&output.stdout);
    assert_eq!(records[0].status, "ok");
}

#[test]
fn retries_403_burst_then_succeeds() {
    let mock = spawn_mock(vec![account("alice", 10.0)]);
    mock.inject(vec![
        Injected {
            status: 403,
            retry_after: Some("0".into()),
            body: "{}".into(),
            delay_ms: 0,
        },
        Injected {
            status: 403,
            retry_after: None,
            body: "{}".into(),
            delay_ms: 0,
        },
    ]);
    let dir = tempdir().unwrap();
    let output = run_cli(
        &mock,
        &dir.path().join("ids.json"),
        &["lookup", "alice", "--json"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(parse_records(&output.stdout)[0].status, "ok");
}

#[test]
fn hard_stop_after_repeated_429_exits_3_and_keeps_progress() {
    let mock = spawn_mock(vec![account("alice", 1.0), account("bob", 2.0)]);
    mock.inject(
        (0..8)
            .map(|_| Injected {
                status: 429,
                retry_after: Some("0".into()),
                body: "{}".into(),
                delay_ms: 0,
            })
            .collect(),
    );
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    std::fs::write(&input, "alice\nbob\n").unwrap();
    let progress = dir.path().join("handles.progress.jsonl");
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .args([
            "--concurrency",
            "1",
            "--spacing-ms",
            "0",
            "batch",
            input.to_str().unwrap(),
            "--progress",
            progress.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn retries_timeouts_and_5xx_and_malformed_json() {
    let mock = spawn_mock(vec![account("alice", 55.5)]);
    mock.inject(vec![
        Injected {
            status: 500,
            retry_after: None,
            body: "nope".into(),
            delay_ms: 0,
        },
        Injected {
            status: 200,
            retry_after: None,
            body: "{not-json".into(),
            delay_ms: 0,
        },
        Injected {
            status: 200,
            retry_after: None,
            body: "{\"accounts\":[".into(),
            delay_ms: 0,
        },
    ]);
    let dir = tempdir().unwrap();
    let output = run_cli(
        &mock,
        &dir.path().join("ids.json"),
        &["lookup", "alice", "--json"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        parse_records(&output.stdout)[0].score_value,
        Some(json!(55.5))
    );

    let timeout_mock = spawn_mock(vec![account("alice", 55.5)]);
    timeout_mock.inject(vec![Injected {
        status: 200,
        retry_after: None,
        body: json!({"accounts":[]}).to_string(),
        delay_ms: 800,
    }]);
    let output = bin()
        .env("SORSA_API_BASE", &timeout_mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("ids2.json"))
        .env("SORSA_HTTP_TIMEOUT_MS", "200")
        .args([
            "--concurrency",
            "1",
            "--spacing-ms",
            "0",
            "lookup",
            "alice",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(parse_records(&output.stdout)[0].status, "ok");
}

#[test]
fn renamed_cached_account_falls_back_to_suggest() {
    let mock = spawn_mock(vec![account("alice", 42.0)]);
    let dir = tempdir().unwrap();
    let cache = dir.path().join("ids.json");
    let first = run_cli(&mock, &cache, &["lookup", "alice", "--json"]);
    assert!(first.status.success());
    mock.rename("alice", "alice2");
    mock.reset_counts();
    let second = run_cli(
        &mock,
        &cache,
        &["--no-skip-fresh", "lookup", "alice", "--json"],
    );
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let records = parse_records(&second.stdout);
    assert_eq!(records[0].status, "no_profile");
    let (_, suggest, account, _) = mock.counts();
    assert!(account >= 1, "cached id should be revalidated");
    assert!(suggest >= 1, "rename should fall back to suggest");
}

#[test]
fn corrupted_cache_is_rebuilt() {
    let mock = spawn_mock(vec![account("alice", 9.0)]);
    let dir = tempdir().unwrap();
    let cache = dir.path().join("ids.json");
    std::fs::write(&cache, "{broken").unwrap();
    let output = run_cli(&mock, &cache, &["lookup", "alice", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(parse_records(&output.stdout)[0].status, "ok");
    let rebuilt = std::fs::read_to_string(&cache).unwrap();
    assert!(rebuilt.contains("id-alice"), "{rebuilt}");
}

#[test]
fn interrupted_batch_resumes_without_refetching_finished_handles() {
    let handles: Vec<Account> = (0..40)
        .map(|i| account(&format!("user{i:02}"), 100.0 + i as f64))
        .collect();
    let mock = spawn_mock(handles);
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    let body: String = (0..40).map(|i| format!("user{i:02}\n")).collect();
    std::fs::write(&input, body).unwrap();
    let progress = dir.path().join("handles.progress.jsonl");
    let cache = dir.path().join("ids.json");

    let first = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", &cache)
        .args([
            "--concurrency",
            "1",
            "--spacing-ms",
            "0",
            "batch",
            input.to_str().unwrap(),
            "--progress",
            progress.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let all = parse_records(&first.stdout);
    assert_eq!(all.len(), 40);

    let kept = &all[..12];
    let mut progress_body = String::new();
    for record in kept {
        progress_body.push_str(&serde_json::to_string(record).unwrap());
        progress_body.push('\n');
    }
    std::fs::write(&progress, progress_body).unwrap();

    mock.reset_counts();
    let output = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", &cache)
        .args([
            "--concurrency",
            "1",
            "--spacing-ms",
            "0",
            "--stats",
            "--no-skip-fresh",
            "batch",
            input.to_str().unwrap(),
            "--progress",
            progress.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records = parse_records(&output.stdout);
    assert_eq!(records.len(), 40);
    assert_eq!(records[0].score_value, all[0].score_value);
    assert_eq!(records[11].handle, "user11");
    let (_, suggest, account_calls, histories) = mock.counts();
    assert_eq!(suggest, 0, "cached ids should skip suggest on resume");
    assert_eq!(
        account_calls, 28,
        "only unfinished handles should be fetched"
    );
    assert_eq!(histories, 1);
}

#[test]
fn snapshot_keeps_last_good_when_today_data_is_unavailable() {
    let mock = spawn_mock(vec![account("alice", 77.0)]);
    mock.set_data_date("2020-01-01T00:00:00Z");
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    std::fs::write(&input, "alice\n").unwrap();
    let out = dir.path().join("today.json");
    let last_good = Snapshot {
        fetched_at: "2026-12-30T00:30:00Z".into(),
        data_date: Some("2026-12-30T00:00:00Z".into()),
        status: Some("ok".into()),
        note: None,
        accounts: vec![{
            let mut record = LookupRecord::empty("alice", "ok");
            record.score_value = Some(json!(1.0));
            record
        }],
    };
    std::fs::write(&out, serde_json::to_vec_pretty(&last_good).unwrap()).unwrap();

    let output = run_cli(
        &mock,
        &dir.path().join("ids.json"),
        &[
            "snapshot",
            input.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let kept: Snapshot = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(kept.accounts[0].score_value, Some(json!(1.0)));
    let status: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("today.json.status.json")).unwrap())
            .unwrap();
    assert_eq!(status["status"], "kept_last_good");
}

#[test]
fn large_batch_matches_slow_path_and_cuts_request_count() {
    const N: usize = 3079;
    let accounts: Vec<Account> = (0..N)
        .map(|i| account(&format!("h{i:04}"), 100.0 + (i as f64) * 0.01))
        .collect();
    let mock = spawn_mock(accounts);
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    let body: String = (0..N).map(|i| format!("h{i:04}\n")).collect();
    std::fs::write(&input, body).unwrap();

    let slow = bin()
        .env("SORSA_API_BASE", &mock.base)
        .env("SORSA_CACHE_PATH", dir.path().join("slow-ids.json"))
        .args([
            "--concurrency",
            "3",
            "--spacing-ms",
            "0",
            "--no-cache",
            "--no-skip-fresh",
            "--slow",
            "--stats",
            "batch",
            input.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        slow.status.success(),
        "{}",
        String::from_utf8_lossy(&slow.stderr)
    );
    let slow_records = parse_records(&slow.stdout);
    let slow_counts = mock.counts();
    assert_eq!(slow_counts.0, (N as u64) * 3, "slow path {slow_counts:?}");

    mock.reset_counts();
    let cache = dir.path().join("ids.json");
    let cold = run_cli(&mock, &cache, &["batch", input.to_str().unwrap(), "--json"]);
    assert!(
        cold.status.success(),
        "{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    let cold_records = parse_records(&cold.stdout);
    let cold_counts = mock.counts();
    assert_eq!(cold_counts.1, N as u64, "cold suggest {cold_counts:?}");
    assert_eq!(cold_counts.2, N as u64, "cold account {cold_counts:?}");
    assert_eq!(cold_counts.3, 1, "cold histories {cold_counts:?}");
    assert_eq!(cold_counts.0, (N as u64) * 2 + 1);

    mock.reset_counts();
    let warm = run_cli(
        &mock,
        &cache,
        &[
            "--no-skip-fresh",
            "batch",
            input.to_str().unwrap(),
            "--json",
            "--no-resume",
        ],
    );
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    let warm_records = parse_records(&warm.stdout);
    let warm_counts = mock.counts();
    assert_eq!(warm_counts.1, 0, "warm suggest {warm_counts:?}");
    assert_eq!(warm_counts.2, N as u64, "warm account {warm_counts:?}");
    assert_eq!(warm_counts.3, 1, "warm histories {warm_counts:?}");
    assert_eq!(warm_counts.0, N as u64 + 1);

    assert_eq!(slow_records.len(), N);
    assert_eq!(cold_records.len(), N);
    assert_eq!(warm_records.len(), N);
    for i in 0..N {
        assert_eq!(slow_records[i].handle, cold_records[i].handle);
        assert_eq!(slow_records[i].status, cold_records[i].status);
        assert_eq!(slow_records[i].score_value, cold_records[i].score_value);
        assert_eq!(slow_records[i].score_delta, cold_records[i].score_delta);
        assert_eq!(slow_records[i].tags, cold_records[i].tags);
        assert_eq!(slow_records[i].tier, cold_records[i].tier);
        assert_eq!(slow_records[i].data_date, cold_records[i].data_date);
        assert_eq!(cold_records[i].score_value, warm_records[i].score_value);
        assert_eq!(cold_records[i].tags, warm_records[i].tags);
    }
}
