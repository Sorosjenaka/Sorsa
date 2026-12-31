const test = require("node:test");
const assert = require("node:assert/strict");
const session = require("../../extension/lib/session.js");

test("cookie header joins browser cookies without inventing names", () => {
  assert.equal(
    session.cookieHeader([
      { name: "a", value: "1" },
      { name: "b", value: "2" },
    ]),
    "a=1; b=2",
  );
});

test("quota stays unknown when the API omits usage fields", () => {
  assert.deepEqual(session.quotaFromProfile({ id: "abc", is_premium: false }), {
    state: "unknown",
    used: "unknown",
    remaining: "unknown",
    reset: "unknown",
  });
});

test("countdown uses the status probe time and stays unknown when absent", () => {
  const now = Date.parse("2026-12-31T00:00:00Z");
  assert.equal(session.countdownSecs("2026-12-31T00:00:30Z", now), 30);
  assert.equal(session.countdownSecs(null, now), null);
  assert.deepEqual(
    session.pathTimers(
      { recovery: { path_in_use: "waiting", keyless_next_probe_at: "2026-12-31T00:00:10Z" } },
      now,
    ),
    { path: "waiting", keyless: 10, account: null },
  );
});

test("status file count does not invent remaining quota", () => {
  assert.deepEqual(session.quotaFromStatus({ auth_requests_today: 12, quota_state: "authenticated" }), {
    state: "authenticated",
    used: 12,
    remaining: "unknown",
    reset: "unknown",
  });
});
