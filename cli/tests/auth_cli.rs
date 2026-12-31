use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use tempfile::tempdir;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sorsa-lens"))
}

fn spawn_me(accept: &'static str) -> (String, Arc<AtomicU64>) {
    let hits = Arc::new(AtomicU64::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread_hits = hits.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            thread_hits.fetch_add(1, Ordering::SeqCst);
            let ok = request.lines().any(|line| {
                line.to_ascii_lowercase().starts_with("cookie:") && line.contains(accept)
            });
            let (status, body) = if ok {
                ("200 OK", "{\"ok\":true}")
            } else {
                ("401 Unauthorized", "{\"error\":\"Cookie is missing\"}")
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://{addr}"), hits)
}

#[test]
fn auth_set_status_and_clear_never_print_the_cookie() {
    let dir = tempdir().unwrap();
    let token = dir.path().join("token");
    let secret = "session=super-secret-cookie";
    let (base, hits) = spawn_me("super-secret-cookie");

    let mut set = bin()
        .current_dir(dir.path())
        .env("SORSA_TOKEN_FILE", &token)
        .env_remove("SORSA_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["auth", "set"])
        .spawn()
        .unwrap();
    set.stdin
        .as_mut()
        .unwrap()
        .write_all(format!("{secret}\n").as_bytes())
        .unwrap();
    let set_out = set.wait_with_output().unwrap();
    assert!(
        set_out.status.success(),
        "{}",
        String::from_utf8_lossy(&set_out.stderr)
    );
    let set_text = format!(
        "{}{}",
        String::from_utf8_lossy(&set_out.stdout),
        String::from_utf8_lossy(&set_out.stderr)
    );
    assert!(!set_text.contains(secret), "{set_text}");
    assert!(token.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&token).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let status = bin()
        .current_dir(dir.path())
        .env("SORSA_TOKEN_FILE", &token)
        .env("SORSA_API_BASE", &base)
        .env_remove("SORSA_TOKEN")
        .args(["auth", "status"])
        .output()
        .unwrap();
    assert!(status.status.success());
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("token: set"), "{stdout}");
    assert!(stdout.contains("source: token file"), "{stdout}");
    assert!(stdout.contains("********"), "{stdout}");
    assert!(stdout.contains("users/me: accepted"), "{stdout}");
    assert!(!stdout.contains(secret), "{stdout}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let clear = bin()
        .current_dir(dir.path())
        .env("SORSA_TOKEN_FILE", &token)
        .env_remove("SORSA_TOKEN")
        .args(["auth", "clear"])
        .output()
        .unwrap();
    assert!(clear.status.success());
    assert!(!token.exists());
    let clear_text = String::from_utf8_lossy(&clear.stdout);
    assert!(!clear_text.contains(secret), "{clear_text}");
}

#[test]
fn auth_status_rejects_a_bad_cookie_with_one_request() {
    let dir = tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "session=wrong\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let (base, hits) = spawn_me("super-secret-cookie");
    let status = bin()
        .current_dir(dir.path())
        .env("SORSA_TOKEN_FILE", &token)
        .env("SORSA_API_BASE", &base)
        .env_remove("SORSA_TOKEN")
        .args(["auth", "status"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("users/me: rejected"), "{stdout}");
    assert!(!stdout.contains("session=wrong"), "{stdout}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn dotenv_loads_only_when_the_real_env_is_unset() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "SORSA_TOKEN=session=from-dotenv\n").unwrap();
    let (base, _) = spawn_me("from-dotenv");

    let from_file = bin()
        .current_dir(dir.path())
        .env("SORSA_API_BASE", &base)
        .env("SORSA_TOKEN_FILE", dir.path().join("missing-token"))
        .env_remove("SORSA_TOKEN")
        .args(["auth", "status"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&from_file.stdout);
    assert!(stdout.contains("source: SORSA_TOKEN"), "{stdout}");
    assert!(stdout.contains("users/me: accepted"), "{stdout}");
    assert!(!stdout.contains("from-dotenv"), "{stdout}");

    let overridden = bin()
        .current_dir(dir.path())
        .env("SORSA_API_BASE", &base)
        .env("SORSA_TOKEN", "session=from-env")
        .env("SORSA_TOKEN_FILE", dir.path().join("missing-token"))
        .args(["auth", "status"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&overridden.stdout);
    assert!(stdout.contains("users/me: rejected"), "{stdout}");
    assert!(!stdout.contains("from-env"), "{stdout}");
    assert!(!stdout.contains("from-dotenv"), "{stdout}");
}

#[test]
fn auth_set_rejects_a_value_that_is_not_a_cookie() {
    let dir = tempdir().unwrap();
    let token = dir.path().join("token");
    let mut set = bin()
        .current_dir(dir.path())
        .env("SORSA_TOKEN_FILE", &token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["auth", "set"])
        .spawn()
        .unwrap();
    set.stdin
        .as_mut()
        .unwrap()
        .write_all(b"Bearer not-a-cookie\n")
        .unwrap();
    let output = set.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(!token.exists());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!text.contains("Bearer not-a-cookie"), "{text}");
}
