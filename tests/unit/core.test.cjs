const test = require("node:test");
const assert = require("node:assert/strict");
const core = require("../../extension/lib/core.js");
const selectors = require("../../extension/lib/selectors.js");

test("parseHandleLine reads export rows", () => {
  assert.equal(
    core.parseHandleLine("1. @roham | Score 2704 | X: https://x.com/roham | Sorsa: https://app.sorsa.io/profile/roham"),
    "roham",
  );
  assert.equal(core.parseHandleLine("@VitalikButerin"), "VitalikButerin");
  assert.equal(core.parseHandleLine("alice,mentioned @bob"), "alice");
  assert.equal(core.normalizeHandle("home"), null);
});

test("exact suggest match is case-insensitive and skips placeholders", () => {
  const payload = {
    accounts: [
      { id: "1", screen_name: "VitaliksCannon", twitter_account: false },
      { id: "2", screen_name: "VitalikButerin", twitter_account: false },
    ],
  };
  const match = core.exactSuggestMatch(payload, "vitalikbuterin");
  assert.equal(match.placeholder, false);
  assert.equal(match.account.id, "2");

  const placeholder = core.exactSuggestMatch(
    { accounts: [{ id: "x", screen_name: "ghost", twitter_account: true }] },
    "ghost",
  );
  assert.equal(placeholder.placeholder, true);
  assert.equal(core.exactSuggestMatch({ accounts: payload.accounts }, "elonmusk"), null);

  const skipped = core.exactSuggestMatch(
    {
      accounts: [
        { id: "skip-me" },
        { id: "2", screen_name: "Alice", twitter_account: false },
      ],
    },
    "alice",
  );
  assert.equal(skipped.placeholder, false);
  assert.equal(skipped.account.id, "2");

  const realOverPlaceholder = core.exactSuggestMatch(
    {
      accounts: [
        { id: "ph", screen_name: "alice", twitter_account: true },
        { id: "real", screen_name: "Alice", twitter_account: false },
      ],
    },
    "alice",
  );
  assert.equal(realOverPlaceholder.placeholder, false);
  assert.equal(realOverPlaceholder.account.id, "real");
});

test("search fallback handles truncated suggest results without inventing profiles", () => {
  const truncatedSuggest = {
    accounts: Array.from({ length: 10 }, (_, idx) => ({
      id: String(idx + 1),
      screen_name: `zack_other_${idx + 1}`,
      twitter_account: false,
    })),
  };
  const partialSuggest = {
    accounts: [
      { id: "1", screen_name: "ZzmanZack", twitter_account: false },
      { id: "2", screen_name: "zack_zeus1", twitter_account: false },
    ],
  };
  assert.equal(core.exactSuggestMatch(truncatedSuggest, "zack"), null);
  assert.equal(core.shouldFallbackToSearch(truncatedSuggest, "zack"), true);
  assert.equal(core.shouldFallbackToSearch(partialSuggest, "zack"), false);
  assert.equal(core.shouldFallbackToSearch({ accounts: [] }, "nobody_here"), false);
  assert.equal(core.shouldFallbackToSearch({ accounts: [] }, "x"), true);
  assert.equal(core.shouldFallbackToSearch({ accounts: [] }, "yo"), true);

  const searchPayload = {
    id: "913690f3",
    screen_name: "zack",
    name: "Zack Rosen",
    score_value: 423.63074,
    score_delta: 0.23,
    tags: ["Influencer"],
    followers: 4748,
  };
  assert.equal(core.exactSearchMatch(searchPayload, "ZACK").account.id, "913690f3");
  assert.equal(core.exactSearchMatch(searchPayload, "other"), null);
  assert.equal(core.exactSearchMatch({ ...searchPayload, twitter_account: true }, "zack"), null);

  const built = core.buildLookupResult(
    "zack",
    truncatedSuggest,
    searchPayload,
    { histories: [{ date: "2026-12-31T00:00:00Z", score_delta: 0.23 }] },
  );
  assert.equal(built.status, "ok");
  assert.equal(built.id, "913690f3");
  assert.equal(built.score_value, 423.63074);
  assert.equal(built.tier, "Noted");
  assert.equal(built.data_date, "2026-12-31T00:00:00Z");

  const missing = core.buildLookupResult("zack", truncatedSuggest, null, null);
  assert.equal(missing.status, "no_profile");
});

