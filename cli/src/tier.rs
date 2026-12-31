use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Unknown,
    Noted,
    Credible,
    Significant,
    Supreme,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Unknown => "Unknown",
            Tier::Noted => "Noted",
            Tier::Credible => "Credible",
            Tier::Significant => "Significant",
            Tier::Supreme => "Supreme",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Tier::Unknown => 0,
            Tier::Noted => 1,
            Tier::Credible => 2,
            Tier::Significant => 3,
            Tier::Supreme => 4,
        }
    }
}

/// Map a raw Sorsa score to a tier. Boundaries use the raw value, not a rounded display.
pub fn tier_for_score(score: f64) -> Option<Tier> {
    if !score.is_finite() || score < 0.0 {
        return None;
    }
    Some(if score < 100.0 {
        Tier::Unknown
    } else if score < 500.0 {
        Tier::Noted
    } else if score < 1000.0 {
        Tier::Credible
    } else if score < 2000.0 {
        Tier::Significant
    } else {
        Tier::Supreme
    })
}

pub fn tier_label(score: Option<f64>) -> Option<String> {
    score
        .and_then(tier_for_score)
        .map(|tier| tier.as_str().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tier_boundaries() {
        assert_eq!(tier_for_score(0.0), Some(Tier::Unknown));
        assert_eq!(tier_for_score(99.0), Some(Tier::Unknown));
        assert_eq!(tier_for_score(99.9), Some(Tier::Unknown));
        assert_eq!(tier_for_score(100.0), Some(Tier::Noted));
        assert_eq!(tier_for_score(499.9), Some(Tier::Noted));
        assert_eq!(tier_for_score(500.0), Some(Tier::Credible));
        assert_eq!(tier_for_score(999.0), Some(Tier::Credible));
        assert_eq!(tier_for_score(1000.0), Some(Tier::Significant));
        assert_eq!(tier_for_score(1999.9), Some(Tier::Significant));
        assert_eq!(tier_for_score(2000.0), Some(Tier::Supreme));
        assert_eq!(tier_for_score(5230.5547), Some(Tier::Supreme));
        assert_eq!(tier_for_score(-1.0), None);
    }
}
