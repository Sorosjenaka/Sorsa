use crate::fsutil::atomic_write;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const CACHE_VERSION: u32 = 1;
pub const LEGACY_CACHE_PATH: &str = ".sorsa-lens-cache/handle-ids.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheEntry {
    Profile { id: String, screen_name: String },
    NoProfile { checked_on: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    updated_at: String,
    entries: HashMap<String, CacheEntry>,
}

#[derive(Debug)]
pub struct IdCache {
    path: PathBuf,
    inner: Mutex<CacheState>,
}

#[derive(Debug)]
struct CacheState {
    entries: HashMap<String, CacheEntry>,
    dirty: u32,
}

impl IdCache {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let entries = load_entries(&path)?;
        Ok(Self {
            path,
            inner: Mutex::new(CacheState { entries, dirty: 0 }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get_profile_id(&self, handle_key: &str) -> Option<(String, String)> {
        let state = self.inner.lock().expect("cache lock");
        match state.entries.get(handle_key) {
            Some(CacheEntry::Profile { id, screen_name }) => {
                Some((id.clone(), screen_name.clone()))
            }
            _ => None,
        }
    }

    pub fn is_negative_today(&self, handle_key: &str, today: &str) -> bool {
        let state = self.inner.lock().expect("cache lock");
        matches!(
            state.entries.get(handle_key),
            Some(CacheEntry::NoProfile { checked_on }) if checked_on == today
        )
    }

    pub fn remember_profile(&self, handle_key: &str, id: &str, screen_name: &str) {
        let mut state = self.inner.lock().expect("cache lock");
        state.entries.insert(
            handle_key.to_string(),
            CacheEntry::Profile {
                id: id.to_string(),
                screen_name: screen_name.to_string(),
            },
        );
        state.dirty = state.dirty.saturating_add(1);
        if state.dirty >= 25 {
            let _ = persist(&self.path, &state.entries);
            state.dirty = 0;
        }
    }

    pub fn remember_no_profile(&self, handle_key: &str, today: &str) {
        let mut state = self.inner.lock().expect("cache lock");
        state.entries.insert(
            handle_key.to_string(),
            CacheEntry::NoProfile {
                checked_on: today.to_string(),
            },
        );
        state.dirty = state.dirty.saturating_add(1);
        if state.dirty >= 25 {
            let _ = persist(&self.path, &state.entries);
            state.dirty = 0;
        }
    }

    pub fn forget(&self, handle_key: &str) {
        let mut state = self.inner.lock().expect("cache lock");
        if state.entries.remove(handle_key).is_some() {
            state.dirty = state.dirty.saturating_add(1);
        }
    }

    pub fn flush(&self) -> Result<()> {
        let mut state = self.inner.lock().expect("cache lock");
        persist(&self.path, &state.entries)?;
        state.dirty = 0;
        Ok(())
    }
}

impl Drop for IdCache {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

pub fn default_cache_path() -> PathBuf {
    if let Ok(path) = std::env::var("SORSA_CACHE_PATH") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    let legacy = PathBuf::from(LEGACY_CACHE_PATH);
    if legacy.exists() {
        return legacy;
    }
    user_cache_path().unwrap_or(legacy)
}

pub fn user_cache_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")?;
        return Some(
            PathBuf::from(base)
                .join("sorsa-lens")
                .join("handle-ids.json"),
        );
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("sorsa-lens")
                .join("handle-ids.json"),
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return Some(
                    PathBuf::from(xdg)
                        .join("sorsa-lens")
                        .join("handle-ids.json"),
                );
            }
        }
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("sorsa-lens")
                .join("handle-ids.json"),
        )
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

pub fn utc_today(now: DateTime<Utc>) -> String {
    now.date_naive().to_string()
}

fn load_entries(path: &Path) -> Result<HashMap<String, CacheEntry>> {
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!(
                "warning: cache {} could not be read ({err}); rebuilding",
                path.display()
            );
            return Ok(HashMap::new());
        }
    };
    match serde_json::from_str::<CacheFile>(&text) {
        Ok(file) if file.version == CACHE_VERSION => Ok(file.entries),
        Ok(_) | Err(_) => {
            eprintln!(
                "warning: cache {} is corrupted or unsupported; rebuilding",
                path.display()
            );
            Ok(HashMap::new())
        }
    }
}

fn persist(path: &Path, entries: &HashMap<String, CacheEntry>) -> Result<()> {
    let file = CacheFile {
        version: CACHE_VERSION,
        updated_at: Utc::now().to_rfc3339(),
        entries: entries.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&file).context("serialize cache")?;
    atomic_write(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn corrupted_cache_rebuilds_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("ids.json");
        fs::write(&path, "{not json").unwrap();
        let cache = IdCache::open(&path).unwrap();
        assert!(cache.get_profile_id("alice").is_none());
        cache.remember_profile("alice", "id-1", "alice");
        cache.flush().unwrap();
        let reloaded = IdCache::open(&path).unwrap();
        assert_eq!(
            reloaded.get_profile_id("alice"),
            Some(("id-1".into(), "alice".into()))
        );
    }

    #[test]
    fn negative_cache_is_day_scoped() {
        let dir = tempdir().unwrap();
        let cache = IdCache::open(dir.path().join("ids.json")).unwrap();
        cache.remember_no_profile("ghost", "2026-12-31");
        assert!(cache.is_negative_today("ghost", "2026-12-31"));
        assert!(!cache.is_negative_today("ghost", "2027-01-01"));
    }

    #[test]
    fn user_cache_path_is_absolute_when_home_is_set() {
        if let Some(path) = user_cache_path() {
            assert!(path.is_absolute(), "{}", path.display());
            assert!(path.ends_with("handle-ids.json"));
        }
    }
}
