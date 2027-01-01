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

test("env parser mirrors CLI dotenv and cookie validation rules", () => {
  assert.equal(session.normalizeCredential("  Cookie: sid=abc  "), "sid=abc");
  assert.equal(session.normalizeCredential("COOKIE:  sid=abc"), "sid=abc");
  assert.equal(session.normalizeCredential("sid=abc"), "sid=abc");

  assert.equal(session.looksLikeCookieHeader("Cookie: sid=abc; theme=dark"), true);
  assert.equal(session.looksLikeCookieHeader("sid=abc=def; x=1"), true);
  for (const invalid of [
    "",
    "Cookie:",
    "Bearer abc.def",
    "sid=",
    "sid",
    "bad name=1",
    "sid=abc; bad",
    "sid=abc\nx=1",
    "=abc",
  ]) {
    assert.equal(session.looksLikeCookieHeader(invalid), false, invalid);
  }

  const text = [
    "# comment",
    "SORSA_TOKEN = 'sid=single\\nliteral'",
    'SORSA_TOKENS="sid=one; a=1\\nsid=two; b=2\\\\x\\r\\n#comment\\n"',
    "SORSA_TOKENS=sid=ignored",
    "EMPTY=",
    "NO_EQUALS",
    "WITH_EQ=a=b=c",
    "",
  ].join("\r\n");
  const env = session.parseDotenv(text);
  assert.equal(env.SORSA_TOKEN, "sid=single\\nliteral");
  assert.equal(env.SORSA_TOKENS, "sid=one; a=1\nsid=two; b=2\\x\r\n#comment\n");
  assert.equal(env.SORSA_TOKENS.includes("ignored"), false);
  assert.equal(env.EMPTY, "");
  assert.equal(env.NO_EQUALS, undefined);
  assert.equal(env.WITH_EQ, "a=b=c");
  assert.deepEqual(session.splitCookieList("# skip\n\n a=1 \r\n b=2\n#tail"), ["a=1", "b=2"]);
});

test("slot ids are opaque, stable, and masking counts characters", () => {
  assert.equal(session.slotId("sid=secret-one"), "c-3bb8194f");
  assert.equal(session.slotId("Cookie: sid=secret-two"), "c-07b9d0c1");
  assert.equal(session.maskToken("sid=secret-one"), "******** (14 chars)");
  assert.equal(session.maskToken("é😀"), "******** (2 chars)");
  assert.match(session.slotId("sid=secret-one"), /^c-[0-9a-f]{8}$/);
});

test("parseEnvPool reads SORSA_TOKENS then SORSA_TOKEN, dedupes, and counts invalid lines", () => {
  const parsed = session.parseEnvPool(
    [
      "# pool",
      'SORSA_TOKENS="Cookie: sid=one; a=1\\nnot-a-cookie\\nbad name=1\\nsid=two; b=2\\nsid=one; a=1"',
      "SORSA_TOKEN='Cookie: sid=three; c=3'",
    ].join("\n"),
  );
  assert.equal(parsed.found, true);
  assert.equal(parsed.invalidCount, 2);
  assert.equal("env" in parsed, false);
  assert.deepEqual(
    parsed.entries.map((entry) => ({
      cookie: entry.cookie,
      source: entry.source,
      slot: entry.slot,
    })),
    [
      { cookie: "sid=one; a=1", source: "SORSA_TOKENS", slot: session.slotId("sid=one; a=1") },
      { cookie: "sid=two; b=2", source: "SORSA_TOKENS", slot: session.slotId("sid=two; b=2") },
      { cookie: "sid=three; c=3", source: "SORSA_TOKEN", slot: session.slotId("sid=three; c=3") },
    ],
  );

  const deduped = session.parseEnvPool(
    'SORSA_TOKENS="sid=one; a=1\\nCookie: sid=two; b=2"\nSORSA_TOKEN="Cookie: sid=one; a=1"',
  );
  assert.deepEqual(
    deduped.entries.map((entry) => [entry.cookie, entry.source]),
    [
      ["sid=one; a=1", "SORSA_TOKENS"],
      ["sid=two; b=2", "SORSA_TOKENS"],
    ],
  );
  assert.equal(deduped.invalidCount, 0);

  const missing = session.parseEnvPool("OTHER=1\n# SORSA_TOKEN=sid=ignored\n");
  assert.deepEqual(missing, { found: false, entries: [], invalidCount: 0 });

  const emptyTokensFallsBack = session.parseEnvPool('SORSA_TOKENS=""\nSORSA_TOKEN="sid=fallback"');
  assert.equal(emptyTokensFallsBack.found, true);
  assert.deepEqual(
    emptyTokensFallsBack.entries.map((entry) => [entry.cookie, entry.source]),
    [["sid=fallback", "SORSA_TOKEN"]],
  );

  const invalidToken = session.parseEnvPool("SORSA_TOKEN=Bearer not-a-cookie");
  assert.equal(invalidToken.found, true);
  assert.equal(invalidToken.entries.length, 0);
  assert.equal(invalidToken.invalidCount, 1);
});

