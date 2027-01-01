use crate::fsutil::{atomic_write, atomic_write_with};
use crate::models::{DiffReport, DiscoverHit, LookupRecord, Snapshot};
use anyhow::{Context, Result};
use rust_xlsxwriter::Workbook;
use serde::Serialize;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Table,
    Json,
    Jsonl,
    Csv,
    Xlsx,
}

impl Format {
    pub fn parse(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "table" => Ok(Self::Table),
            "json" => Ok(Self::Json),
            "jsonl" => Ok(Self::Jsonl),
            "csv" => Ok(Self::Csv),
            "xlsx" => Ok(Self::Xlsx),
            other => anyhow::bail!("unknown format: {other}"),
        }
    }
}

pub fn write_lookups(records: &[LookupRecord], format: Format, out: Option<&Path>) -> Result<()> {
    match format {
        Format::Json => write_json(records, out),
        Format::Jsonl => write_jsonl(records, out),
        Format::Csv => write_lookup_csv(records, out),
        Format::Xlsx => write_lookup_xlsx(records, out.context("xlsx output needs --out")?),
        Format::Table => write_lookup_table(records, out),
    }
}

pub fn write_discover(hits: &[DiscoverHit], format: Format, out: Option<&Path>) -> Result<()> {
    match format {
        Format::Json => write_json(hits, out),
        Format::Jsonl => write_jsonl(hits, out),
        Format::Csv => write_discover_csv(hits, out),
        Format::Xlsx => write_discover_xlsx(hits, out.context("xlsx output needs --out")?),
        Format::Table => write_jsonl(hits, out),
    }
}

pub fn write_diff(report: &DiffReport, format: Format, out: Option<&Path>) -> Result<()> {
    match format {
        Format::Json | Format::Table => write_json(report, out),
        Format::Jsonl => write_jsonl(std::slice::from_ref(report), out),
        Format::Csv | Format::Xlsx => write_json(report, out),
    }
}

pub fn write_merged(records: &[LookupRecord], format: Format, out: Option<&Path>) -> Result<()> {
    match format {
        Format::Json | Format::Jsonl | Format::Table => write_lookups(records, format, out),
        Format::Csv => write_merge_csv(records, out),
        Format::Xlsx => write_merge_xlsx(records, out.context("xlsx output needs --out")?),
    }
}

fn score_two_decimals(value: &Option<serde_json::Value>) -> String {
    match value.as_ref().and_then(serde_json::Value::as_f64) {
        Some(number) => format!("{number:.2}"),
        None => String::new(),
    }
}

fn write_merge_csv(records: &[LookupRecord], out: Option<&Path>) -> Result<()> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record([
        "rank",
        "handle",
        "score",
        "score_raw",
        "followers",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "tier",
        "tags",
    ])?;
    for record in records {
        writer.write_record([
            record.rank.map(|rank| rank.to_string()).unwrap_or_default(),
            record.handle.clone(),
            score_two_decimals(&record.score_value),
            opt_text(&record.score_value),
            opt_text(&record.followers),
            record.score_date.clone().unwrap_or_default(),
            record
                .age_days
                .map(|age| age.to_string())
                .unwrap_or_default(),
            record.score_source.clone().unwrap_or_default(),
            record
                .fresh
                .map(|fresh| fresh.to_string())
                .unwrap_or_default(),
            record.tier.clone().unwrap_or_default(),
            record.tags.join("|"),
        ])?;
    }
    writer.flush()?;
    persist_bytes(out, &writer.into_inner()?)
}

