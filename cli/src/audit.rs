use crate::freshness::{
    annotate_lookup, dedupe_lookups, normalize_date_str, split_stale_lookups, SOURCE_LOOKUP,
};
use crate::models::{DuplicateDrop, LookupRecord};
use crate::parse::{normalize_handle, parse_handle_line};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct LoadedRow {
    pub file: String,
    pub line: usize,
    pub record: LookupRecord,
    pub malformed: Option<String>,
    pub undated_export: bool,
}

#[derive(Debug, Default)]
pub struct CheckReport {
    pub duplicates: Vec<DuplicateDrop>,
    pub stale: Vec<String>,
    pub below_min: Vec<String>,
    pub missing_fields: Vec<String>,
    pub malformed: Vec<String>,
    pub drift: Vec<String>,
    pub info: Vec<String>,
}

impl CheckReport {
    pub fn hard_failures(&self) -> usize {
        self.duplicates.len()
            + self.stale.len()
            + self.below_min.len()
            + self.missing_fields.len()
            + self.malformed.len()
            + self.drift.len()
    }
}

pub fn load_score_file(path: &Path) -> Result<Vec<LoadedRow>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let file = path.display().to_string();
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return load_jsonish(&file, &text);
    }
    if looks_like_csv(&text) {
        return load_csv(&file, &text);
    }
    Ok(load_text(&file, &text))
}

fn looks_like_csv(text: &str) -> bool {
    text.lines()
        .next()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("handle") && lower.contains(',')
        })
        .unwrap_or(false)
}

fn load_jsonish(file: &str, text: &str) -> Result<Vec<LoadedRow>> {
    if let Ok(snapshot) = serde_json::from_str::<crate::models::Snapshot>(text) {
        return Ok(snapshot
            .accounts
            .into_iter()
            .enumerate()
            .map(|(index, record)| LoadedRow {
                file: file.to_string(),
                line: index + 1,
                record,
                malformed: None,
                undated_export: false,
            })
            .collect());
    }
    if let Ok(records) = serde_json::from_str::<Vec<LookupRecord>>(text) {
        return Ok(records
            .into_iter()
            .enumerate()
            .map(|(index, record)| LoadedRow {
                file: file.to_string(),
                line: index + 1,
                record,
                malformed: None,
                undated_export: false,
            })
            .collect());
    }
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<LookupRecord>(line) {
            Ok(record) => rows.push(LoadedRow {
                file: file.to_string(),
                line: index + 1,
                record,
                malformed: None,
                undated_export: false,
            }),
            Err(err) => rows.push(LoadedRow {
                file: file.to_string(),
                line: index + 1,
                record: LookupRecord::empty("", "error"),
                malformed: Some(format!("line {}: {err}", index + 1)),
                undated_export: false,
            }),
        }
    }
    if rows.is_empty() {
        anyhow::bail!("{file} is not JSON, JSONL, CSV, or a handle export");
    }
    Ok(rows)
}

