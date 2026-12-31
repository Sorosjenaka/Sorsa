use chrono::Utc;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use tempfile::tempdir;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sorsa-lens"))
}

fn today() -> String {
    format!("{}T00:00:00Z", Utc::now().date_naive())
}

fn spawn_mock() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = catalog(path);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://{addr}")
}

fn catalog(path: &str) -> String {
    let accounts = HashMap::from([
        (
            "seedone",
            ("id-seed", "Seed One", 900.0, "Seed One", vec!["Influencer"]),
        ),
        (
            "alice",
            (
                "id-alice",
                "Alice Nguyen",
                800.0,
                "Alice Nguyen",
                vec!["Influencer"],
            ),
        ),
        (
            "bob",
            ("id-bob", "Bob Tran", 700.0, "Bob Tran", vec!["Influencer"]),
        ),
        (
            "carol",
            (
                "id-carol",
                "Carol Pham",
                600.0,
                "Carol Pham",
                vec!["Influencer"],
            ),
        ),
        (
            "coinlabs",
            ("id-labs", "Coin Labs", 950.0, "Coin Labs", vec!["Project"]),
        ),
        (
            "crypto_bitlord7",
            (
                "id-bitlord",
                "Crypto Bitlord",
                800.0,
                "Crypto Bitlord",
                vec!["Influencer"],
            ),
        ),
    ]);
    let path_only = path.split('?').next().unwrap_or(path);
    if path_only.ends_with("/suggest") {
        let query = path
            .split("query=")
            .nth(1)
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(account) = accounts.get(query.as_str()) {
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
        let followers = if id == "id-seed" {
            vec![
                person("alice", "Alice Nguyen", 800.0, &["Influencer"]),
                person("bob", "Bob Tran", 700.0, &["Influencer"]),
                person("coinlabs", "Coin Labs", 950.0, &["Project"]),
            ]
        } else if id == "id-alice" {
            vec![person("carol", "Carol Pham", 600.0, &["Influencer"])]
        } else {
            vec![]
        };
        return json!({
            "histories": [{ "date": today(), "score_delta": 1.0 }],
            "feeds": [],
            "followers": [{ "date": today(), "followers": followers }]
        })
        .to_string();
    }
    let id = path_only.trim_start_matches('/');
    if let Some(account) = accounts.values().find(|account| account.0 == id) {
        return json!({
            "id": account.0,
            "screen_name": accounts.iter().find(|(_, value)| value.0 == id).map(|(handle, _)| *handle).unwrap_or(""),
            "name": account.1,
            "score_value": account.2,
            "tags": account.4,
            "category": "influencer",
            "description": if id == "id-bitlord" {
                "24/7 crypto news feed"
            } else {
                ""
            }
        })
        .to_string();
    }
    json!({}).to_string()
}

fn person(handle: &str, name: &str, score: f64, tags: &[&str]) -> serde_json::Value {
    json!({
        "screen_name": handle,
        "name": name,
        "score_value": score,
        "followers_value": 10,
        "tags": tags
    })
}

#[test]
fn harvest_people_only_refills_to_target_and_honors_exclude() {
    let mock = spawn_mock();
    let dir = tempdir().unwrap();
    let exclude = dir.path().join("db.csv");
    std::fs::write(&exclude, "handle,score\nbob,1\n").unwrap();
    let out = dir.path().join("people.csv");
    let output = bin()
        .env("SORSA_API_BASE", &mock)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .args([
            "--spacing-ms",
            "0",
            "harvest",
            "seedone",
            "--people-only",
            "--min-score",
            "300",
            "--target",
            "2",
            "--exclude",
            exclude.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&out).unwrap();
    assert!(csv.contains("alice"), "{csv}");
    assert!(csv.contains("carol"), "{csv}");
    assert!(!csv.contains("bob"), "{csv}");
    assert!(!csv.contains("coinlabs"), "{csv}");
    let dropped = std::fs::read_to_string(dir.path().join("dropped_accounts.csv")).unwrap();
    assert!(dropped.contains("bob"), "{dropped}");
    assert!(dropped.contains("excluded"), "{dropped}");
    assert!(dropped.contains("coinlabs"), "{dropped}");
    assert!(!csv.contains("\"\"\""), "{csv}");
    assert!(csv.contains(&Utc::now().date_naive().to_string()), "{csv}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("shortfall").count(), 1, "{stderr}");
    assert!(stderr.contains("kept 2"), "{stderr}");
}

#[test]
fn harvest_target_reports_shortfall() {
    let mock = spawn_mock();
    let dir = tempdir().unwrap();
    let out = dir.path().join("people.csv");
    let output = bin()
        .env("SORSA_API_BASE", &mock)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .args([
            "--spacing-ms",
            "0",
            "harvest",
            "seedone",
            "--people-only",
            "--target",
            "9",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("shortfall"), "{stderr}");
    assert_eq!(stderr.matches("kept ").count(), 1, "{stderr}");
    let csv = std::fs::read_to_string(&out).unwrap();
    assert!(csv.contains("alice"), "{csv}");
}

#[test]
fn filter_people_writes_kept_and_dropped_rows() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("in.csv");
    let today = Utc::now().date_naive();
    std::fs::write(
        &input,
        format!(
            "handle,name,score,tags,score_date\nalice,Alice Nguyen,800,Influencer,{today}\ncoinlabs,Coin Labs,900,Project,{today}\n"
        ),
    )
    .unwrap();
    let out = dir.path().join("people.csv");
    let output = bin()
        .args([
            "filter-people",
            input.to_str().unwrap(),
            "--min-score",
            "300",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&out).unwrap();
    assert!(csv.contains("alice"), "{csv}");
    assert!(!csv.contains("coinlabs"), "{csv}");
    let dropped = std::fs::read_to_string(dir.path().join("dropped_accounts.csv")).unwrap();
    assert!(dropped.contains("coinlabs"), "{dropped}");

    let review_in = dir.path().join("review.csv");
    std::fs::write(
        &review_in,
        format!(
            "handle,name,score,tags,score_date\nHeinrichDefi,HEINRICH,800,Influencer,{today}\nMeebitsHQ,Meebits,900,Influencer,{today}\n"
        ),
    )
    .unwrap();
    let review_out = dir.path().join("review-people.csv");
    let output = bin()
        .args([
            "filter-people",
            review_in.to_str().unwrap(),
            "--out",
            review_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let kept = std::fs::read_to_string(&review_out).unwrap();
    assert!(!kept.contains("HeinrichDefi"), "{kept}");
    assert!(!kept.contains("MeebitsHQ"), "{kept}");
    let review = std::fs::read_to_string(dir.path().join("review_accounts.csv")).unwrap();
    assert!(review.contains("HeinrichDefi"), "{review}");

    let include_out = dir.path().join("include-review.csv");
    let output = bin()
        .args([
            "filter-people",
            review_in.to_str().unwrap(),
            "--include-review",
            "--out",
            include_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let included = std::fs::read_to_string(&include_out).unwrap();
    assert!(included.contains("HeinrichDefi"), "{included}");
    assert!(!included.contains("MeebitsHQ"), "{included}");
}

#[test]
fn filter_people_lookup_uses_bio() {
    let mock = spawn_mock();
    let dir = tempdir().unwrap();
    let input = dir.path().join("bio.csv");
    let today = Utc::now().date_naive();
    std::fs::write(
        &input,
        format!(
            "handle,name,score,tags,score_date\ncrypto_bitlord7,Crypto Bitlord,800,Influencer,{today}\n"
        ),
    )
    .unwrap();
    let out = dir.path().join("bio-people.csv");
    let output = bin()
        .env("SORSA_API_BASE", &mock)
        .env("SORSA_CACHE_PATH", dir.path().join("ids.json"))
        .env("SORSA_NO_BURST", "1")
        .args([
            "--spacing-ms",
            "0",
            "filter-people",
            input.to_str().unwrap(),
            "--people-lookup",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = std::fs::read_to_string(&out).unwrap();
    assert!(!csv.contains("crypto_bitlord7"), "{csv}");
    let dropped = std::fs::read_to_string(dir.path().join("dropped_accounts.csv")).unwrap();
    assert!(dropped.contains("crypto_bitlord7"), "{dropped}");
}