test("summarizePool reports state and countdowns without leaking cookie values", () => {
  const now = Date.parse("2027-01-01T12:00:00Z");
  const secretOne = "sid=SUPERSECRET_ONE; x=1";
  const secretTwo = "sid=SUPERSECRET_TWO; y=2";
  const summary = session.summarizePool(
    {
      importedAt: now - 1000,
      sourceName: "prod.env",
      pathInUse: "account",
      activeCookie: "c-aaaaaaaa",
      keyless: {
        limitedSince: now - 5000,
        nextProbeAt: now + 1500,
        probeWaitMs: 120000,
        lastReason: "http_429",
        requestsToday: 4,
      },
      slots: [
        {
          slot: "c-aaaaaaaa",
          cookie: secretOne,
          source: "SORSA_TOKENS",
          limitedSince: null,
          nextProbeAt: null,
          probeWaitMs: 0,
          limitsHit: 0,
          lastReason: null,
          requestsToday: 3,
        },
        {
          slot: "c-bbbbbbbb",
          cookie: secretTwo,
          source: "SORSA_TOKEN",
          limitedSince: now - 2000,
          nextProbeAt: now + 3200,
          probeWaitMs: 160000,
          limitsHit: 2,
          lastReason: "http_429",
          requestsToday: 1,
        },
      ],
    },
    now,
  );

  assert.equal(summary.count, 2);
  assert.equal(summary.importedAt, now - 1000);
  assert.equal(summary.sourceName, "prod.env");
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, "c-aaaaaaaa");
  assert.deepEqual(summary.keyless, {
    state: "limited",
    limitedSince: now - 5000,
    nextProbeAt: now + 1500,
    countdownSecs: 2,
    probeWaitSecs: 120,
    lastReason: "http_429",
    requestsToday: 4,
  });
  assert.deepEqual(summary.entries[0], {
    index: 1,
    slot: "c-aaaaaaaa",
    source: "SORSA_TOKENS",
    state: "available",
    limitedSince: null,
    nextProbeAt: null,
    countdownSecs: null,
    probeWaitSecs: 0,
    limitsHit: 0,
    lastReason: null,
    requestsToday: 3,
    masked: session.maskToken(secretOne),
  });
  assert.deepEqual(summary.entries[1], {
    index: 2,
    slot: "c-bbbbbbbb",
    source: "SORSA_TOKEN",
    state: "limited",
    limitedSince: now - 2000,
    nextProbeAt: now + 3200,
    countdownSecs: 4,
    probeWaitSecs: 160,
    limitsHit: 2,
    lastReason: "http_429",
    requestsToday: 1,
    masked: session.maskToken(secretTwo),
  });

  const serialized = JSON.stringify(summary);
  assert.equal(serialized.includes("SUPERSECRET"), false);
  assert.equal(serialized.includes("sid="), false);
  assert.equal(serialized.includes(secretOne), false);
  assert.equal(serialized.includes(secretTwo), false);

  assert.equal(session.countdownFromMs(now + 1, now), 1);
  assert.equal(session.countdownFromMs(now, now), 0);
  assert.equal(session.countdownFromMs(now - 1000, now), 0);
  assert.equal(session.countdownFromMs(null, now), null);
  assert.equal(session.countdownFromMs(undefined, now), null);

  const empty = session.summarizePool(null, now);
  assert.equal(empty.count, 0);
  assert.deepEqual(empty.entries, []);
  assert.equal(empty.pathInUse, "keyless");
  assert.equal(empty.activeCookie, null);
  assert.equal(empty.keyless.state, "available");
});
