use crate::freshness::normalize_date_str;
use crate::fsutil::atomic_write;
use crate::models::LookupRecord;
use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ScoreFile {
    version: u32,
    latest_data_date: Option<String>,
    scores: HashMap<String, LookupRecord>,
}

#[derive(Debug)]
pub struct ScoreStore {
    path: PathBuf,
    inner: Mutex<ScoreFile>,
}

impl ScoreStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let file = load(&path);
        Ok(Self {
            path,
            inner: Mutex::new(file),
        })
    }

    pub fn sibling_of(cache_path: &Path) -> PathBuf {
        cache_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("scores.json")
    }

    /// Reuse a stored score only when its date is today's UTC daily update.
    pub fn fresh_today(&self, handle_key: &str) -> Option<LookupRecord> {
        let today = Utc::now().date_naive().to_string();
        let state = self.inner.lock().expect("score lock");
        let record = state.scores.get(handle_key)?;
        let date = record
            .score_date
            .as_deref()
            .or(record.data_date.as_deref())
            .and_then(normalize_date_str)?;
        if date == today && matches!(record.status.as_str(), "ok" | "no_score") {
            Some(record.clone())
        } else {
            None
        }
    }

    pub fn remember(&self, record: &LookupRecord) {
        if !matches!(record.status.as_str(), "ok" | "no_score") {
            return;
        }
        let Some(date) = record
            .score_date
            .as_deref()
            .or(record.data_date.as_deref())
            .and_then(normalize_date_str)
        else {
            return;
        };
        let mut state = self.inner.lock().expect("score lock");
        state.latest_data_date = Some(date);
        state
            .scores
            .insert(record.handle.to_ascii_lowercase(), record.clone());
        state.version = 1;
    }

    pub fn flush(&self) -> Result<()> {
        let state = self.inner.lock().expect("score lock");
        let bytes = serde_json::to_vec_pretty(&*state).context("serialize scores")?;
        atomic_write(&self.path, &bytes)
    }
}

impl Drop for ScoreStore {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

fn load(path: &Path) -> ScoreFile {
    let Ok(text) = fs::read_to_string(path) else {
        return ScoreFile {
            version: 1,
            ..ScoreFile::default()
        };
    };
    serde_json::from_str(&text).unwrap_or(ScoreFile {
        version: 1,
        ..ScoreFile::default()
    })
}
