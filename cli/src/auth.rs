use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Load the session credential. The value is never logged.
pub fn load_credential(flag: Option<&str>) -> Result<Option<String>> {
    if let Some(value) = flag.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(Some(value.to_string()));
    }
    if let Ok(value) = std::env::var("SORSA_TOKEN") {
        let value = value.trim();
        if !value.is_empty() {
            return Ok(Some(value.to_string()));
        }
    }
    let path = default_token_path();
    if path.exists() {
        return read_token_file(&path).map(Some);
    }
    Ok(None)
}

pub fn default_token_path() -> PathBuf {
    if let Ok(path) = std::env::var("SORSA_TOKEN_FILE") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    config_dir().join("token")
}

pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(base) = std::env::var_os("APPDATA") {
            return PathBuf::from(base).join("sorsa-lens");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("sorsa-lens");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("sorsa-lens");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("sorsa-lens");
        }
    }
    PathBuf::from(".sorsa-lens")
}

pub fn read_token_file(path: &Path) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .with_context(|| format!("read token file metadata {}", path.display()))?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            bail!(
                "token file {} must be mode 600; current mode is {:o}",
                path.display(),
                mode
            );
        }
    }
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let value = text.trim();
    if value.is_empty() {
        bail!("token file {} is empty", path.display());
    }
    Ok(value.to_string())
}

pub fn redact(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(secret) if !secret.is_empty() && text.contains(secret) => {
            text.replace(secret, "[redacted]")
        }
        _ => text.to_string(),
    }
}

pub fn cookie_header(credential: &str) -> String {
    let trimmed = credential.trim();
    if trimmed.to_ascii_lowercase().starts_with("cookie:") {
        trimmed[7..].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// A Cookie header is one or more `name=value` pairs. Cookie names are not assumed.
pub fn looks_like_cookie_header(value: &str) -> bool {
    let cookie = cookie_header(value);
    if cookie.is_empty() || cookie.contains(['\n', '\r']) {
        return false;
    }
    if cookie.to_ascii_lowercase().starts_with("bearer ") {
        return false;
    }
    let mut pairs = 0usize;
    for part in cookie.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((name, val)) = part.split_once('=') else {
            return false;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) || val.trim().is_empty() {
            return false;
        }
        pairs += 1;
    }
    pairs > 0
}

pub fn mask_token(value: &str) -> String {
    format!("******** ({} chars)", value.chars().count())
}

pub fn credential_source(flag: Option<&str>) -> &'static str {
    if flag.map(str::trim).is_some_and(|value| !value.is_empty()) {
        "--auth-token"
    } else if std::env::var("SORSA_TOKEN")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        "SORSA_TOKEN"
    } else if default_token_path().exists() {
        "token file"
    } else {
        "none"
    }
}

pub fn save_token(value: &str) -> Result<PathBuf> {
    let cookie = cookie_header(value);
    if !looks_like_cookie_header(&cookie) {
        bail!("that does not look like a Cookie header");
    }
    let path = default_token_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    write_secret_file(&path, cookie.as_bytes())?;
    restrict_token_file(&path)?;
    Ok(path)
}

pub fn clear_token() -> Result<bool> {
    let path = default_token_path();
    if path.exists() {
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Load `.env` from `path`. Existing environment variables are left unchanged.
pub fn load_dotenv(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        let mut value = value.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        std::env::set_var(key, value);
    }
    Ok(())
}

pub fn users_me_url(api_base: &str) -> String {
    let base = api_base.trim_end_matches('/');
    if let Some(prefix) = base.strip_suffix("/accounts") {
        format!("{prefix}/users/me")
    } else if base.ends_with("/v1") {
        format!("{base}/users/me")
    } else {
        format!("{base}/v1/users/me")
    }
}

fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("write {}", path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("write {}", path.display()))?;
        file.write_all(b"\n")?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }
}

fn restrict_token_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 600 {}", path.display()))?;
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_default();
        if user.is_empty() {
            bail!("USERNAME is not set; cannot restrict the token file");
        }
        let status = std::process::Command::new("icacls")
            .arg(path)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:(R,W)")])
            .status()
            .context("run icacls")?;
        if !status.success() {
            bail!("icacls failed to restrict {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn redacts_secret_and_reads_mode_600() {
        assert_eq!(redact("Cookie abc", Some("abc")), "Cookie [redacted]");
        let dir = tempdir().unwrap();
        let path = dir.path().join("token");
        fs::write(&path, "sid=secret\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read_token_file(&path).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(read_token_file(&path).unwrap(), "sid=secret");
    }

    #[test]
    fn cookie_header_shape_and_mask() {
        assert!(looks_like_cookie_header("sid=abc; other=def"));
        assert!(looks_like_cookie_header("Cookie: sid=abc"));
        assert!(!looks_like_cookie_header("not-a-cookie"));
        assert!(!looks_like_cookie_header("Bearer abc"));
        assert_eq!(mask_token("sid=secret"), "******** (10 chars)");
        assert!(!mask_token("sid=secret").contains("secret"));
    }

    #[test]
    fn dotenv_does_not_override_existing_vars() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        fs::write(&path, "SORSA_DOTENV_TEST=from-file\n").unwrap();
        std::env::set_var("SORSA_DOTENV_TEST", "from-env");
        load_dotenv(&path).unwrap();
        assert_eq!(std::env::var("SORSA_DOTENV_TEST").unwrap(), "from-env");
        std::env::remove_var("SORSA_DOTENV_TEST");
        load_dotenv(&path).unwrap();
        assert_eq!(std::env::var("SORSA_DOTENV_TEST").unwrap(), "from-file");
        std::env::remove_var("SORSA_DOTENV_TEST");
    }

    #[test]
    fn users_me_url_follows_the_api_base() {
        assert_eq!(
            users_me_url("https://api.sorsa.io/v1/accounts"),
            "https://api.sorsa.io/v1/users/me"
        );
        assert_eq!(
            users_me_url("http://127.0.0.1:9"),
            "http://127.0.0.1:9/v1/users/me"
        );
    }
}
