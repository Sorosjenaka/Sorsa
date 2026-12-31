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
}
