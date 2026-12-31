use crate::models::{DiffReport, DiscoverHit, LookupRecord, Snapshot};
use anyhow::{Context, Result};
use rust_xlsxwriter::Workbook;
use serde::Serialize;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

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

pub fn write_snapshot(snapshot: &Snapshot, path: &Path) -> Result<()> {
    let file = File::create(path).with_context(|| format!("create {}", path.display()))?;
    serde_json::to_writer_pretty(file, snapshot)?;
    Ok(())
}

fn writer_for(out: Option<&Path>) -> Result<Box<dyn Write>> {
    if let Some(path) = out {
        Ok(Box::new(
            File::create(path).with_context(|| format!("create {}", path.display()))?,
        ))
    } else {
        Ok(Box::new(io::stdout()))
    }
}

fn write_json<T: Serialize + ?Sized>(value: &T, out: Option<&Path>) -> Result<()> {
    let mut writer = writer_for(out)?;
    serde_json::to_writer_pretty(&mut writer, value)?;
    writeln!(writer)?;
    Ok(())
}

fn write_jsonl<T: Serialize>(values: &[T], out: Option<&Path>) -> Result<()> {
    let mut writer = writer_for(out)?;
    for value in values {
        serde_json::to_writer(&mut writer, value)?;
        writeln!(writer)?;
    }
    Ok(())
}

fn opt_text(value: &Option<serde_json::Value>) -> String {
    match value {
        Some(v) => v.to_string(),
        None => String::new(),
    }
}

fn write_lookup_csv(records: &[LookupRecord], out: Option<&Path>) -> Result<()> {
    let mut writer = csv::Writer::from_writer(writer_for(out)?);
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
            record.tier.as_deref().unwrap_or(""),
            record.profile_url.as_deref().unwrap_or(""),
            record.error.as_deref().unwrap_or(""),
        ])?;
    }
    writer.flush()?;
    Ok(())
}

fn write_lookup_table(records: &[LookupRecord], out: Option<&Path>) -> Result<()> {
    let mut writer = writer_for(out)?;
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
    Ok(())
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
        sheet.write_string(r, 14, record.tier.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 15, record.profile_url.as_deref().unwrap_or(""))?;
        sheet.write_string(r, 16, record.error.as_deref().unwrap_or(""))?;
    }
    workbook.save(path)?;
    Ok(())
}

fn write_xlsx_number(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    value: &Option<serde_json::Value>,
) -> Result<()> {
    if let Some(number) = value.as_ref().and_then(|v| v.as_f64()) {
        sheet.write_number(row, col, number)?;
    } else {
        sheet.write_string(row, col, "")?;
    }
    Ok(())
}

fn write_discover_csv(hits: &[DiscoverHit], out: Option<&Path>) -> Result<()> {
    let mut writer = csv::Writer::from_writer(writer_for(out)?);
    writer.write_record([
        "handle",
        "screen_name",
        "name",
        "score_value",
        "followers_value",
        "tags",
        "source",
        "seen_date",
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
        ])?;
    }
    writer.flush()?;
    Ok(())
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
    }
    workbook.save(path)?;
    Ok(())
}