test("tier mapping uses raw score boundaries", () => {
  assert.equal(core.tierForScore(0).label, "Unknown");
  assert.equal(core.tierForScore(99.9).label, "Unknown");
  assert.equal(core.tierForScore(100).label, "Noted");
  assert.equal(core.tierForScore(499).label, "Noted");
  assert.equal(core.tierForScore(500).label, "Credible");
  assert.equal(core.tierForScore(999).label, "Credible");
  assert.equal(core.tierForScore(1000).label, "Significant");
  assert.equal(core.tierForScore(1999).label, "Significant");
  assert.equal(core.tierForScore(2000).label, "Supreme");
});

test("data_date parsing and current-day checks use the UTC day", () => {
  const now = Date.UTC(2027, 0, 2, 7, 40, 0);
  assert.equal(core.utcDayKey(now), "2027-01-02");
  assert.equal(core.dataDateDayKey("2027-01-02T00:00:00Z"), "2027-01-02");
  assert.equal(core.dataDateDayKey("2027-01-02"), "2027-01-02");
  assert.equal(core.dataDateDayKey(" 2027-01-02 00:00:00 "), "2027-01-02");
  assert.equal(core.dataDateDayKey("2027-01-01T23:59:59Z"), "2027-01-01");
  assert.equal(core.dataDateDayKey("2027-02-30T00:00:00Z"), null);
  assert.equal(core.dataDateDayKey("not-a-date"), null);
  assert.equal(core.dataDateDayKey(""), null);
  assert.equal(core.dataDateDayKey(null), null);
  assert.equal(core.dataDateDayKey(20270102), null);

  assert.equal(core.isDataDateCurrent("2027-01-02T00:00:00Z", now), true);
  assert.equal(core.isDataDateCurrent("2027-01-02", now), true);
  assert.equal(core.isDataDateCurrent("2027-01-01T00:00:00Z", now), false);
  assert.equal(core.isDataDateCurrent("2027-01-03T00:00:00Z", now), false);
  assert.equal(core.isDataDateCurrent("bad", now), false);
  assert.equal(core.isDataDateCurrent(null, now), false);
});

test("cacheEntryState separates current data_date freshness from provisional last-good", () => {
  const now = Date.UTC(2027, 0, 2, 7, 40, 0);
  const ttl = core.PROVISIONAL_TTL_MS;
  const okToday = { status: "ok", score_value: 140, data_date: "2027-01-02T00:00:00Z" };
  const okYesterday = { status: "ok", score_value: 74, data_date: "2027-01-01T00:00:00Z" };

  assert.equal(core.cacheEntryState(null, now, ttl), "missing");
  assert.equal(core.cacheEntryState({ fetchedAt: now }, now, ttl), "missing");
  assert.equal(core.cacheEntryState({ fetchedAt: "nope", payload: okToday }, now, ttl), "missing");
  assert.equal(core.cacheEntryState({ fetchedAt: now + 1, payload: okToday }, now, ttl), "missing");

  // Current data_date uses normal cache expiry (same UTC day and under MAX_AGE).
  assert.equal(core.cacheEntryState({ fetchedAt: now - 1000, payload: okToday }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - core.MAX_AGE_MS, payload: okToday }, now, ttl), "expired");
  const todayStart = Date.UTC(2027, 0, 2, 0, 0, 0);
  assert.equal(core.cacheEntryState({ fetchedAt: todayStart, payload: okToday }, now, ttl), "fresh");
  // A full day later okToday's data_date is yesterday, so the entry is stale last-good, not expired.
  assert.equal(
    core.cacheEntryState({ fetchedAt: todayStart, payload: okToday }, todayStart + core.MAX_AGE_MS, ttl),
    "stale",
  );
  // Crossing UTC midnight expires a current-day payload.
  assert.equal(
    core.cacheEntryState(
      { fetchedAt: Date.UTC(2027, 0, 1, 23, 55, 0), payload: { status: "ok", data_date: "2027-01-01T00:00:00Z" } },
      Date.UTC(2027, 0, 2, 0, 0, 1),
      ttl,
    ),
    "stale",
  );

  // Previous-day data stays provisional only for the short TTL, then stale indefinitely.
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl + 1, payload: okYesterday }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl, payload: okYesterday }, now, ttl), "stale");
  assert.equal(core.cacheEntryState({ fetchedAt: now - 3 * 60 * 60 * 1000, payload: okYesterday }, now, ttl), "stale");
  assert.equal(core.cacheEntryState({ fetchedAt: now - 50, payload: okYesterday }, now, 100), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - 100, payload: okYesterday }, now, 100), "stale");

  // no_profile/no_score without data_date are provisional for the TTL, then stale.
  const noProfile = { status: "no_profile", score_value: null };
  const noScore = { status: "no_score", score_value: null };
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl + 1, payload: noProfile }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl, payload: noProfile }, now, ttl), "stale");
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl + 1, payload: noScore }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl, payload: noScore }, now, ttl), "stale");

  // Payloads without data_date and without a provisional status fall back to the normal cache window.
  const plainOk = { status: "ok", score_value: 140 };
  assert.equal(core.cacheEntryState({ fetchedAt: now - 1000, payload: plainOk }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - core.MAX_AGE_MS, payload: plainOk }, now, ttl), "expired");
  // An invalid/future data_date cannot count as current.
  const badDate = { status: "ok", score_value: 140, data_date: "2027-01-03T00:00:00Z" };
  assert.equal(core.cacheEntryState({ fetchedAt: now - 1000, payload: badDate }, now, ttl), "fresh");
  assert.equal(core.cacheEntryState({ fetchedAt: now - ttl, payload: badDate }, now, ttl), "stale");
});