fn write_merge_xlsx(records: &[LookupRecord], path: &Path) -> Result<()> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let headers = [
        "rank",
        "handle",
        "score",
        "score_raw",
        "followers",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "tier",
        "tags",
    ];
    for (col, header) in headers.iter().enumerate() {
        sheet.write_string(0, col as u16, *header)?;
    }
    for (row, record) in records.iter().enumerate() {
        let r = (row + 1) as u32;
        sheet.write_string(
            r,
            0,
            record.rank.map(|rank| rank.to_string()).unwrap_or_default(),
        )?;
        sheet.write_string(r, 1, &record.handle)?;
        sheet.write_string(r, 2, score_two_decimals(&record.score_value))?;
        sheet.write_string(r, 3, opt_text(&record.score_value))?;
        write_xlsx_number(sheet, r, 4, &record.followers)?;
        sheet.write_string(r, 5, record.score_date.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            6,
            record
                .age_days
                .map(|age| age.to_string())
                .unwrap_or_default(),
        )?;
        sheet.write_string(r, 7, record.score_source.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            8,
            record
                .fresh
                .map(|fresh| fresh.to_string())
                .unwrap_or_default(),
        )?;
        sheet.write_string(r, 9, record.tier.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 10, record.tags.join("|"))?;
    }
    let tmp = xlsx_tmp_path(path);
    workbook.save(&tmp)?;
    crate::fsutil::atomic_write(path, &std::fs::read(&tmp)?)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

pub fn write_snapshot(snapshot: &Snapshot, path: &Path) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(snapshot)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

pub fn write_snapshot_status(path: &Path, status: &crate::models::SnapshotStatus) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(status)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

fn persist_bytes(out: Option<&Path>, bytes: &[u8]) -> Result<()> {
    if let Some(path) = out {
        atomic_write(path, bytes)?;
    } else {
        io::stdout().write_all(bytes)?;
    }
    Ok(())
}

fn xlsx_tmp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("out.xlsx");
    path.with_file_name(format!(".{name}.tmp.xlsx"))
}

fn write_json<T: Serialize + ?Sized>(value: &T, out: Option<&Path>) -> Result<()> {
    if let Some(path) = out {
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        atomic_write(path, &bytes)?;
        return Ok(());
    }
    let mut writer = io::stdout();
    serde_json::to_writer_pretty(&mut writer, value)?;
    writeln!(writer)?;
    Ok(())
}

fn write_jsonl<T: Serialize>(values: &[T], out: Option<&Path>) -> Result<()> {
    if let Some(path) = out {
        atomic_write_with(path, |file| {
            for value in values {
                serde_json::to_writer(&mut *file, value)?;
                file.write_all(b"\n")?;
            }
            Ok(())
        })?;
        return Ok(());
    }
    let mut writer = io::stdout();
    for value in values {
        serde_json::to_writer(&mut writer, value)?;
        writeln!(writer)?;
    }
    Ok(())
}

fn opt_text(value: &Option<serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    }
}

fn write_lookup_csv(records: &[LookupRecord], out: Option<&Path>) -> Result<()> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record([
        "handle",
        "status",
        "id",
        "screen_name",
        "name",
        "category",
        "tags",
        "score_value",
        "score_delta",
        "followers",
        "friends",
        "tweets",
        "register_date",
        "data_date",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "stale_reason",
        "tier",
        "profile_url",
        "error",
    ])?;
    for record in records {
        writer.write_record([
            record.handle.as_str(),
            record.status.as_str(),
            record.id.as_deref().unwrap_or(""),
            record.screen_name.as_deref().unwrap_or(""),
            record.name.as_deref().unwrap_or(""),
            record.category.as_deref().unwrap_or(""),
            &record.tags.join("|"),
            &opt_text(&record.score_value),
            &opt_text(&record.score_delta),
            &opt_text(&record.followers),
            &opt_text(&record.friends),
            &opt_text(&record.tweets),
            &opt_text(&record.register_date),
            record.data_date.as_deref().unwrap_or(""),
            record.score_date.as_deref().unwrap_or(""),
            &record
                .age_days
                .map(|age| age.to_string())
                .unwrap_or_default(),
            record.score_source.as_deref().unwrap_or(""),
            &record
                .fresh
                .map(|fresh| fresh.to_string())
                .unwrap_or_default(),
            record.stale_reason.as_deref().unwrap_or(""),
            record.tier.as_deref().unwrap_or(""),
            record.profile_url.as_deref().unwrap_or(""),
            record.error.as_deref().unwrap_or(""),
        ])?;
    }
    writer.flush()?;
    persist_bytes(out, &writer.into_inner()?)
}

