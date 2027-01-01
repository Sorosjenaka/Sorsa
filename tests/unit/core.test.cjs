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
