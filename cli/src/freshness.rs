use crate::models::{DiscoverHit, DuplicateDrop, LookupRecord};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;

pub const DEFAULT_MAX_AGE_DAYS: i64 = 14;
pub const SOURCE_LOOKUP: &str = "lookup";
pub const SOURCE_SEARCH: &str = "search";
pub const SOURCE_DISCOVER: &str = "discover_histories";

#[derive(Debug, Clone)]
pub struct Freshness {
    pub score_date: Option<String>,
    pub age_days: Option<i64>,
    pub fresh: bool,
    pub reason: Option<String>,
}

pub fn normalize_date_str(value: &str) -> Option<String> {
    parse_date_str(value).map(|date| date.format("%Y-%m-%d").to_string())
}

pub fn normalize_date_value(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return normalize_date_str(text);
    }
    if let Some(number) = value.as_i64() {
        return epoch_to_date(number).map(|date| date.format("%Y-%m-%d").to_string());
    }
    if let Some(number) = value.as_u64() {
        return epoch_to_date(number as i64).map(|date| date.format("%Y-%m-%d").to_string());
    }
    if let Some(number) = value.as_f64() {
        return epoch_to_date(number as i64).map(|date| date.format("%Y-%m-%d").to_string());
    }
    None
}

pub fn assess_date(score_date: Option<&str>, now: DateTime<Utc>, max_age_days: i64) -> Freshness {
    let Some(raw) = score_date.filter(|value| !value.is_empty()) else {
        return Freshness {
            score_date: None,
            age_days: None,
            fresh: false,
            reason: Some("missing score date".into()),
        };
    };
    let Some(normalized) = normalize_date_str(raw) else {
        return Freshness {
            score_date: None,
            age_days: None,
            fresh: false,
            reason: Some(format!("unreadable score date: {raw}")),
        };
    };
    let date = NaiveDate::parse_from_str(&normalized, "%Y-%m-%d").expect("normalized date");
    let age_days = (now.date_naive() - date).num_days();
    if age_days > max_age_days {
        Freshness {
            score_date: Some(normalized.clone()),
            age_days: Some(age_days),
            fresh: false,
            reason: Some(format!(
                "score_date {normalized} is {age_days} days old (limit {max_age_days})"
            )),
        }
    } else {
        Freshness {
            score_date: Some(normalized),
            age_days: Some(age_days.max(0)),
            fresh: true,
            reason: None,
        }
    }
}

pub fn annotate_lookup(record: &mut LookupRecord, now: DateTime<Utc>, max_age_days: i64) {
    if record.score_source.is_none() {
        record.score_source = Some(SOURCE_LOOKUP.into());
    }
    let date_source = record.score_date.as_deref().or(record.data_date.as_deref());
    let assessed = assess_date(date_source, now, max_age_days);
    if let Some(date) = &assessed.score_date {
        record.data_date = Some(date.clone());
    }
    record.score_date = assessed.score_date;
    record.age_days = assessed.age_days;
    record.fresh = Some(assessed.fresh);
    record.stale_reason = assessed.reason;
}

pub fn annotate_discover(hit: &mut DiscoverHit, now: DateTime<Utc>, max_age_days: i64) {
    hit.score_source = Some(SOURCE_DISCOVER.into());
    let raw = hit.seen_date.as_ref().and_then(normalize_date_value);
    let assessed = assess_date(raw.as_deref(), now, max_age_days);
    if let Some(date) = &assessed.score_date {
        hit.seen_date = Some(Value::String(date.clone()));
    }
    hit.score_date = assessed.score_date;
    hit.age_days = assessed.age_days;
    hit.fresh = Some(assessed.fresh);
    hit.stale_reason = assessed.reason;
}

pub fn dedupe_lookups(records: Vec<LookupRecord>) -> (Vec<LookupRecord>, Vec<DuplicateDrop>) {
    dedupe_by(
        records,
        |record| record.handle.to_ascii_lowercase(),
        |record| record.score_date.clone(),
        |record| {
            record
                .score_source
                .clone()
                .unwrap_or_else(|| SOURCE_LOOKUP.into())
        },
        |record| record.handle.clone(),
    )
}

pub fn dedupe_discover(hits: Vec<DiscoverHit>) -> (Vec<DiscoverHit>, Vec<DuplicateDrop>) {
    dedupe_by(
        hits,
        |hit| hit.handle.to_ascii_lowercase(),
        |hit| hit.score_date.clone(),
        |hit| {
            hit.score_source
                .clone()
                .unwrap_or_else(|| SOURCE_DISCOVER.into())
        },
        |hit| hit.handle.clone(),
    )
}