test("badge labels show a clear no score placeholder instead of a dash", () => {
  assert.equal(core.badgeLabel({ status: "no_score", score_value: null }, {}), "no score");
  assert.equal(
    core.badgeLabel({ status: "no_score", score_value: null, score_delta: 2.5 }, { showDelta: true }),
    "no score +2.5",
  );
  assert.equal(core.badgeLabel({ status: "ok", score_value: null, tags: ["Influencer"] }, {}), "no score Influencer");
});

test("cache expires at next 00:00 UTC and after 24h", () => {
  const fetched = Date.UTC(2026, 11, 31, 23, 0, 0);
  const midnight = Date.UTC(2027, 0, 1, 0, 0, 0);
  assert.equal(core.cacheExpiryMs(fetched), midnight);
  assert.equal(core.isCacheFresh({ fetchedAt: fetched }, fetched + 30 * 60 * 1000), true);
  assert.equal(core.isCacheFresh({ fetchedAt: fetched }, midnight), false);

  const noon = Date.UTC(2026, 11, 31, 12, 0, 0);
  const nextMidnight = Date.UTC(2027, 0, 1, 0, 0, 0);
  assert.equal(core.isCacheFresh({ fetchedAt: noon }, noon + 60 * 60 * 1000), true);
  assert.equal(core.isCacheFresh({ fetchedAt: noon }, nextMidnight), false);

  const dayStart = Date.UTC(2026, 11, 31, 0, 0, 0);
  assert.equal(core.cacheExpiryMs(dayStart), dayStart + core.MAX_AGE_MS);
  assert.equal(core.isCacheFresh({ fetchedAt: dayStart }, dayStart + core.MAX_AGE_MS - 1), true);
  assert.equal(core.isCacheFresh({ fetchedAt: dayStart }, dayStart + core.MAX_AGE_MS), false);
});

test("discover collects recent followers without inventing handles", () => {
  const hits = core.discoverFromHistories({
    followers: [
      {
        date: 1,
        followers: [{ screen_name: "@nickhilfr", score_value: 368.3, tags: ["Influencer"] }],
      },
    ],
    feeds: [{ date: "2026-04-25T00:00:00Z", follows: [{ screen_name: "@ivangbi_", score_value: 1437 }], unfollows: null }],
  });
  assert.deepEqual(
    hits.map((hit) => hit.handle),
    ["nickhilfr", "ivangbi_"],
  );
});

test("selectors find @handles in identity regions", () => {
  assert.equal(selectors.exactAtText({ textContent: "@roham" }), "roham");
  assert.equal(selectors.handleFromHref("/KaiaChain"), "KaiaChain");
});
