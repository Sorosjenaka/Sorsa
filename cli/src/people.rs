use crate::models::{DiscoverHit, LookupRecord};
use crate::parse::{normalize_handle, parse_handles_from_text};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const PERSON_TAGS: &[&str] = &["influencer", "person", "individual"];

const DEFAULT_KEYWORDS: &[&str] = &[
    "news",
    "labs",
    "dao",
    "protocol",
    "exchange",
    "capital",
    "ventures",
    "foundation",
    "official",
    "app",
    "network",
    "finance",
    "wallet",
    "bot",
    "daily",
    "alerts",
    "media",
    "research",
    "fund",
    "studio",
    "club",
    "academy",
    "project",
    "nft",
    "defi",
    "marketplace",
    "infrastructure",
    "analytics",
    "memecoin",
];

#[derive(Debug, Clone)]
pub struct PersonView {
    pub handle: String,
    pub name: Option<String>,
    pub score: Option<Value>,
    pub tags: Vec<String>,
    pub bio: Option<String>,
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DroppedAccount {
    pub handle: String,
    pub name: String,
    pub score: String,
    pub tags: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct KeywordList {
    words: Vec<String>,
}

impl KeywordList {
    pub fn load(extra: Option<&Path>) -> Result<Self> {
        let mut words: Vec<String> = DEFAULT_KEYWORDS
            .iter()
            .map(|word| word.to_string())
            .collect();
        if let Some(path) = extra {
            let text = fs::read_to_string(path)
                .with_context(|| format!("read keyword file {}", path.display()))?;
            for line in text.lines() {
                let word = line.trim();
                if word.is_empty() || word.starts_with('#') {
                    continue;
                }
                let key = word.to_ascii_lowercase();
                if !words.iter().any(|existing| existing == &key) {
                    words.push(key);
                }
            }
        }
        Ok(Self { words })
    }
}

pub fn classify(view: &PersonView, keywords: &KeywordList) -> Result<(), String> {
    if let Some(signal) = brand_signal(view, keywords) {
        return Err(format!("brand_signal:{signal}"));
    }
    if let Some(category) = view
        .category
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !is_person_tag(category) {
            return Err(format!("category:{category}"));
        }
    }
    if view.tags.is_empty() {
        if view.name.as_deref().is_some_and(looks_personal) {
            return Ok(());
        }
        return Err("untagged_ambiguous".into());
    }
    for tag in &view.tags {
        if !is_person_tag(tag) {
            return Err(format!("non_person_tag:{tag}"));
        }
    }
    Ok(())
}

pub fn view_from_hit(hit: &DiscoverHit) -> PersonView {
    PersonView {
        handle: hit.handle.clone(),
        name: hit.name.clone(),
        score: hit.score_value.clone(),
        tags: hit.tags.clone(),
        bio: None,
        category: None,
    }
}

pub fn view_from_record(record: &LookupRecord) -> PersonView {
    PersonView {
        handle: record.handle.clone(),
        name: record.name.clone(),
        score: record.score_value.clone(),
        tags: record.tags.clone(),
        bio: record.description.clone(),
        category: record.category.clone(),
    }
}

pub fn dropped_from(view: &PersonView, reason: String) -> DroppedAccount {
    DroppedAccount {
        handle: view.handle.clone(),
        name: view.name.clone().unwrap_or_default(),
        score: view
            .score
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        tags: view.tags.join("|"),
        reason,
    }
}

pub fn load_exclude(paths: &[PathBuf]) -> Result<HashSet<String>> {
    let mut excluded = HashSet::new();
    for path in paths {
        let text = fs::read_to_string(path)
            .with_context(|| format!("read exclude file {}", path.display()))?;
        for handle in parse_handles_from_text(&text) {
            if let Some(normalized) = normalize_handle(&handle) {
                excluded.insert(normalized.to_ascii_lowercase());
            }
        }
        if looks_like_handle_csv(&text) {
            for line in text.lines().skip(1) {
                let first = line.split(',').next().unwrap_or("").trim();
                if let Some(handle) = normalize_handle(first) {
                    excluded.insert(handle.to_ascii_lowercase());
                }
            }
        }
    }
    Ok(excluded)
}

pub fn write_dropped(path: &Path, rows: &[DroppedAccount]) -> Result<()> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(["handle", "name", "score", "tags", "reason"])?;
    for row in rows {
        writer.write_record([
            row.handle.as_str(),
            row.name.as_str(),
            row.score.as_str(),
            row.tags.as_str(),
            row.reason.as_str(),
        ])?;
    }
    writer.flush()?;
    crate::fsutil::atomic_write(path, &writer.into_inner()?)
}

pub fn dropped_path(out: Option<&Path>) -> PathBuf {
    match out.and_then(|path| path.parent()) {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("dropped_accounts.csv"),
        _ => PathBuf::from("dropped_accounts.csv"),
    }
}

