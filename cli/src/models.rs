use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LookupRecord {
    pub handle: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub score_value: Option<Value>,
    pub score_delta: Option<Value>,
    pub followers: Option<Value>,
    pub friends: Option<Value>,
    pub tweets: Option<Value>,
    pub register_date: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
}

impl LookupRecord {
    pub fn empty(handle: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
            status: status.into(),
            id: None,
            screen_name: None,
            name: None,
            category: None,
            description: None,
            tags: Vec::new(),
            score_value: None,
            score_delta: None,
            followers: None,
            friends: None,
            tweets: None,
            register_date: None,
            data_date: None,
            score_date: None,
            age_days: None,
            score_source: None,
            fresh: None,
            stale_reason: None,
            tier: None,
            profile_url: None,
            error: None,
            rank: None,
        }
    }

    pub fn score_f64(&self) -> Option<f64> {
        self.score_value.as_ref().and_then(Value::as_f64)
    }

    pub fn has_influencer_tag(&self) -> bool {
        self.tags
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case("Influencer"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverHit {
    pub handle: String,
    pub screen_name: String,
    pub name: Option<String>,
    pub score_value: Option<Value>,
    pub followers_value: Option<Value>,
    pub tags: Vec<String>,
    pub source: String,
    pub seen_date: Option<Value>,
    #[serde(default, skip_serializing)]
    pub bio: Option<String>,
    #[serde(default, skip_serializing)]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateDrop {
    pub handle: String,
    pub kept_source: String,
    pub dropped_source: String,
    pub kept_score_date: Option<String>,
    pub dropped_score_date: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub fetched_at: String,
    pub data_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub accounts: Vec<LookupRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotStatus {
    pub status: String,
    pub reason: String,
    pub attempted_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempted_data_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incomplete_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_fresh: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_429: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_requests_today: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub served: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiffReport {
    pub gained_influencer: Vec<String>,
    pub lost_influencer: Vec<String>,
    pub newly_scored: Vec<String>,
    pub rose_tier: Vec<TierChange>,
    pub fell_tier: Vec<TierChange>,
    pub disappeared: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierChange {
    pub handle: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub old_score: Option<Value>,
    pub new_score: Option<Value>,
}

pub fn json_number(value: &Value) -> Option<Value> {
    if value.is_number() {
        Some(value.clone())
    } else {
        None
    }
}

pub fn json_string(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string())
}

pub fn json_tags(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}
