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
    "airdrop",
    "decoder",
    "forge",
    "montage",
    "sheriff",
    "markets",
    "trades",
    "signals",
    "calls",
    "alpha",
];

const DEFAULT_DENY_HANDLES: &[&str] = &[
    "opensea",
    "boredapegazette",
    "sartoshi_rip",
    "thehugart",
    "meebitshq",
    "golfbrainhq",
    "stockmart_",
    "searchdecoder",
    "metavixensnft",
    "nftartcards",
    "realdropforge",
    "piqmarkets",
    "zentrades01",
    "cryptomontage02",
    "airdrop_sheriff",
    "bored_mic",
    "world_xyz",
];

const BIO_PHRASES: &[&str] = &[
    "news",
    "24/7",
    "updates",
    "official account",
    "we are",
    "our community",
    "project",
    "collection",
];

const ORG_SUFFIXES: &[&str] = &[
    "hq", "nfts", "nft", "markets", "trades", "signals", "calls", "alphas", "alpha", "xyz",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    Review(String),
    Drop(String),
}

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

pub fn load_deny_handles(extra: Option<&Path>) -> Result<HashSet<String>> {
    let mut denied: HashSet<String> = DEFAULT_DENY_HANDLES
        .iter()
        .map(|handle| handle.to_string())
        .collect();
    if let Some(path) = extra {
        let text = fs::read_to_string(path)
            .with_context(|| format!("read deny-handles file {}", path.display()))?;
        for handle in parse_handles_from_text(&text) {
            denied.insert(handle.to_ascii_lowercase());
        }
    }
    Ok(denied)
}

pub fn classify(view: &PersonView, keywords: &KeywordList, denied: &HashSet<String>) -> Verdict {
    if denied.contains(&view.handle.to_ascii_lowercase()) {
        return Verdict::Drop("deny_handle".into());
    }
    if let Some(signal) = hard_org_signal(view) {
        return Verdict::Drop(format!("org_signal:{signal}"));
    }
    if let Some(category) = view
        .category
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !is_person_tag(category) {
            return Verdict::Drop(format!("category:{category}"));
        }
    }
    if let Some(signal) = bio_signal(view) {
        return Verdict::Drop(format!("brand_signal:{signal}"));
    }
    if let Some(signal) = hard_name_signal(view, keywords) {
        return Verdict::Drop(format!("brand_signal:{signal}"));
    }
    if let Some(signal) = soft_person_signal(view, keywords) {
        if tags_exactly_influencer(&view.tags)
            && view.name.as_deref().is_some_and(looks_person_or_pseudonym)
        {
            return Verdict::Review(format!("brand_signal:{signal}"));
        }
        return Verdict::Drop(format!("brand_signal:{signal}"));
    }
    if view.tags.is_empty() {
        if view.name.as_deref().is_some_and(looks_personal) {
            return Verdict::Keep;
        }
        return Verdict::Drop("untagged_ambiguous".into());
    }
    for tag in &view.tags {
        if !is_person_tag(tag) {
            return Verdict::Drop(format!("non_person_tag:{tag}"));
        }
    }
    Verdict::Keep
}

pub fn view_from_hit(hit: &DiscoverHit) -> PersonView {
    PersonView {
        handle: hit.handle.clone(),
        name: hit.name.clone(),
        score: hit.score_value.clone(),
        tags: hit.tags.clone(),
        bio: hit.bio.clone(),
        category: hit.category.clone(),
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
    sibling_csv(out, "dropped_accounts.csv")
}

pub fn review_path(out: Option<&Path>) -> PathBuf {
    sibling_csv(out, "review_accounts.csv")
}

fn sibling_csv(out: Option<&Path>, name: &str) -> PathBuf {
    match out.and_then(|path| path.parent()) {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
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
    words.iter().all(|word| name_word(word))
}

fn looks_person_or_pseudonym(name: &str) -> bool {
    if looks_personal(name) {
        return true;
    }
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|ch| ch.is_alphabetic() || ch == '-' || ch == '\'' || ch == '.' || ch == ' ')
        && trimmed.chars().any(|ch| ch.is_alphabetic())
}

fn name_word(word: &str) -> bool {
    let trimmed = word.trim_matches(|ch| ch == '.' || ch == ',');
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|ch| ch.is_alphabetic() || ch == '-' || ch == '\'')
}

fn tags_exactly_influencer(tags: &[String]) -> bool {
    tags.len() == 1 && tags[0].eq_ignore_ascii_case("Influencer")
}

fn hard_org_signal(view: &PersonView) -> Option<String> {
    let name = view.name.as_deref().unwrap_or("");
    if let Some(suffix) = org_suffix(&view.handle).or_else(|| org_suffix(name)) {
        return Some(suffix);
    }
    let bio = view.bio.as_deref().unwrap_or("").to_ascii_lowercase();
    for phrase in BIO_PHRASES {
        if bio.contains(phrase) {
            return Some((*phrase).to_string());
        }
    }
    None
}

fn org_suffix(text: &str) -> Option<String> {
    let lower = text.trim().to_ascii_lowercase();
    for suffix in [".fm", ".io", ".app", ".eth"] {
        if lower.ends_with(suffix) {
            return Some(suffix.to_string());
        }
    }
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    for suffix in ORG_SUFFIXES {
        if compact.len() > suffix.len() && compact.ends_with(suffix) {
            return Some((*suffix).to_string());
        }
    }
    None
}

const SOFT_KEYWORDS: &[&str] = &["defi", "capital"];

