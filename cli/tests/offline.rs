use chrono::Utc;
use serde_json::json;
use sorsa_lens::api::ApiClient;
use sorsa_lens::models::LookupRecord;
use sorsa_lens::output::{write_lookups, Format};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::tempdir;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sorsa-lens"))
}

#[test]
fn batch_rejects_unknown_format_before_writing_progress() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    std::fs::write(&input, "alice\n").unwrap();
    let output = bin()
        .args([
            "batch",
            input.to_str().unwrap(),
            "--format",
            "nope",
            "--spacing-ms",
            "0",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown format"), "{stderr}");
    assert!(!dir.path().join("handles.txt.progress.jsonl").exists());
}

#[test]
fn lookup_csv_leaves_missing_numbers_empty() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("out.csv");
    let mut record = LookupRecord::empty("alice", "no_score");
    record.screen_name = Some("alice".into());
    write_lookups(&[record], Format::Csv, Some(&path)).unwrap();
    let csv = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(
        lines[0],
        "handle,status,id,screen_name,name,category,tags,score_value,score_delta,followers,friends,tweets,register_date,data_date,score_date,age_days,score_source,fresh,stale_reason,tier,profile_url,error"
    );
    assert!(lines[1].starts_with("alice,no_score,,alice,"));
    assert!(lines[1].contains(",,,,"));
}

struct MockResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn spawn_mock(routes: Arc<Mutex<HashMap<String, Vec<MockResponse>>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(_) => break,
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let key = path.clone();
            let fallback = path.split('?').next().unwrap_or(&path).to_string();
            let mut map = routes.lock().unwrap();
            let queue = if map.contains_key(&key) {
                map.entry(key).or_default()
            } else {
                map.entry(fallback).or_default()
            };
            let response = if queue.is_empty() {
                MockResponse {
                    status: 404,
                    headers: vec![],
                    body: "null".into(),
                }
            } else {
                queue.remove(0)
            };
            drop(map);
            let mut header_block = format!(
                "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                response.status,
                response.body.len()
            );
            if response.status == 429 {
                header_block = format!(
                    "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    response.body.len()
                );
            }
            for (name, value) in response.headers {
                header_block.push_str(&format!("{name}: {value}\r\n"));
            }
            header_block.push_str("\r\n");
            let _ = stream.write_all(header_block.as_bytes());
            let _ = stream.write_all(response.body.as_bytes());
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn lookup_retries_after_429_then_succeeds() {
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![
                MockResponse {
                    status: 429,
                    headers: vec![("Retry-After".into(), "0".into())],
                    body: "{}".into(),
                },
                MockResponse {
                    status: 200,
                    headers: vec![],
                    body: json!({
                        "accounts": [{
                            "id": "abc",
                            "screen_name": "alice",
                            "twitter_account": false
                        }]
                    })
                    .to_string(),
                },
            ],
        ),
        (
            "/abc".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "id": "abc",
                    "screen_name": "alice",
                    "name": "Alice",
                    "score_value": 120.5,
                    "score_delta": 1.25,
                    "tags": ["Influencer"]
                })
                .to_string(),
            }],
        ),
        (
            "/abc/histories".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "histories": [{ "date": "2026-12-31T00:00:00Z", "score_delta": 1.25 }]
                })
                .to_string(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("alice").await.expect("lookup");
    assert_eq!(record.status, "ok");
    assert_eq!(record.score_value, Some(json!(120.5)));
    assert_eq!(record.tags, vec!["Influencer".to_string()]);
}

