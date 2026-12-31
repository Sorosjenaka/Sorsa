use crate::models::{DiffReport, LookupRecord, Snapshot, SnapshotStatus, TierChange};
use crate::tier::tier_for_score;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub fn load_snapshot(path: &Path) -> Result<Snapshot> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    if let Ok(snapshot) = serde_json::from_str::<Snapshot>(&text) {
        return Ok(snapshot);
    }
    let accounts: Vec<LookupRecord> = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a snapshot or lookup array", path.display()))?;
    Ok(Snapshot {
        fetched_at: String::new(),
        data_date: None,
        status: None,
        note: None,
        accounts,
    })
}

pub fn snapshot_status_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.status.json", path.display()))
}

pub fn snapshot_incomplete_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.incomplete.json", path.display()))
}

pub fn write_snapshot_status(path: &Path, status: &SnapshotStatus) -> Result<()> {
    crate::output::write_snapshot_status(path, status)
}

/// A snapshot may replace `--out` only when every handle finished without
/// `error` and `data_date` is today's UTC date. Otherwise the last good file stays.
pub fn snapshot_ready_to_publish(
    records: &[LookupRecord],
    data_date: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> std::result::Result<(), String> {
    if records.iter().any(|record| record.status == "error") {
        return Err("one or more handles ended with status error".into());
    }
    let needs_date = records
        .iter()
        .any(|record| record.status == "ok" || record.status == "no_score");
    if needs_date && !crate::api::data_date_is_today(data_date, now) {
        return Err(format!(
            "today's Sorsa data is unavailable (data_date={})",
            data_date.unwrap_or("missing")
        ));
    }
    Ok(())
}

fn key(record: &LookupRecord) -> String {
    record
        .screen_name
        .as_deref()
        .unwrap_or(&record.handle)
        .to_ascii_lowercase()
}

fn scored(record: &LookupRecord) -> bool {
    record.status == "ok" && record.score_value.is_some()
}

fn comparable(record: &LookupRecord) -> bool {
    record.status != "error"
}

pub fn diff_snapshots(old: &Snapshot, new: &Snapshot) -> DiffReport {
    let mut old_map = BTreeMap::new();
    for record in &old.accounts {
        old_map.insert(key(record), record);
    }
    let mut new_map = BTreeMap::new();
    for record in &new.accounts {
        new_map.insert(key(record), record);
    }

    let mut report = DiffReport::default();
    for (handle, old_record) in &old_map {
        match new_map.get(handle) {
            None => report.disappeared.push(handle.clone()),
            Some(new_record) => {
                if !comparable(old_record) || !comparable(new_record) {
                    continue;
                }
                let old_present =
                    old_record.status != "no_profile" && old_record.status != "invalid_handle";
                let new_missing = new_record.status == "no_profile";
                if old_present && new_missing {
                    report.disappeared.push(handle.clone());
                    continue;
                }
                if !old_record.has_influencer_tag() && new_record.has_influencer_tag() {
                    report.gained_influencer.push(handle.clone());
                }
                if old_record.has_influencer_tag() && !new_record.has_influencer_tag() {
                    report.lost_influencer.push(handle.clone());
                }
                if !scored(old_record) && scored(new_record) {
                    report.newly_scored.push(handle.clone());
                }
                if let (Some(old_score), Some(new_score)) =
                    (old_record.score_f64(), new_record.score_f64())
                {
                    let old_tier = tier_for_score(old_score);
                    let new_tier = tier_for_score(new_score);
                    if let (Some(from), Some(to)) = (old_tier, new_tier) {
                        if to.rank() > from.rank() {
                            report.rose_tier.push(TierChange {
                                handle: handle.clone(),
                                from: Some(from.as_str().to_string()),
                                to: Some(to.as_str().to_string()),
                                old_score: old_record.score_value.clone(),
                                new_score: new_record.score_value.clone(),
                            });
                        } else if to.rank() < from.rank() {
                            report.fell_tier.push(TierChange {
                                handle: handle.clone(),
                                from: Some(from.as_str().to_string()),
                                to: Some(to.as_str().to_string()),
                                old_score: old_record.score_value.clone(),
                                new_score: new_record.score_value.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    for (handle, new_record) in &new_map {
        if !comparable(new_record) {
            continue;
        }
        if !old_map.contains_key(handle) && scored(new_record) {
            report.newly_scored.push(handle.clone());
        }
        if !old_map.contains_key(handle) && new_record.has_influencer_tag() {
            report.gained_influencer.push(handle.clone());
        }
    }
    report.newly_scored.sort();
    report.newly_scored.dedup();
    report.gained_influencer.sort();
    report.gained_influencer.dedup();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LookupRecord;
    use serde_json::json;

    fn rec(handle: &str, status: &str, score: Option<f64>, tags: &[&str]) -> LookupRecord {
        let mut record = LookupRecord::empty(handle, status);
        record.screen_name = Some(handle.to_string());
        record.tags = tags.iter().map(|t| t.to_string()).collect();
        record.score_value = score.map(|v| json!(v));
        record
    }

    #[test]
    fn diff_detects_tag_tier_and_missing() {
        let old = Snapshot {
            fetched_at: "a".into(),
            data_date: None,
            status: None,
            note: None,
            accounts: vec![
                rec("alice", "ok", Some(90.0), &[]),
                rec("bob", "ok", Some(1500.0), &["Influencer"]),
                rec("carol", "no_profile", None, &[]),
                rec("dave", "ok", Some(600.0), &["Influencer"]),
            ],
        };
        let new = Snapshot {
            fetched_at: "b".into(),
            data_date: None,
            status: None,
            note: None,
            accounts: vec![
                rec("alice", "ok", Some(120.0), &["Influencer"]),
                rec("bob", "ok", Some(900.0), &[]),
                rec("carol", "ok", Some(50.0), &[]),
                rec("erin", "ok", Some(10.0), &[]),
            ],
        };
        let diff = diff_snapshots(&old, &new);
        assert!(diff.gained_influencer.contains(&"alice".into()));
        assert!(diff.lost_influencer.contains(&"bob".into()));
        assert!(diff.newly_scored.contains(&"carol".into()));
        assert!(diff.newly_scored.contains(&"erin".into()));
        assert!(diff.rose_tier.iter().any(|c| c.handle == "alice"));
        assert!(diff.fell_tier.iter().any(|c| c.handle == "bob"));
        assert!(diff.disappeared.contains(&"dave".into()));
    }

    #[test]
    fn diff_ignores_error_status() {
        let old = Snapshot {
            fetched_at: "a".into(),
            data_date: None,
            status: None,
            note: None,
            accounts: vec![
                rec("alice", "ok", Some(1500.0), &["Influencer"]),
                rec("bob", "error", None, &[]),
            ],
        };
        let new = Snapshot {
            fetched_at: "b".into(),
            data_date: None,
            status: None,
            note: None,
            accounts: vec![
                rec("alice", "error", None, &[]),
                rec("bob", "ok", Some(200.0), &["Influencer"]),
            ],
        };
        let diff = diff_snapshots(&old, &new);
        assert!(diff.lost_influencer.is_empty());
        assert!(diff.gained_influencer.is_empty());
        assert!(diff.newly_scored.is_empty());
        assert!(diff.disappeared.is_empty());
        assert!(diff.rose_tier.is_empty());
        assert!(diff.fell_tier.is_empty());
    }
}
