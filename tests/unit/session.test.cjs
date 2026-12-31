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

test("status file count does not invent remaining quota", () => {
  assert.deepEqual(session.quotaFromStatus({ auth_requests_today: 12, quota_state: "authenticated" }), {
    state: "authenticated",
    used: 12,
    remaining: "unknown",
    reset: "unknown",
  });
});