fn load_csv(file: &str, text: &str) -> Result<Vec<LoadedRow>> {
    let mut reader = csv::Reader::from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let mut rows = Vec::new();
    for (index, item) in reader.records().enumerate() {
        let record = item?;
        let get = |name: &str| {
            headers
                .iter()
                .position(|header| header.eq_ignore_ascii_case(name))
                .and_then(|pos| record.get(pos))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let handle = get("handle");
        let mut lookup = LookupRecord::empty(handle.clone(), nonempty(get("status"), "ok"));
        lookup.screen_name = empty_to_none(get("screen_name"));
        lookup.name = empty_to_none(get("name"));
        lookup.category = empty_to_none(get("category"));
        lookup.description =
            empty_to_none(get("description")).or_else(|| empty_to_none(get("bio")));
        lookup.score_value = parse_json_number(&get("score_value"))
            .or_else(|| parse_json_number(&get("score")))
            .or_else(|| parse_json_number(&get("score_raw")));
        lookup.followers = parse_json_number(&get("followers"));
        lookup.tags = split_tags(&get("tags"));
        let date = first_nonempty(&[get("score_date"), get("data_date"), get("seen_date")]);
        lookup.data_date = date.clone();
        lookup.score_date = date.and_then(|value| normalize_date_str(&value));
        lookup.score_source = empty_to_none(get("score_source")).or(Some(SOURCE_LOOKUP.into()));
        let malformed = if normalize_handle(&handle).is_none() {
            Some(format!("{file}:{} malformed handle {handle}", index + 2))
        } else {
            None
        };
        rows.push(LoadedRow {
            file: file.to_string(),
            line: index + 2,
            record: lookup,
            malformed,
            undated_export: false,
        });
    }
    Ok(rows)
}

fn load_text(file: &str, text: &str) -> Vec<LoadedRow> {
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || is_ignored_export_line(trimmed) {
            continue;
        }
        if !is_numbered_export_line(trimmed) {
            continue;
        }
        let Some(handle) = parse_handle_line(trimmed) else {
            rows.push(LoadedRow {
                file: file.to_string(),
                line: index + 1,
                record: LookupRecord::empty(trimmed, "invalid_handle"),
                malformed: Some(format!("{file}:{} malformed handle", index + 1)),
                undated_export: true,
            });
            continue;
        };
        let mut record = LookupRecord::empty(handle, "ok");
        record.score_value = export_score(trimmed);
        record.tags = export_tags(trimmed);
        record.score_source = Some("export".into());
        rows.push(LoadedRow {
            file: file.to_string(),
            line: index + 1,
            record,
            malformed: None,
            undated_export: true,
        });
    }
    rows
}

pub fn check_rows(
    rows: Vec<LoadedRow>,
    now: DateTime<Utc>,
    max_age_days: i64,
    min_score: Option<f64>,
    strict: bool,
) -> (Vec<LookupRecord>, CheckReport) {
    let mut report = CheckReport::default();
    let mut records = Vec::new();
    for row in rows {
        if let Some(reason) = row.malformed {
            report.malformed.push(reason);
            continue;
        }
        let mut record = row.record;
        if normalize_handle(&record.handle).is_none() {
            report.malformed.push(format!(
                "{}:{} malformed handle {}",
                row.file, row.line, record.handle
            ));
            continue;
        }
        annotate_lookup(&mut record, now, max_age_days);
        if record.score_value.is_none() {
            report.missing_fields.push(format!(
                "{}:{} {} missing score_value",
                row.file, row.line, record.handle
            ));
        }
        let undated = row.undated_export && record.score_date.is_none();
        if undated && !strict {
            report
                .info
                .push(format!("{}: no date in source", record.handle));
        } else {
            if record.score_date.is_none() {
                report.missing_fields.push(format!(
                    "{}:{} {} missing score date",
                    row.file, row.line, record.handle
                ));
            }
            if record.fresh != Some(true) {
                report.stale.push(format!(
                    "{} {} ({})",
                    record.handle,
                    record.score_date.as_deref().unwrap_or("unknown"),
                    record
                        .stale_reason
                        .as_deref()
                        .unwrap_or("stale or unknown date")
                ));
            }
        }
        if let (Some(min), Some(score)) = (min_score, record.score_f64()) {
            if score < min {
                report
                    .below_min
                    .push(format!("{} score {} < {min}", record.handle, score));
            }
        }
        records.push(record);
    }
    let (kept, drops) = dedupe_lookups(records);
    report.duplicates = drops;
    (kept, report)
}