fn dedupe_by<T>(
    rows: Vec<T>,
    key_of: impl Fn(&T) -> String,
    date_of: impl Fn(&T) -> Option<String>,
    source_of: impl Fn(&T) -> String,
    handle_of: impl Fn(&T) -> String,
) -> (Vec<T>, Vec<DuplicateDrop>) {
    let mut kept: Vec<T> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut drops = Vec::new();
    for row in rows {
        let key = key_of(&row);
        if let Some(&slot) = index.get(&key) {
            let challenger_wins = fresher(
                date_of(&row).as_deref(),
                source_of(&row).as_str(),
                date_of(&kept[slot]).as_deref(),
                source_of(&kept[slot]).as_str(),
            );
            if challenger_wins {
                drops.push(DuplicateDrop {
                    handle: handle_of(&row),
                    kept_source: source_of(&row),
                    dropped_source: source_of(&kept[slot]),
                    kept_score_date: date_of(&row),
                    dropped_score_date: date_of(&kept[slot]),
                    reason: "replaced by fresher or preferred source".into(),
                });
                kept[slot] = row;
            } else {
                drops.push(DuplicateDrop {
                    handle: handle_of(&row),
                    kept_source: source_of(&kept[slot]),
                    dropped_source: source_of(&row),
                    kept_score_date: date_of(&kept[slot]),
                    dropped_score_date: date_of(&row),
                    reason: "duplicate handle".into(),
                });
            }
        } else {
            index.insert(key, kept.len());
            kept.push(row);
        }
    }
    (kept, drops)
}

fn fresher(
    new_date: Option<&str>,
    new_source: &str,
    old_date: Option<&str>,
    old_source: &str,
) -> bool {
    match (new_date, old_date) {
        (Some(new), Some(old)) if new != old => new > old,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => source_rank(new_source) < source_rank(old_source),
    }
}

fn source_rank(source: &str) -> u8 {
    if source == SOURCE_LOOKUP {
        0
    } else {
        1
    }
}

pub fn split_stale_lookups(
    records: Vec<LookupRecord>,
    allow_stale: bool,
) -> (Vec<LookupRecord>, Vec<LookupRecord>) {
    if allow_stale {
        return (records, Vec::new());
    }
    let mut fresh = Vec::new();
    let mut stale = Vec::new();
    for record in records {
        if record.fresh == Some(true)
            || record.status == "error"
            || record.status == "invalid_handle"
        {
            fresh.push(record);
        } else if record.status == "no_profile" && record.score_date.is_none() {
            // No profile has no score date; keep it in the main list.
            fresh.push(record);
        } else {
            stale.push(record);
        }
    }
    (fresh, stale)
}

pub fn split_stale_discover(
    hits: Vec<DiscoverHit>,
    allow_stale: bool,
) -> (Vec<DiscoverHit>, Vec<DiscoverHit>) {
    if allow_stale {
        return (hits, Vec::new());
    }
    hits.into_iter().partition(|hit| hit.fresh == Some(true))
}

fn parse_date_str(value: &str) -> Option<NaiveDate> {
    let text = value.trim();
    if text.len() >= 10 && text.as_bytes().get(4) == Some(&b'-') {
        if let Ok(date) = NaiveDate::parse_from_str(&text[..10], "%Y-%m-%d") {
            return Some(date);
        }
    }
    text.parse::<i64>().ok().and_then(epoch_to_date)
}

fn epoch_to_date(value: i64) -> Option<NaiveDate> {
    let seconds = if value > 10_000_000_000 {
        value / 1000
    } else {
        value
    };
    DateTime::from_timestamp(seconds, 0).map(|stamp| stamp.date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-31T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn normalizes_iso_and_epoch_dates() {
        assert_eq!(
            normalize_date_str("2026-12-31T00:00:00Z").as_deref(),
            Some("2026-12-31")
        );
        assert_eq!(
            normalize_date_value(&json!(1782864000)).as_deref(),
            Some("2026-07-01")
        );
        assert_eq!(
            normalize_date_str("1751328000").as_deref(),
            Some("2025-07-01")
        );
    }

    #[test]
    fn missing_and_old_dates_are_stale() {
        let missing = assess_date(None, now(), 14);
        assert!(!missing.fresh);
        assert_eq!(missing.reason.as_deref(), Some("missing score date"));
        let old = assess_date(Some("2026-04-01"), now(), 14);
        assert!(!old.fresh);
        let recent = assess_date(Some("2026-12-20T00:00:00Z"), now(), 14);
        assert!(recent.fresh);
        assert_eq!(recent.age_days, Some(11));
    }

    #[test]
    fn dedupe_keeps_freshest_then_lookup() {
        let mut older = LookupRecord::empty("Alice", "ok");
        older.score_date = Some("2026-12-01".into());
        older.score_source = Some(SOURCE_DISCOVER.into());
        older.fresh = Some(true);
        let mut newer = LookupRecord::empty("alice", "ok");
        newer.score_date = Some("2026-12-30".into());
        newer.score_source = Some(SOURCE_LOOKUP.into());
        newer.fresh = Some(true);
        let (kept, drops) = dedupe_lookups(vec![older, newer]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].score_date.as_deref(), Some("2026-12-30"));
        assert_eq!(drops.len(), 1);
    }
}
