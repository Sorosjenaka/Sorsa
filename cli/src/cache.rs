/// Absolute maximum cache age: 24 hours.
pub const MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// Next 00:00 UTC strictly after `from_ms`.
pub fn next_utc_midnight_ms(from_ms: i64) -> i64 {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let day_start = from_ms.div_euclid(DAY_MS) * DAY_MS;
    day_start + DAY_MS
}

/// Cache expires at the next daily Sorsa update (00:00 UTC), capped at 24h.
pub fn cache_expiry_ms(fetched_at_ms: i64) -> i64 {
    next_utc_midnight_ms(fetched_at_ms).min(fetched_at_ms + MAX_AGE_MS)
}

pub fn is_cache_fresh(fetched_at_ms: i64, now_ms: i64) -> bool {
    if now_ms < fetched_at_ms {
        return false;
    }
    if now_ms - fetched_at_ms >= MAX_AGE_MS {
        return false;
    }
    now_ms < cache_expiry_ms(fetched_at_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_at_next_utc_midnight() {
        // 2026-12-31 23:00:00 UTC
        let fetched = 1_798_758_000_000; // placeholder replaced below
        let midnight = next_utc_midnight_ms(fetched);
        assert_eq!(midnight - fetched, 3_600_000);
        assert!(is_cache_fresh(fetched, fetched + 3_599_000));
        assert!(!is_cache_fresh(fetched, midnight));
    }

    #[test]
    fn respects_absolute_24h_cap() {
        // A fetch at 00:00 UTC stays fresh for almost 24h, then hits the absolute cap.
        let midnight = 1_798_675_200_000; // 2026-12-31 00:00:00 UTC
        assert_eq!(cache_expiry_ms(midnight), midnight + MAX_AGE_MS);
        assert!(is_cache_fresh(midnight, midnight + MAX_AGE_MS - 1));
        assert!(!is_cache_fresh(midnight, midnight + MAX_AGE_MS));
    }

    #[test]
    fn stale_after_clock_goes_backwards() {
        assert!(!is_cache_fresh(1000, 999));
    }
}