pub fn merge_rows(
    rows: Vec<LoadedRow>,
    now: DateTime<Utc>,
    max_age_days: i64,
    allow_stale: bool,
) -> (Vec<LookupRecord>, Vec<LookupRecord>, Vec<DuplicateDrop>) {
    let mut records = Vec::new();
    for row in rows {
        if row.malformed.is_some() {
            continue;
        }
        let mut record = row.record;
        annotate_lookup(&mut record, now, max_age_days);
        records.push(record);
    }
    let (deduped, drops) = dedupe_lookups(records);
    let (fresh, stale) = split_stale_lookups(deduped, allow_stale);
    let mut fresh = fresh;
    fresh.sort_by(|a, b| {
        b.score_f64()
            .partial_cmp(&a.score_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    (fresh, stale, drops)
}

pub fn score_drift(stored: Option<f64>, current: Option<f64>, tolerance: f64) -> bool {
    match (stored, current) {
        (Some(left), Some(right)) => (left - right).abs() > tolerance,
        (None, None) => false,
        _ => true,
    }
}

fn export_score(line: &str) -> Option<Value> {
    let lower = line.to_ascii_lowercase();
    for marker in ["skor ", "score "] {
        if let Some(index) = lower.find(marker) {
            let rest = line[index + marker.len()..].trim();
            let token = rest
                .split(|c: char| c.is_whitespace() || c == '|')
                .next()
                .unwrap_or("");
            if let Ok(number) = token.parse::<f64>() {
                return serde_json::Number::from_f64(number).map(Value::Number);
            }
        }
    }
    None
}

fn export_tags(line: &str) -> Vec<String> {
    line.split('|')
        .map(str::trim)
        .filter(|part| part.eq_ignore_ascii_case("Influencer"))
        .map(|_| "Influencer".to_string())
        .collect()
}

fn is_ignored_export_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("gabungan") || lower.starts_with("total") {
        return true;
    }
    trimmed
        .chars()
        .all(|ch| ch == '=' || ch == '-' || ch.is_whitespace())
}

fn is_numbered_export_line(line: &str) -> bool {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    if !chars.next().is_some_and(|ch| ch.is_ascii_digit()) {
        return false;
    }
    let rest = trimmed.trim_start_matches(|ch: char| ch.is_ascii_digit());
    rest.starts_with('.') || rest.starts_with(')') || rest.starts_with(']')
}

fn parse_json_number(value: &str) -> Option<Value> {
    if value.is_empty() {
        return None;
    }
    value
        .parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map(Value::Number)
}

fn split_tags(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value
            .split('|')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(ToString::to_string)
            .collect()
    }
}

fn empty_to_none(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn nonempty(value: String, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

fn first_nonempty(values: &[String]) -> Option<String> {
    values.iter().find(|value| !value.is_empty()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn parses_export_text_and_flags_stale_and_dupes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("export.txt");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(
            file,
            "  1. @garyvee          | Skor 4416 | Influencer | aktif"
        )
        .unwrap();
        writeln!(file, "2. @GaryVee | Skor 4400 | Influencer | aktif").unwrap();
        writeln!(file, "3. @!!!").unwrap();
        let rows = load_score_file(&path).unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-31T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (_kept, report) = check_rows(rows, now, 14, Some(300.0), false);
        assert!(!report.duplicates.is_empty());
        assert!(!report.malformed.is_empty());
        assert!(report.stale.is_empty());
        assert!(report
            .info
            .iter()
            .any(|line| line.contains("no date in source")));
    }

    #[test]
    fn plain_text_check_ignores_titles_and_strict_flags_missing_dates() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("export.txt");
        fs::write(
            &path,
            "GABUNGAN daftar\nTotal 2\n==========\n----------\n1. @garyvee | Skor 4416 | Influencer | aktif\n",
        )
        .unwrap();
        let rows = load_score_file(&path).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].record.handle, "garyvee");
        let now = DateTime::parse_from_rfc3339("2026-12-31T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (_kept, loose) = check_rows(rows.clone(), now, 14, None, false);
        assert!(loose.stale.is_empty());
        assert!(loose.malformed.is_empty());
        assert_eq!(loose.info, vec!["garyvee: no date in source".to_string()]);
        let (_kept, strict) = check_rows(rows, now, 14, None, true);
        assert!(!strict.stale.is_empty());
    }
}