fn bio_signal(view: &PersonView) -> Option<String> {
    let bio = view.bio.as_deref().unwrap_or("");
    if has_ticker(bio) {
        return Some("$TICKER".into());
    }
    None
}

fn hard_name_signal(view: &PersonView, keywords: &KeywordList) -> Option<String> {
    let name = view.name.as_deref().unwrap_or("");
    if has_ticker(name) {
        return Some("$TICKER".into());
    }
    keywords
        .words
        .iter()
        .find(|keyword| {
            !SOFT_KEYWORDS.contains(&keyword.as_str()) && contains_signal(name, keyword)
        })
        .cloned()
}

fn soft_person_signal(view: &PersonView, keywords: &KeywordList) -> Option<String> {
    if has_ticker(&view.handle) {
        return Some("$TICKER".into());
    }
    let name = view.name.as_deref().unwrap_or("");
    for keyword in &keywords.words {
        if contains_signal(&view.handle, keyword) || contains_signal(name, keyword) {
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
        let denied = load_deny_handles(None).unwrap();
        assert_eq!(
            classify(
                &view("alice", "Alice Nguyen", &["Influencer"]),
                &keywords,
                &denied
            ),
            Verdict::Keep
        );
        assert_eq!(
            classify(
                &view("coinlabs", "Coin Labs", &["Project"]),
                &keywords,
                &denied
            ),
            Verdict::Drop("brand_signal:labs".into())
        );
        assert_eq!(
            classify(
                &view("builderx", "Builder X", &["Project"]),
                &keywords,
                &denied
            ),
            Verdict::Drop("non_person_tag:Project".into())
        );
        assert_eq!(
            classify(&view("solo", "Solo", &[]), &keywords, &denied),
            Verdict::Drop("untagged_ambiguous".into())
        );
        assert_eq!(
            classify(&view("jane", "Jane Doe", &[]), &keywords, &denied),
            Verdict::Keep
        );
        assert_eq!(
            classify(
                &view("newsdaily", "News Daily", &["Influencer"]),
                &keywords,
                &denied
            ),
            Verdict::Drop("brand_signal:news".into())
        );
    }

    #[test]
    fn missed_org_examples_are_dropped_and_personal_handles_go_to_review() {
        let keywords = KeywordList::load(None).unwrap();
        let denied = load_deny_handles(None).unwrap();
        let heuristic_drops = [
            ("MeebitsHQ", "Meebits"),
            ("GolfBrainHQ", "GolfBrain"),
            ("SearchDecoder", "SearchDecoder"),
            ("MetaVixensNFT", "MetaVixens"),
            ("nftartcards", "cards.eth"),
            ("RealDropForge", "DropForge"),
            ("PiQMarkets", "PiQ Markets"),
            ("ZenTrades01", "Zen Trades"),
            ("cryptomontage02", "CryptoMontage"),
            ("Airdrop_Sheriff", "Airdrop Sheriff"),
            ("bored_mic", "Bored.fm"),
            ("world_xyz", "world"),
        ];
        let empty = HashSet::new();
        for (handle, name) in heuristic_drops {
            let verdict = classify(&view(handle, name, &["Influencer"]), &keywords, &empty);
            assert!(
                matches!(verdict, Verdict::Drop(_)),
                "{handle} {name} => {verdict:?}"
            );
        }
        for handle in [
            "opensea",
            "BoredApeGazette",
            "sartoshi_rip",
            "theHUGart",
            "stockmart_",
        ] {
            assert_eq!(
                classify(
                    &view(handle, "Alex Person", &["Influencer"]),
                    &keywords,
                    &denied
                ),
                Verdict::Drop("deny_handle".into()),
                "{handle}"
            );
        }
        let mut news = view("crypto_bitlord7", "Crypto Bitlord", &["Influencer"]);
        news.bio = Some("24/7 crypto news feed".into());
        assert!(matches!(
            classify(&news, &keywords, &empty),
            Verdict::Drop(_)
        ));
        let mut gorilla = view("CryptoGorilla", "Crypto Gorilla", &["Influencer"]);
        gorilla.bio = Some("crypto news feed".into());
        assert!(matches!(
            classify(&gorilla, &keywords, &empty),
            Verdict::Drop(_)
        ));
        let mut updates = view("iiam_Akshay", "Akshay", &["Influencer"]);
        updates.bio = Some("news update feed".into());
        assert!(matches!(
            classify(&updates, &keywords, &empty),
            Verdict::Drop(_)
        ));
        assert!(matches!(
            classify(
                &view("HeinrichDefi", "HEINRICH", &["Influencer"]),
                &keywords,
                &denied
            ),
            Verdict::Review(_)
        ));
        assert!(matches!(
            classify(
                &view("Mrcapitalv", "mr. V", &["Influencer"]),
                &keywords,
                &denied
            ),
            Verdict::Review(_)
        ));
        assert!(matches!(
            classify(
                &view("EthDeFiance", "DeFiance", &["Influencer"]),
                &keywords,
                &denied
            ),
            Verdict::Review(_)
        ));
    }

    #[test]
    fn keyword_file_adds_to_the_default_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keywords.txt");
        fs::write(&path, "syndicate\n").unwrap();
        let keywords = KeywordList::load(Some(&path)).unwrap();
        assert_eq!(
            classify(
                &view("quietone", "Quiet Syndicate", &["Influencer"]),
                &keywords,
                &load_deny_handles(None).unwrap()
            ),
            Verdict::Drop("brand_signal:syndicate".into())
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