#[tokio::test]
async fn lookup_skips_suggest_rows_without_screen_name() {
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "accounts": [
                        { "id": "bad" },
                        { "id": "abc", "screen_name": "alice", "twitter_account": false }
                    ]
                })
                .to_string(),
            }],
        ),
        (
            "/abc".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "id": "abc",
                    "screen_name": "alice",
                    "score_value": 10.0
                })
                .to_string(),
            }],
        ),
        (
            "/abc/histories".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({ "histories": [] }).to_string(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = tokio::time::timeout(Duration::from_secs(5), client.lookup("alice"))
        .await
        .expect("timed out")
        .expect("lookup");
    assert_eq!(record.status, "ok");
    assert_eq!(record.id.as_deref(), Some("abc"));
}

#[tokio::test]
async fn lookup_falls_back_to_search_when_suggest_misses_exact_handle() {
    let other_accounts: Vec<serde_json::Value> = (1..=10)
        .map(|i| {
            json!({
                "id": format!("other{i}"),
                "screen_name": format!("zack_other_{i}"),
                "twitter_account": false
            })
        })
        .collect();
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({ "accounts": other_accounts }).to_string(),
            }],
        ),
        (
            "/search".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "id": "zack-id",
                    "screen_name": "zack",
                    "name": "Zack Rosen",
                    "score_value": 423.63074,
                    "score_delta": 0.23,
                    "tags": ["Influencer"]
                })
                .to_string(),
            }],
        ),
        (
            "/zack-id/histories".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "histories": [{ "date": "2026-12-31T00:00:00Z", "score_delta": 0.23 }]
                })
                .to_string(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("zack").await.expect("lookup");
    assert_eq!(record.status, "ok");
    assert_eq!(record.id.as_deref(), Some("zack-id"));
    assert_eq!(record.score_value, Some(json!(423.63074)));
    assert_eq!(record.tags, vec!["Influencer".to_string()]);
}

#[tokio::test]
async fn lookup_skips_search_when_suggest_is_empty() {
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({ "accounts": [] }).to_string(),
            }],
        ),
        (
            "/search".into(),
            vec![MockResponse {
                status: 500,
                headers: vec![],
                body: "should not be called".into(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("nobody_here_123").await.expect("lookup");
    assert_eq!(record.status, "no_profile");
}

#[tokio::test]
async fn lookup_falls_back_to_search_for_short_handle_when_suggest_is_empty() {
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({ "accounts": [] }).to_string(),
            }],
        ),
        (
            "/search".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "id": "x-id",
                    "screen_name": "X",
                    "name": "X",
                    "score_value": 3347.7417,
                    "score_delta": 1.2,
                    "tags": ["Project"]
                })
                .to_string(),
            }],
        ),
        (
            "/x-id/histories".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "histories": [{ "date": "2027-01-01T00:00:00Z", "score_delta": 1.2 }]
                })
                .to_string(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("x").await.expect("lookup");
    assert_eq!(record.status, "ok");
    assert_eq!(record.id.as_deref(), Some("x-id"));
    assert_eq!(record.score_value, Some(json!(3347.7417)));
}

#[tokio::test]
async fn lookup_falls_back_to_search_when_truncated_suggest_only_has_placeholder() {
    let mut accounts: Vec<serde_json::Value> = vec![json!({
        "id": "ph-id",
        "screen_name": "alice",
        "twitter_account": true
    })];
    for i in 1..10 {
        accounts.push(json!({
            "id": format!("other{i}"),
            "screen_name": format!("alice_other_{i}"),
            "twitter_account": false
        }));
    }
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({ "accounts": accounts }).to_string(),
            }],
        ),
        (
            "/search".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "id": "real-alice",
                    "screen_name": "alice",
                    "name": "Alice",
                    "score_value": 712.5,
                    "score_delta": 0.5,
                    "tags": ["Influencer"]
                })
                .to_string(),
            }],
        ),
        (
            "/real-alice/histories".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "histories": [{ "date": "2027-01-01T00:00:00Z", "score_delta": 0.5 }]
                })
                .to_string(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("alice").await.expect("lookup");
    assert_eq!(record.status, "ok");
    assert_eq!(record.id.as_deref(), Some("real-alice"));
    assert_eq!(record.score_value, Some(json!(712.5)));
}

