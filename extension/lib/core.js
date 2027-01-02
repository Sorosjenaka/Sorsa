(function (root, factory) {
  const api = factory();
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else {
    root.SorsaLensCore = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : self, function () {
  const API_BASE = "https://api.sorsa.io/v1/accounts";
  const PROFILE_BASE = "https://app.sorsa.io/profile/";
  const MAX_AGE_MS = 24 * 60 * 60 * 1000;
  const PROVISIONAL_TTL_MS = 5 * 60 * 1000;
  const SUGGEST_CAP = 10;
  const HANDLE_RE = /^[A-Za-z0-9_]{1,15}$/;
  const RESERVED = new Set([
    "home",
    "explore",
    "notifications",
    "messages",
    "bookmarks",
    "lists",
    "settings",
    "search",
    "compose",
    "login",
    "signup",
    "i",
    "intent",
    "tos",
    "privacy",
    "share",
    "hashtag",
  ]);

  const TIERS = [
    { id: "unknown", label: "Unknown", min: 0, max: 99, color: "#6b7280" },
    { id: "noted", label: "Noted", min: 100, max: 499, color: "#2563eb" },
    { id: "credible", label: "Credible", min: 500, max: 999, color: "#059669" },
    { id: "significant", label: "Significant", min: 1000, max: 1999, color: "#d97706" },
    { id: "supreme", label: "Supreme", min: 2000, max: Infinity, color: "#7c3aed" },
  ];

  function normalizeHandle(value) {
    if (typeof value !== "string") return null;
    let candidate = value.trim();
    if (!candidate) return null;
    try {
      if (/^https?:\/\//i.test(candidate)) {
        const url = new URL(candidate);
        if (!/^(www\.)?(x|twitter)\.com$/i.test(url.hostname)) return null;
        candidate = url.pathname.split("/").filter(Boolean)[0] || "";
      }
    } catch {
      return null;
    }
    candidate = candidate.replace(/^@+/, "").split(/[/?#\s]/)[0].trim();
    if (!HANDLE_RE.test(candidate)) return null;
    if (RESERVED.has(candidate.toLowerCase())) return null;
    return candidate;
  }

  function handleKey(value) {
    const handle = normalizeHandle(value);
    return handle ? handle.toLowerCase() : null;
  }

  function nextUtcMidnightMs(fromMs) {
    const date = new Date(fromMs);
    return Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate() + 1, 0, 0, 0, 0);
  }

  function cacheExpiryMs(fetchedAtMs) {
    const fetched = Number(fetchedAtMs);
    if (!Number.isFinite(fetched)) return 0;
    return Math.min(nextUtcMidnightMs(fetched), fetched + MAX_AGE_MS);
  }

  function isCacheFresh(entry, nowMs) {
    if (!entry || typeof entry !== "object") return false;
    const fetchedAt = Number(entry.fetchedAt);
    const now = Number(nowMs);
    if (!Number.isFinite(fetchedAt) || !Number.isFinite(now)) return false;
    if (now < fetchedAt) return false;
    if (now - fetchedAt >= MAX_AGE_MS) return false;
    return now < cacheExpiryMs(fetchedAt);
  }

  function utcDayKey(ms) {
    const value = Number.isFinite(ms) ? ms : Date.now();
    return new Date(value).toISOString().slice(0, 10);
  }

  function dataDateDayKey(value) {
    if (typeof value !== "string") return null;
    const match = value.trim().match(/^(\d{4}-\d{2}-\d{2})(?:$|[T\s])/);
    if (!match) return null;
    const day = match[1];
    const parsed = Date.parse(day + "T00:00:00Z");
    if (!Number.isFinite(parsed)) return null;
    if (new Date(parsed).toISOString().slice(0, 10) !== day) return null;
    return day;
  }

  function isDataDateCurrent(dataDate, nowMs) {
    const day = dataDateDayKey(dataDate);
    if (!day) return false;
    return day === utcDayKey(nowMs);
  }

  function cacheEntryState(entry, nowMs, ttlMs) {
    if (!entry || typeof entry !== "object") return "missing";
    const payload = entry.payload;
    if (!payload || typeof payload !== "object") return "missing";
    const fetchedAt = Number(entry.fetchedAt);
    const now = Number(nowMs);
    if (!Number.isFinite(fetchedAt) || !Number.isFinite(now)) return "missing";
    if (now < fetchedAt) return "missing";
    const ttl = Number.isFinite(ttlMs) && ttlMs >= 0 ? ttlMs : PROVISIONAL_TTL_MS;
    const dataDay = dataDateDayKey(payload.data_date);
    if (dataDay) {
      if (dataDay === utcDayKey(now)) {
        return isCacheFresh(entry, now) ? "fresh" : "expired";
      }
      return now - fetchedAt < ttl ? "fresh" : "stale";
    }
    if (payload.status === "no_profile" || payload.status === "no_score") {
      return now - fetchedAt < ttl ? "fresh" : "stale";
    }
    return isCacheFresh(entry, now) ? "fresh" : "expired";
  }

  function tierForScore(score) {
    if (score === null || score === undefined || score === "") {
      return { id: "none", label: "No score", min: null, max: null, color: "#9ca3af" };
    }
    const value = Number(score);
    if (!Number.isFinite(value) || value < 0) {
      return { id: "none", label: "No score", min: null, max: null, color: "#9ca3af" };
    }
    if (value < 100) return { ...TIERS[0] };
    if (value < 500) return { ...TIERS[1] };
    if (value < 1000) return { ...TIERS[2] };
    if (value < 2000) return { ...TIERS[3] };
    return { ...TIERS[4] };
  }

  function exactSuggestMatch(payload, handle) {
    const wanted = handleKey(handle);
    if (!wanted) return null;
    const accounts = payload && Array.isArray(payload.accounts) ? payload.accounts : [];
    let placeholder = null;
    for (const account of accounts) {
      if (!account || typeof account !== "object") continue;
      if (typeof account.screen_name !== "string") continue;
      if (account.screen_name.toLowerCase() !== wanted) continue;
      if (account.twitter_account === true || !account.id) {
        if (!placeholder) placeholder = { placeholder: true, account };
        continue;
      }
      return { placeholder: false, account };
    }
    return placeholder;
  }

  function shouldFallbackToSearch(payload, handle) {
    if (payload && Array.isArray(payload.accounts) && payload.accounts.length >= SUGGEST_CAP) {
      return true;
    }
    const key = handle ? handleKey(handle) : null;
    return Boolean(key && key.length <= 2);
  }

  function exactSearchMatch(payload, handle) {
    const wanted = handleKey(handle);
    if (!wanted || !payload || typeof payload !== "object") return null;
    if (typeof payload.screen_name !== "string") return null;
    if (payload.screen_name.toLowerCase() !== wanted) return null;
    if (payload.twitter_account === true) return null;
    return { placeholder: false, account: payload };
  }

  function asNumberOrNull(value) {
    if (value === null || value === undefined || value === "") return null;
    const number = Number(value);
    return Number.isFinite(number) ? number : null;
  }

  function asStringOrNull(value) {
    return typeof value === "string" && value.length ? value : null;
  }

  function asTags(value) {
    if (!Array.isArray(value)) return [];
    return value.filter((tag) => typeof tag === "string" && tag.length);
  }

  function latestHistory(payload) {
    const histories = payload && Array.isArray(payload.histories) ? payload.histories : [];
    return histories.length ? histories[0] : null;
  }

  function dataDateFromHistory(payload) {
    const latest = latestHistory(payload);
    return latest && typeof latest.date === "string" ? latest.date : null;
  }

  function buildLookupResult(handle, suggestPayload, accountPayload, historyPayload, extras) {
    const requested = normalizeHandle(handle) || String(handle || "");
    const suggestMatch = exactSuggestMatch(suggestPayload, requested);
    const searchMatch = exactSearchMatch(accountPayload, requested);
    const match = suggestMatch && !suggestMatch.placeholder ? suggestMatch : searchMatch || suggestMatch;
    const base = {
      handle: requested,
      status: "ok",
      id: null,
      screen_name: null,
      name: null,
      category: null,
      tags: [],
      score_value: null,
      score_delta: null,
      followers: null,
      friends: null,
      tweets: null,
      register_date: null,
      data_date: null,
      tier: null,
      profile_url: requested ? PROFILE_BASE + requested : null,
    };
    if (extras && extras.error) {
      return { ...base, status: extras.status || "error", error: extras.error };
    }
    if (!match) {
      return { ...base, status: "no_profile" };
    }
    if (match.placeholder) {
      return {
        ...base,
        status: "no_profile",
        screen_name: asStringOrNull(match.account.screen_name),
        name: asStringOrNull(match.account.name),
      };
    }
    const account = accountPayload && typeof accountPayload === "object" ? accountPayload : {};
    const history = historyPayload && typeof historyPayload === "object" ? historyPayload : {};
    const latest = latestHistory(history);
    const score = asNumberOrNull(account.score_value);
    const delta =
      asNumberOrNull(account.score_delta) !== null
        ? asNumberOrNull(account.score_delta)
        : latest
          ? asNumberOrNull(latest.score_delta)
          : null;
    const screen = asStringOrNull(account.screen_name) || asStringOrNull(match.account.screen_name);
    return {
      ...base,
      status: score === null ? "no_score" : "ok",
      id: asStringOrNull(account.id) || asStringOrNull(match.account.id),
      screen_name: screen,
      name: asStringOrNull(account.name) || asStringOrNull(match.account.name),
      category: asStringOrNull(account.category),
      tags: asTags(account.tags),
      score_value: score,
      score_delta: delta,
      followers: asNumberOrNull(account.followers),
      friends: asNumberOrNull(account.friends),
      tweets: asNumberOrNull(account.tweets),
      register_date: asNumberOrNull(account.register_date),
      data_date: dataDateFromHistory(history),
      tier: score === null ? null : tierForScore(score).label,
      profile_url: screen ? PROFILE_BASE + screen : base.profile_url,
    };
  }

  function discoverFromHistories(payload) {
    const found = new Map();
    const add = (item, source, date) => {
      if (!item || typeof item !== "object") return;
      const raw = typeof item.screen_name === "string" ? item.screen_name : "";
      const handle = normalizeHandle(raw);
      if (!handle) return;
      const key = handle.toLowerCase();
      if (found.has(key)) return;
      found.set(key, {
        handle,
        screen_name: raw.replace(/^@/, ""),
        name: asStringOrNull(item.name),
        score_value: asNumberOrNull(item.score_value),
        followers_value: asNumberOrNull(item.followers_value),
        tags: asTags(item.tags),
        source,
        seen_date: date || null,
      });
    };

    const followers = payload && Array.isArray(payload.followers) ? payload.followers : [];
    for (const day of followers) {
      const date = day && day.date != null ? day.date : null;
      const list = day && Array.isArray(day.followers) ? day.followers : [];
      for (const item of list) add(item, "recent_follower", date);
    }

    const feeds = payload && Array.isArray(payload.feeds) ? payload.feeds : [];
    for (const feed of feeds) {
      const date = feed && typeof feed.date === "string" ? feed.date : null;
      for (const item of feed && Array.isArray(feed.follows) ? feed.follows : []) {
        add(item, "feed_follow", date);
      }
      for (const item of feed && Array.isArray(feed.unfollows) ? feed.unfollows : []) {
        add(item, "feed_unfollow", date);
      }
    }
    return [...found.values()];
  }

  function parseHandleLine(line) {
    if (typeof line !== "string") return null;
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) return null;
    const csvFirst = trimmed.split(",")[0].trim().replace(/^"|"$/g, "");
    const fromCsv = normalizeHandle(csvFirst);
    if (fromCsv) return fromCsv;
    const numbered = trimmed.match(/^(?:\d+[\).\]]\s*)?@?([A-Za-z0-9_]{1,15})\b/);
    if (numbered) return normalizeHandle(numbered[1]);
    const at = trimmed.match(/@([A-Za-z0-9_]{1,15})\b/);
    if (at) return normalizeHandle(at[1]);
    return normalizeHandle(trimmed);
  }

  function formatScore(score) {
    if (score === null || score === undefined) return "";
    const value = Number(score);
    if (!Number.isFinite(value)) return "";
    return String(Math.round(value));
  }

  function badgeLabel(result, settings) {
    const options = settings || {};
    if (!result || result.status === "no_profile") return "no Sorsa";
    if (result.status === "rate_limited") return "Sorsa limit";
    if (result.status === "error") return "Sorsa ?";
    const parts = [];
    const score = formatScore(result.score_value);
    parts.push(score || "no score");
    if (options.showDelta !== false && result.score_delta !== null && result.score_delta !== undefined) {
      const delta = formatDelta(result.score_delta);
      if (delta) parts.push(delta);
    }
    if (options.showTags !== false && result.tags && result.tags.length) {
      parts.push(result.tags.slice(0, 2).join(" · "));
    }
    return parts.join(" ");
  }

  function formatDelta(delta) {
    if (delta === null || delta === undefined) return "";
    const value = Number(delta);
    if (!Number.isFinite(value) || value === 0) return value === 0 ? "0" : "";
    const rounded = Math.abs(value) >= 10 ? value.toFixed(0) : value.toFixed(1);
    return (value > 0 ? "+" : "") + rounded;
  }

  return {
    API_BASE,
    PROFILE_BASE,
    MAX_AGE_MS,
    PROVISIONAL_TTL_MS,
    SUGGEST_CAP,
    TIERS,
    normalizeHandle,
    handleKey,
    nextUtcMidnightMs,
    cacheExpiryMs,
    isCacheFresh,
    utcDayKey,
    dataDateDayKey,
    isDataDateCurrent,
    cacheEntryState,
    tierForScore,
    exactSuggestMatch,
    shouldFallbackToSearch,
    exactSearchMatch,
    latestHistory,
    dataDateFromHistory,
    buildLookupResult,
    discoverFromHistories,
    parseHandleLine,
    formatScore,
    formatDelta,
    badgeLabel,
  };
});