fn is_person_tag(tag: &str) -> bool {
    PERSON_TAGS
        .iter()
        .any(|person| tag.trim().eq_ignore_ascii_case(person))
}

fn looks_personal(name: &str) -> bool {
    let words: Vec<&str> = name.split_whitespace().collect();
    if !(2..=4).contains(&words.len()) {
        return false;
    }
    words.iter().all(|word| {
        let trimmed = word.trim_matches(|ch| ch == '.' || ch == ',');
        !trimmed.is_empty()
            && trimmed
                .chars()
                .all(|ch| ch.is_alphabetic() || ch == '-' || ch == '\'')
    })
}

fn brand_signal(view: &PersonView, keywords: &KeywordList) -> Option<String> {
    let bio = view.bio.as_deref().unwrap_or("");
    if has_ticker(&view.handle) || view.name.as_deref().is_some_and(has_ticker) || has_ticker(bio) {
        return Some("$TICKER".into());
    }
    for keyword in &keywords.words {
        if contains_signal(&view.handle, keyword)
            || view
                .name
                .as_deref()
                .is_some_and(|name| contains_signal(name, keyword))
            || contains_signal(bio, keyword)
        {
            return Some(keyword.clone());
        }
    }
    None
}

fn has_ticker(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .windows(2)
        .any(|pair| pair[0] == b'$' && pair[1].is_ascii_alphabetic())
}

fn contains_signal(text: &str, keyword: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if keyword.len() <= 3 {
        return lower
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|token| token == keyword);
    }
    lower.contains(keyword)
}

fn looks_like_handle_csv(text: &str) -> bool {
    text.lines()
        .next()
        .map(|line| line.to_ascii_lowercase().contains("handle") && line.contains(','))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(handle: &str, name: &str, tags: &[&str]) -> PersonView {
        PersonView {
            handle: handle.into(),
            name: Some(name.into()),
            score: Some(json!(400)),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            bio: None,
            category: None,
        }
    }

    #[test]
    fn classifier_keeps_people_and_records_drop_reasons() {
        let keywords = KeywordList::load(None).unwrap();
        assert!(classify(&view("alice", "Alice Nguyen", &["Influencer"]), &keywords).is_ok());
        assert_eq!(
            classify(&view("coinlabs", "Coin Labs", &["Project"]), &keywords).unwrap_err(),
            "brand_signal:labs"
        );
        assert_eq!(
            classify(&view("builderx", "Builder X", &["Project"]), &keywords).unwrap_err(),
            "non_person_tag:Project"
        );
        assert_eq!(
            classify(
                &view("defiwhale", "Defi Whale", &["Influencer", "DeFi"]),
                &keywords
            )
            .unwrap_err(),
            "brand_signal:defi"
        );
        assert_eq!(
            classify(&view("mediahub", "Media Hub", &["Media"]), &keywords).unwrap_err(),
            "brand_signal:media"
        );
        assert_eq!(
            classify(&view("solo", "Solo", &[]), &keywords).unwrap_err(),
            "untagged_ambiguous"
        );
        assert!(classify(&view("jane", "Jane Doe", &[]), &keywords).is_ok());
        assert_eq!(
            classify(&view("newsdaily", "News Daily", &["Influencer"]), &keywords).unwrap_err(),
            "brand_signal:news"
        );
        let mut ticker = view("pepe", "Pepe", &["Influencer"]);
        ticker.name = Some("$PEPE".into());
        assert_eq!(
            classify(&ticker, &keywords).unwrap_err(),
            "brand_signal:$TICKER"
        );
        let mut org = view("builder", "Sam Builder", &["Influencer"]);
        org.category = Some("Project".into());
        assert_eq!(classify(&org, &keywords).unwrap_err(), "category:Project");
        let mut bio = view("sam", "Sam Builder", &["Influencer"]);
        bio.bio = Some("Official protocol account".into());
        assert_eq!(
            classify(&bio, &keywords).unwrap_err(),
            "brand_signal:protocol"
        );
    }

    #[test]
    fn keyword_file_adds_to_the_default_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keywords.txt");
        fs::write(&path, "syndicate\n").unwrap();
        let keywords = KeywordList::load(Some(&path)).unwrap();
        assert_eq!(
            classify(
                &view("alpha", "Alpha Syndicate", &["Influencer"]),
                &keywords
            )
            .unwrap_err(),
            "brand_signal:syndicate"
        );
    }

    #[test]
    fn exclude_reads_csv_and_txt_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("db.csv");
        let txt = dir.path().join("prev.txt");
        fs::write(&csv, "handle,score\nAlice,10\n").unwrap();
        fs::write(&txt, "@Bob\n").unwrap();
        let excluded = load_exclude(&[csv, txt]).unwrap();
        assert!(excluded.contains("alice"));
        assert!(excluded.contains("bob"));
    }
}