fn write_lookup_table(records: &[LookupRecord], out: Option<&Path>) -> Result<()> {
    let mut writer = Vec::new();
    writeln!(
        writer,
        "{:<16} {:<12} {:>12} {:>10} {:<12} tags",
        "handle", "status", "score", "delta", "tier"
    )?;
    for record in records {
        writeln!(
            writer,
            "{:<16} {:<12} {:>12} {:>10} {:<12} {}",
            record.handle,
            record.status,
            opt_text(&record.score_value),
            opt_text(&record.score_delta),
            record.tier.clone().unwrap_or_default(),
            record.tags.join("|")
        )?;
    }
    persist_bytes(out, &writer)
}

fn write_lookup_xlsx(records: &[LookupRecord], path: &Path) -> Result<()> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let headers = [
        "handle",
        "status",
        "id",
        "screen_name",
        "name",
        "category",
        "tags",
        "score_value",
        "score_delta",
        "followers",
        "friends",
        "tweets",
        "register_date",
        "data_date",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "stale_reason",
        "tier",
        "profile_url",
        "error",
    ];
    for (col, header) in headers.iter().enumerate() {
        sheet.write_string(0, col as u16, *header)?;
    }
    for (row, record) in records.iter().enumerate() {
        let r = (row + 1) as u32;
        sheet.write_string(r, 0, &record.handle)?;
        sheet.write_string(r, 1, &record.status)?;
        sheet.write_string(r, 2, record.id.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 3, record.screen_name.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 4, record.name.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 5, record.category.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 6, record.tags.join("|"))?;
        write_xlsx_number(sheet, r, 7, &record.score_value)?;
        write_xlsx_number(sheet, r, 8, &record.score_delta)?;
        write_xlsx_number(sheet, r, 9, &record.followers)?;
        write_xlsx_number(sheet, r, 10, &record.friends)?;
        write_xlsx_number(sheet, r, 11, &record.tweets)?;
        write_xlsx_number(sheet, r, 12, &record.register_date)?;
        sheet.write_string(r, 13, record.data_date.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 14, record.score_date.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            15,
            record
                .age_days
                .map(|age| age.to_string())
                .unwrap_or_default(),
        )?;
        sheet.write_string(r, 16, record.score_source.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            17,
            record
                .fresh
                .map(|fresh| fresh.to_string())
                .unwrap_or_default(),
        )?;
        sheet.write_string(r, 18, record.stale_reason.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 19, record.tier.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 20, record.profile_url.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 21, record.error.as_deref().unwrap_or(""))?;
    }
    let tmp = xlsx_tmp_path(path);
    workbook.save(&tmp)?;
    crate::fsutil::atomic_write(path, &std::fs::read(&tmp)?)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

fn write_xlsx_number(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    value: &Option<serde_json::Value>,
) -> Result<()> {
    let Some(raw) = value.as_ref() else {
        sheet.write_string(row, col, "")?;
        return Ok(());
    };
    let text = raw.to_string();
    if let Some(number) = raw.as_f64() {
        // Keep Excel numeric when the f64 round-trip preserves the API decimal.
        if number.to_string() == text || format!("{number}") == text {
            sheet.write_number(row, col, number)?;
            return Ok(());
        }
    }
    sheet.write_string(row, col, text)?;
    Ok(())
}

fn write_discover_csv(hits: &[DiscoverHit], out: Option<&Path>) -> Result<()> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record([
        "handle",
        "screen_name",
        "name",
        "score_value",
        "followers_value",
        "tags",
        "source",
        "seen_date",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "stale_reason",
    ])?;
    for hit in hits {
        writer.write_record([
            hit.handle.as_str(),
            hit.screen_name.as_str(),
            hit.name.as_deref().unwrap_or(""),
            &opt_text(&hit.score_value),
            &opt_text(&hit.followers_value),
            &hit.tags.join("|"),
            hit.source.as_str(),
            &opt_text(&hit.seen_date),
            hit.score_date.as_deref().unwrap_or(""),
            &hit.age_days.map(|age| age.to_string()).unwrap_or_default(),
            hit.score_source.as_deref().unwrap_or(""),
            &hit.fresh.map(|fresh| fresh.to_string()).unwrap_or_default(),
            hit.stale_reason.as_deref().unwrap_or(""),
        ])?;
    }
    writer.flush()?;
    persist_bytes(out, &writer.into_inner()?)
}

