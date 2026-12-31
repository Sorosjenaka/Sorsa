use crate::fsutil::{append_synced, atomic_write_with};
use crate::models::LookupRecord;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn default_progress_path(input: &Path, out: Option<&Path>) -> PathBuf {
    crate::fsutil::with_suffix(out.unwrap_or(input), ".progress.jsonl")
}

/// Load progress records. Truncated last lines and unreadable rows are skipped.
/// A fully corrupted file is treated as empty so the run can rebuild it.
pub fn load_progress(path: &Path) -> Result<Vec<LookupRecord>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!(
                "warning: progress {} could not be read ({err}); rebuilding",
                path.display()
            );
            return Ok(Vec::new());
        }
    };
    let mut records = Vec::new();
    let mut skipped = 0usize;
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<LookupRecord>(line) {
            Ok(record) => records.push(record),
            Err(_) => {
                skipped += 1;
                let last = index + 1 == lines.len();
                if last {
                    eprintln!(
                        "warning: dropping truncated progress line in {}",
                        path.display()
                    );
                }
            }
        }
    }
    if skipped > 0 && records.is_empty() {
        eprintln!(
            "warning: progress {} is corrupted; rebuilding",
            path.display()
        );
    } else if skipped > 0 {
        eprintln!(
            "warning: skipped {skipped} corrupted progress line(s) in {}",
            path.display()
        );
    }
    Ok(records)
}

pub fn append_progress(path: &Path, record: &LookupRecord) -> Result<()> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    append_synced(path, &line)
}

pub fn rewrite_progress(path: &Path, records: &[LookupRecord]) -> Result<()> {
    if records.is_empty() {
        if path.exists() {
            fs::remove_file(path).with_context(|| format!("remove {}", path.display()))?;
        }
        return Ok(());
    }
    atomic_write_with(path, |file| {
        for record in records {
            serde_json::to_writer(&mut *file, record)?;
            file.write_all(b"\n")?;
        }
        Ok(())
    })
}

pub fn clear_progress(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("remove {}", path.display()))?;
    }
    Ok(())
}

fn progress_from_previous_utc_day(path: &Path, now: DateTime<Utc>) -> Result<bool> {
    let modified = fs::metadata(path)
        .with_context(|| format!("stat {}", path.display()))?
        .modified()
        .with_context(|| format!("mtime {}", path.display()))?;
    let modified: DateTime<Utc> = modified.into();
    Ok(modified.date_naive() < now.date_naive())
}

/// Keep same-day successful records for handles still in the input.
/// Error rows are dropped so they can be retried. `--no-resume` starts empty.
pub fn prepare_resume(
    progress_path: &Path,
    handles: &[String],
    no_resume: bool,
    now: DateTime<Utc>,
) -> Result<Vec<LookupRecord>> {
    if no_resume || !progress_path.exists() {
        clear_progress(progress_path)?;
        return Ok(Vec::new());
    }
    if progress_from_previous_utc_day(progress_path, now)? {
        clear_progress(progress_path)?;
        return Ok(Vec::new());
    }

    let wanted: HashSet<String> = handles
        .iter()
        .map(|handle| handle.to_ascii_lowercase())
        .collect();
    let mut latest: HashMap<String, LookupRecord> = HashMap::new();
    for record in load_progress(progress_path)? {
        let key = record.handle.to_ascii_lowercase();
        if !wanted.contains(&key) || record.status == "error" {
            continue;
        }
        latest.insert(key, record);
    }

    let kept: Vec<LookupRecord> = handles
        .iter()
        .filter_map(|handle| latest.remove(&handle.to_ascii_lowercase()))
        .collect();
    rewrite_progress(progress_path, &kept)?;
    Ok(kept)
}

pub fn pending_handles(handles: &[String], done: &[LookupRecord]) -> Vec<String> {
    let done_keys: HashSet<String> = done
        .iter()
        .map(|record| record.handle.to_ascii_lowercase())
        .collect();
    handles
        .iter()
        .filter(|handle| !done_keys.contains(&handle.to_ascii_lowercase()))
        .cloned()
        .collect()
}

