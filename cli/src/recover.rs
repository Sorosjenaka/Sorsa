use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathRecovery {
    pub path_in_use: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyless_blocked_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyless_next_probe_at: Option<String>,
    #[serde(default)]
    pub keyless_probe_wait_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_limited_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_next_probe_at: Option<String>,
    #[serde(default)]
    pub account_probe_wait_secs: u64,
    #[serde(default)]
    pub keyless_requests_today: u64,
    #[serde(default)]
    pub account_requests_today: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests_day: Option<String>,
}

impl Default for PathRecovery {
    fn default() -> Self {
        Self {
            path_in_use: "keyless".into(),
            keyless_blocked_since: None,
            keyless_next_probe_at: None,
            keyless_probe_wait_secs: 0,
            account_limited_since: None,
            account_next_probe_at: None,
            account_probe_wait_secs: 0,
            keyless_requests_today: 0,
            account_requests_today: 0,
            requests_day: None,
        }
    }
}

impl PathRecovery {
    pub fn keyless_blocked(&self, _now: DateTime<Utc>) -> bool {
        self.keyless_blocked_since.is_some()
    }

    pub fn account_blocked(&self, _now: DateTime<Utc>) -> bool {
        self.account_limited_since.is_some()
    }

    pub fn keyless_probe_due(&self, now: DateTime<Utc>) -> bool {
        self.keyless_blocked(now)
            && self
                .keyless_next_probe_at
                .as_deref()
                .and_then(parse_time)
                .map(|when| when <= now)
                .unwrap_or(true)
    }

    pub fn account_probe_due(&self, now: DateTime<Utc>) -> bool {
        self.account_blocked(now)
            && self
                .account_next_probe_at
                .as_deref()
                .and_then(parse_time)
                .map(|when| when <= now)
                .unwrap_or(true)
    }

    pub fn mark_keyless_limited(&mut self, now: DateTime<Utc>, start_secs: u64, cap_secs: u64) {
        if self.keyless_blocked_since.is_none() {
            self.keyless_blocked_since = Some(now.to_rfc3339());
            self.keyless_probe_wait_secs = start_secs;
        } else {
            self.keyless_probe_wait_secs = self
                .keyless_probe_wait_secs
                .saturating_mul(2)
                .max(start_secs)
                .min(cap_secs.max(start_secs));
        }
        self.keyless_next_probe_at =
            Some((now + Duration::seconds(self.keyless_probe_wait_secs as i64)).to_rfc3339());
        if self.path_in_use == "keyless" {
            self.path_in_use = "waiting".into();
        }
    }

    pub fn mark_account_limited(&mut self, now: DateTime<Utc>, start_secs: u64, cap_secs: u64) {
        if self.account_limited_since.is_none() {
            self.account_limited_since = Some(now.to_rfc3339());
            self.account_probe_wait_secs = start_secs;
        } else {
            self.account_probe_wait_secs = self
                .account_probe_wait_secs
                .saturating_mul(2)
                .max(start_secs)
                .min(cap_secs.max(start_secs));
        }
        self.account_next_probe_at =
            Some((now + Duration::seconds(self.account_probe_wait_secs as i64)).to_rfc3339());
        if self.path_in_use == "account" {
            self.path_in_use = "waiting".into();
        }
    }

    pub fn clear_keyless(&mut self) {
        self.keyless_blocked_since = None;
        self.keyless_next_probe_at = None;
        self.keyless_probe_wait_secs = 0;
        self.path_in_use = "keyless".into();
    }

    pub fn clear_account(&mut self) {
        self.account_limited_since = None;
        self.account_next_probe_at = None;
        self.account_probe_wait_secs = 0;
    }

    pub fn next_probe_at(&self) -> Option<DateTime<Utc>> {
        let keyless = self.keyless_next_probe_at.as_deref().and_then(parse_time);
        let account = self.account_next_probe_at.as_deref().and_then(parse_time);
        match (keyless, account) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (Some(left), None) => Some(left),
            (None, Some(right)) => Some(right),
            (None, None) => None,
        }
    }

    pub fn countdown_secs(&self, next: Option<&str>, now: DateTime<Utc>) -> Option<i64> {
        let when = next.and_then(parse_time)?;
        Some((when - now).num_seconds().max(0))
    }
}

pub fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|stamp| stamp.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyless_probe_starts_at_configured_wait_then_doubles() {
        let now = Utc::now();
        let mut state = PathRecovery::default();
        state.mark_keyless_limited(now, 1800, 3600);
        assert_eq!(state.keyless_probe_wait_secs, 1800);
        assert!(state.keyless_blocked(now));
        state.mark_keyless_limited(now, 1800, 3600);
        assert_eq!(state.keyless_probe_wait_secs, 3600);
        state.clear_keyless();
        assert!(!state.keyless_blocked(now));
        assert_eq!(state.path_in_use, "keyless");
    }
}