fn write_discover_xlsx(hits: &[DiscoverHit], path: &Path) -> Result<()> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let headers = [
        "handle",
        "screen_name",
        "name",
        "score_value",
        "followers_value",
        "tags",
        "source",
        "seen_date",
        "score_date",
        "age_days",
        "score_source",
        "fresh",
        "stale_reason",
    ];
    for (col, header) in headers.iter().enumerate() {
        sheet.write_string(0, col as u16, *header)?;
    }
    for (row, hit) in hits.iter().enumerate() {
        let r = (row + 1) as u32;
        sheet.write_string(r, 0, &hit.handle)?;
        sheet.write_string(r, 1, &hit.screen_name)?;
        sheet.write_string(r, 2, hit.name.as_deref().unwrap_or(""))?;
        write_xlsx_number(sheet, r, 3, &hit.score_value)?;
        write_xlsx_number(sheet, r, 4, &hit.followers_value)?;
        sheet.write_string(r, 5, hit.tags.join("|"))?;
        sheet.write_string(r, 6, &hit.source)?;
        sheet.write_string(r, 7, opt_text(&hit.seen_date))?;
        sheet.write_string(r, 8, hit.score_date.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            9,
            hit.age_days.map(|age| age.to_string()).unwrap_or_default(),
        )?;
        sheet.write_string(r, 10, hit.score_source.as_deref().unwrap_or(""))?;
        sheet.write_string(
            r,
            11,
            hit.fresh.map(|fresh| fresh.to_string()).unwrap_or_default(),
        )?;
        sheet.write_string(r, 12, hit.stale_reason.as_deref().unwrap_or(""))?;
    }
    let tmp = xlsx_tmp_path(path);
    workbook.save(&tmp)?;
    crate::fsutil::atomic_write(path, &std::fs::read(&tmp)?)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DiscoverHit;
    use serde_json::json;

    fn dated_hit() -> DiscoverHit {
        DiscoverHit {
            handle: "alice".into(),
            screen_name: "alice".into(),
            name: Some("Alice Nguyen".into()),
            score_value: Some(json!(400)),
            followers_value: Some(json!(10)),
            tags: vec!["Influencer".into()],
            source: "recent_follower".into(),
            seen_date: Some(json!("2026-12-29")),
            bio: None,
            category: None,
            score_date: Some("2026-12-29".into()),
            age_days: Some(2),
            score_source: Some("discover".into()),
            fresh: Some(true),
            stale_reason: None,
        }
    }

    fn read_xlsx_xml(path: &Path) -> String {
        let script = "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); sys.stdout.buffer.write(b'\\n'.join(z.read(n) for n in z.namelist() if n.endswith('.xml')))";
        let candidates: &[&str] = if cfg!(windows) {
            &["python3", "python"]
        } else {
            &["python3"]
        };
        let mut last_err = String::new();
        for bin in candidates {
            match std::process::Command::new(bin)
                .env("PYTHONUTF8", "1")
                .args(["-c", script, path.to_str().unwrap()])
                .output()
            {
                Ok(output) if output.status.success() => {
                    return String::from_utf8_lossy(&output.stdout).into_owned();
                }
                Ok(output) => {
                    last_err = format!(
                        "{bin} failed ({}): {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                Err(err) => {
                    last_err = format!("{bin} spawn failed: {err}");
                }
            }
        }
        panic!("could not inspect xlsx archive: {last_err}");
    }

    #[test]
    fn discover_csv_and_xlsx_write_plain_dates() {
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("hits.csv");
        write_discover(&[dated_hit()], Format::Csv, Some(&csv_path)).unwrap();
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains("2026-12-29"), "{csv}");
        assert!(!csv.contains("\"\"\""), "{csv}");
        assert!(!csv.contains("\"2026-12-29\""), "{csv}");

        let xlsx_path = dir.path().join("hits.xlsx");
        write_discover(&[dated_hit()], Format::Xlsx, Some(&xlsx_path)).unwrap();
        let archive = read_xlsx_xml(&xlsx_path);
        assert!(archive.contains("2026-12-29"), "{archive}");
        assert!(!archive.contains("\"2026-12-29\""), "{archive}");
    }
}