pub fn records_in_input_order(handles: &[String], records: Vec<LookupRecord>) -> Vec<LookupRecord> {
    let mut latest: HashMap<String, LookupRecord> = HashMap::new();
    for record in records {
        latest.insert(record.handle.to_ascii_lowercase(), record);
    }
    handles
        .iter()
        .filter_map(|handle| latest.remove(&handle.to_ascii_lowercase()))
        .collect()
}

pub fn finish_progress(path: &Path, records: &[LookupRecord]) -> Result<()> {
    if records.iter().any(|record| record.status == "error") {
        let kept: Vec<LookupRecord> = records
            .iter()
            .filter(|record| record.status != "error")
            .cloned()
            .collect();
        rewrite_progress(path, &kept)?;
    } else {
        clear_progress(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LookupRecord;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    fn rec(handle: &str, status: &str) -> LookupRecord {
        LookupRecord::empty(handle, status)
    }

    fn write_lines(path: &Path, records: &[LookupRecord]) {
        let mut file = File::create(path).unwrap();
        for record in records {
            serde_json::to_writer(&mut file, record).unwrap();
            file.write_all(b"\n").unwrap();
        }
    }

    #[test]
    fn resume_retries_errors_and_drops_removed_handles() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(
            &path,
            &[
                rec("alice", "ok"),
                rec("bob", "error"),
                rec("carol", "ok"),
                rec("alice", "ok"),
            ],
        );
        let now = Utc::now();
        let kept = prepare_resume(&path, &["alice".into(), "bob".into()], false, now).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].handle, "alice");
        let pending = pending_handles(&["alice".into(), "bob".into()], &kept);
        assert_eq!(pending, vec!["bob".to_string()]);
        let rewritten = load_progress(&path).unwrap();
        assert_eq!(rewritten.len(), 1);
        assert_eq!(rewritten[0].handle, "alice");
    }

    #[test]
    fn no_resume_replaces_progress_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(&path, &[rec("alice", "ok"), rec("bob", "ok")]);
        let kept = prepare_resume(&path, &["alice".into()], true, Utc::now()).unwrap();
        assert!(kept.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn previous_utc_day_progress_is_discarded() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(&path, &[rec("alice", "ok")]);
        let tomorrow = Utc::now() + chrono::Duration::days(1);
        let kept = prepare_resume(&path, &["alice".into()], false, tomorrow).unwrap();
        assert!(kept.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn complete_success_clears_progress() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(&path, &[rec("alice", "ok")]);
        finish_progress(&path, &[rec("alice", "ok")]).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn output_follows_current_input_order() {
        let ordered = records_in_input_order(
            &["bob".into(), "alice".into()],
            vec![rec("alice", "ok"), rec("carol", "ok"), rec("bob", "ok")],
        );
        assert_eq!(
            ordered
                .iter()
                .map(|r| r.handle.as_str())
                .collect::<Vec<_>>(),
            vec!["bob", "alice"]
        );
    }

    #[test]
    fn progress_path_keeps_original_filename() {
        let path = default_progress_path(Path::new("handles.txt"), Some(Path::new("out.csv")));
        assert_eq!(path, PathBuf::from("out.csv.progress.jsonl"));
    }

    #[test]
    fn same_utc_day_keeps_progress() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(&path, &[rec("alice", "ok")]);
        let kept = prepare_resume(&path, &["alice".into()], false, Utc::now()).unwrap();
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn truncated_progress_keeps_complete_rows() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        write_lines(&path, &[rec("alice", "ok")]);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(br#"{"handle":"bob","status":"ok""#).unwrap();
        let loaded = load_progress(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].handle, "alice");
    }

    #[test]
    fn fully_corrupted_progress_rebuilds_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("batch.progress.jsonl");
        fs::write(&path, "not-json\nstill-not-json\n").unwrap();
        let loaded = load_progress(&path).unwrap();
        assert!(loaded.is_empty());
        let kept = prepare_resume(&path, &["alice".into()], false, Utc::now()).unwrap();
        assert!(kept.is_empty());
    }
}