#[tokio::test]
async fn lookup_skips_search_for_non_truncated_placeholder() {
    let routes = Arc::new(Mutex::new(HashMap::from([
        (
            "/suggest".into(),
            vec![MockResponse {
                status: 200,
                headers: vec![],
                body: json!({
                    "accounts": [
                        { "id": "00000000-0000-0000-0000-000000000000", "screen_name": "budi_999", "name": "Budi", "twitter_account": true }
                    ]
                })
                .to_string(),
            }],
        ),
        (
            "/search".into(),
            vec![MockResponse {
                status: 500,
                headers: vec![],
                body: "should not be called for non-truncated placeholder".into(),
            }],
        ),
    ])));
    let base = spawn_mock(routes);
    let client = ApiClient::with_base(&base, 1, 0).unwrap();
    let record = client.lookup("budi_999").await.expect("lookup");
    assert_eq!(record.status, "no_profile");
    assert_eq!(record.name.as_deref(), Some("Budi"));
}

fn ok_record(handle: &str, score: f64) -> LookupRecord {
    let mut record = LookupRecord::empty(handle, "ok");
    record.screen_name = Some(handle.to_string());
    record.score_value = Some(json!(score));
    record.data_date = Some(format!("{}T00:00:00Z", Utc::now().date_naive()));
    record
}

fn push_lookup(
    routes: &mut HashMap<String, Vec<MockResponse>>,
    handle: &str,
    id: &str,
    score: f64,
) {
    routes
        .entry("/suggest".into())
        .or_default()
        .push(MockResponse {
            status: 200,
            headers: vec![],
            body: json!({
                "accounts": [{
                    "id": id,
                    "screen_name": handle,
                    "twitter_account": false
                }]
            })
            .to_string(),
        });
    routes.insert(
        format!("/{id}"),
        vec![MockResponse {
            status: 200,
            headers: vec![],
            body: json!({
                "id": id,
                "screen_name": handle,
                "score_value": score,
                "tags": []
            })
            .to_string(),
        }],
    );
    routes.insert(
        format!("/{id}/histories"),
        vec![MockResponse {
            status: 200,
            headers: vec![],
            body: json!({ "histories": [{ "date": "2026-12-31T00:00:00Z" }] }).to_string(),
        }],
    );
}

#[test]
fn batch_resume_retries_errors_and_drops_removed_handles() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    let progress = dir.path().join("handles.progress.jsonl");
    std::fs::write(&input, "alice\nbob\n").unwrap();
    let stale = [
        ok_record("alice", 11.0),
        LookupRecord::empty("bob", "error"),
        ok_record("carol", 99.0),
    ];
    let mut body = String::new();
    for record in stale {
        body.push_str(&serde_json::to_string(&record).unwrap());
        body.push('\n');
    }
    std::fs::write(&progress, body).unwrap();

    let mut routes = HashMap::new();
    push_lookup(&mut routes, "bob", "bob-id", 22.0);
    let base = spawn_mock(Arc::new(Mutex::new(routes)));

    let cache = dir.path().join("ids.json");
    let output = bin()
        .env("SORSA_API_BASE", &base)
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
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records: Vec<LookupRecord> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        records
            .iter()
            .map(|r| r.handle.as_str())
            .collect::<Vec<_>>(),
        vec!["alice", "bob"]
    );
    assert_eq!(records[0].score_value, Some(json!(11.0)));
    assert_eq!(records[1].status, "ok");
    assert_eq!(records[1].score_value, Some(json!(22.0)));
    assert!(!progress.exists());
}

#[test]
fn batch_no_resume_replaces_old_progress() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("handles.txt");
    let progress = dir.path().join("handles.progress.jsonl");
    std::fs::write(&input, "alice\n").unwrap();
    std::fs::write(
        &progress,
        format!(
            "{}\n",
            serde_json::to_string(&ok_record("alice", 1.0)).unwrap()
        ),
    )
    .unwrap();

    let mut routes = HashMap::new();
    push_lookup(&mut routes, "alice", "alice-id", 33.0);
    let base = spawn_mock(Arc::new(Mutex::new(routes)));

    let cache = dir.path().join("ids.json");
    let output = bin()
        .env("SORSA_API_BASE", &base)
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
            "--no-resume",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records: Vec<LookupRecord> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].score_value, Some(json!(33.0)));
    assert!(!progress.exists());
}
