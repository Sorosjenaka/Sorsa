const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const core = require("../../extension/lib/core.js");
const session = require("../../extension/lib/session.js");

const bgSource = fs.readFileSync(path.join(__dirname, "../../extension/background.js"), "utf8");
const sessionSource = fs.readFileSync(path.join(__dirname, "../../extension/lib/session.js"), "utf8");
const popupSource = fs.readFileSync(path.join(__dirname, "../../extension/popup.js"), "utf8");
const popupHtml = fs.readFileSync(path.join(__dirname, "../../extension/popup.html"), "utf8");

const META_KEY = "sorsa-lens:meta";
const POOL_KEY = "sorsa-lens:cookie-pool";
const COOKIE_RULE_ID = 9001;
const SUGGEST_URL = "https://api.sorsa.io/v1/accounts/suggest?query=alice";
const SEARCH_URL = "https://api.sorsa.io/v1/accounts/search?query=alice";
const ACCOUNTS_URL = "https://api.sorsa.io/v1/accounts/";

const COOKIE_A = "session=ALPHA_TEST_ONLY; theme=dark";
const COOKIE_B = "session=BETA_TEST_ONLY; theme=light";
const COOKIE_C = "session=GAMMA_TEST_ONLY; theme=blue";

const BASE_CONFIG = {
  MAX_CONCURRENCY: 1,
  MIN_SPACING_MS: 5,
  MAX_SPACING_MS: 80,
  BURST_LIMIT: 1000,
  LOW_PRIORITY_BURST_CAP: 1000,
  BURST_WINDOW_MS: 1000,
  FIRST_429_RETRY_MS: 2000,
  BLOCK_COOLDOWN_MS: 500,
  MAX_BLOCK_COOLDOWN_MS: 1000,
  KEYLESS_PROBE_MS: 100,
  MAX_KEYLESS_PROBE_MS: 400,
  ACCOUNT_PROBE_MS: 100,
  MAX_ACCOUNT_PROBE_MS: 400,
  MAX_ENV_CHARS: 512 * 1024,
};

function cloneJson(value) {
  return value === undefined ? undefined : JSON.parse(JSON.stringify(value));
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, timeoutMs = 2000, label = "condition") {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (predicate()) return;
    await sleep(10);
  }
  throw new Error("timed out waiting for " + label);
}

async function sleepUntil(timestamp) {
  const remaining = timestamp - Date.now();
  if (remaining > 0) await sleep(remaining + 12);
}

function loadJsdom() {
  return require(require.resolve("jsdom", { paths: [path.join(__dirname, ".."), path.join(__dirname, "../..")] }));
}

function envFor(...cookies) {
  return `SORSA_TOKENS="${cookies.join("\\n")}"\n`;
}

function jsonResponse(status, body, headers) {
  const map = new Map();
  for (const [key, value] of Object.entries(headers || {})) {
    map.set(String(key).toLowerCase(), String(value));
  }
  const text = typeof body === "string" ? body : JSON.stringify(body);
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: {
      get(name) {
        const key = String(name).toLowerCase();
        return map.has(key) ? map.get(key) : null;
      },
    },
    async text() {
      return text;
    },
    async json() {
      return JSON.parse(text);
    },
  };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function utcDate(dayOffset = 0) {
  return new Date(Date.now() + dayOffset * 24 * 60 * 60 * 1000).toISOString().slice(0, 10) + "T00:00:00Z";
}

function cachedScoreEntry(handle, options = {}) {
  const fetchedAt = Number.isFinite(options.fetchedAt) ? options.fetchedAt : Date.now() - 10 * 60 * 1000;
  const score = options.score === undefined ? 74 : options.score;
  return {
    fetchedAt,
    payload: {
      handle,
      status: "ok",
      id: options.id || handle + "-id",
      screen_name: handle,
      name: handle,
      category: null,
      tags: ["Influencer"],
      score_value: score,
      score_delta: 0,
      followers: 10,
      friends: 5,
      tweets: 20,
      register_date: 1500000000,
      data_date: options.dataDate || utcDate(-1),
      tier: core.tierForScore(score).label,
      profile_url: core.PROFILE_BASE + handle,
    },
  };
}

function createBackground(options = {}) {
  const store = options.store ? cloneJson(options.store) : {};
  const rules = new Map();
  const ruleUpdates = [];
  const fetchCalls = [];
  let fetchHandler = options.fetch || (() => jsonResponse(404, { error: "not found" }));
  let listener = null;

  function ruleMatches(rule, url) {
    const condition = rule && rule.condition;
    if (!condition) return false;
    const filter = String(condition.urlFilter || "");
    if (filter.startsWith("|")) {
      if (!url.startsWith(filter.slice(1))) return false;
    } else if (filter && !url.includes(filter)) {
      return false;
    }
    const types = condition.resourceTypes || [];
    return types.includes("xmlhttprequest") || types.includes("other");
  }

  function activeCookieForUrl(url) {
    for (const rule of rules.values()) {
      if (!rule || !rule.action || rule.action.type !== "modifyHeaders") continue;
      if (!ruleMatches(rule, url)) continue;
      const header = (rule.action.requestHeaders || []).find(
        (item) => String(item.header).toLowerCase() === "cookie",
      );
      if (header && header.operation === "set") return header.value;
    }
    return null;
  }

  const sandbox = {
    console,
    setTimeout,
    clearTimeout,
    Date,
    Promise,
    Map,
    Set,
    Array,
    Object,
    Number,
    String,
    Boolean,
    Error,
    AbortController,
    encodeURIComponent,
    importScripts() {},
    chrome: {
      storage: {
        local: {
          async get(key) {
            if (key === null) return cloneJson(store);
            if (Array.isArray(key)) {
              const out = {};
              for (const item of key) out[item] = cloneJson(store[item]);
              return out;
            }
            return { [key]: cloneJson(store[key]) };
          },
          async set(obj) {
            for (const [key, value] of Object.entries(obj)) store[key] = cloneJson(value);
          },
          async remove(keys) {
            for (const key of Array.isArray(keys) ? keys : [keys]) delete store[key];
          },
        },
      },
      runtime: {
        onMessage: {
          addListener(fn) {
            listener = fn;
          },
        },
      },
      declarativeNetRequest: {
        async updateSessionRules(update) {
          ruleUpdates.push(cloneJson(update));
          for (const id of update.removeRuleIds || []) rules.delete(id);
          for (const rule of update.addRules || []) rules.set(rule.id, cloneJson(rule));
        },
      },
    },
    async fetch(url, init) {
      const info = {
        url: String(url),
        cookie: activeCookieForUrl(String(url)),
        init,
        startedAt: Date.now(),
      };
      fetchCalls.push(info);
      return fetchHandler(info.url, info);
    },
  };
  sandbox.self = sandbox;
  sandbox.SorsaLensCore = core;
  sandbox.SorsaLensSession = session;
  sandbox.SORSA_BG_CONFIG = { ...BASE_CONFIG, ...(options.config || {}) };
  vm.runInNewContext(bgSource, sandbox);

  const callBg = (message) =>
    new Promise((resolve) => {
      listener(message, {}, resolve);
    });

  return {
    sandbox,
    store,
    rules,
    ruleUpdates,
    fetchCalls,
    callBg,
    setFetchHandler(fn) {
      fetchHandler = fn;
    },
    cookieRule() {
      return rules.get(COOKIE_RULE_ID) || null;
    },
    activeCookieForUrl,
    fetchJson: (url, opts) => sandbox.fetchJson(url, opts),
    lookupHandle: (handle, opts) => sandbox.lookupHandle(handle, opts),
  };
}

test("IMPORT_ENV validates .env, stores pool locally, returns masked details, and never leaks cookies", async () => {
  const bg = createBackground({
    store: { [META_KEY]: { rateLimitedUntil: Date.now() + 5000 } },
  });

  const empty = cloneJson(await bg.callBg({ type: "IMPORT_ENV", text: "  \n", fileName: "empty.env" }));
  assert.deepEqual(empty, { ok: false, error: "That .env file is empty." });

  const tooLarge = cloneJson(
    await bg.callBg({
      type: "IMPORT_ENV",
      text: "x".repeat(512 * 1024 + 1),
      fileName: "big.env",
    }),
  );
  assert.deepEqual(tooLarge, { ok: false, error: "That .env file is too large." });

  const noKeys = cloneJson(
    await bg.callBg({
      type: "IMPORT_ENV",
      text: "OTHER=1\n# SORSA_TOKEN=sid=ignored\n",
      fileName: "other.env",
    }),
  );
  assert.deepEqual(noKeys, {
    ok: false,
    error: "No SORSA_TOKENS or SORSA_TOKEN found in that .env file.",
  });

  const invalidOnly = cloneJson(
    await bg.callBg({
      type: "IMPORT_ENV",
      text: "SORSA_TOKEN=Bearer not-a-cookie\n",
      fileName: "bad.env",
    }),
  );
  assert.deepEqual(invalidOnly, {
    ok: false,
    error: "No valid Cookie header found in that .env file.",
  });

  assert.equal(POOL_KEY in bg.store, false);
  assert.equal(bg.rules.size, 0);
  assert.equal(bg.store[META_KEY].rateLimitedUntil > Date.now(), true);

  bg.rules.set(COOKIE_RULE_ID, {
    id: COOKIE_RULE_ID,
    action: { type: "modifyHeaders", requestHeaders: [{ header: "cookie", operation: "set", value: COOKIE_C }] },
  });

  const envText = [
    "# local test pool",
    `SORSA_TOKENS="Cookie: ${COOKIE_A}\\nnot-a-cookie\\n${COOKIE_B}\\n${COOKIE_A}"`,
    `SORSA_TOKEN="${COOKIE_C}"`,
  ].join("\n");
  const before = Date.now();
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envText,
    fileName: "C:\\Users\\tester\\prod.env",
  });
  const after = Date.now();

  assert.equal(imported.ok, true);
  assert.equal(imported.imported, 3);
  assert.equal(imported.skipped, 1);
  assert.equal(imported.previousCount, 0);
  assert.equal(imported.pool.count, 3);
  assert.equal(imported.pool.sourceName, "prod.env");
  assert.equal(imported.pool.pathInUse, "keyless");
  assert.equal(imported.pool.activeCookie, null);
  assert.equal(imported.pool.keyless.state, "available");
  assert.equal(imported.pool.importedAt >= before && imported.pool.importedAt <= after, true);
  assert.deepEqual(
    imported.pool.entries.map((entry) => ({
      index: entry.index,
      slot: entry.slot,
      source: entry.source,
      state: entry.state,
      masked: entry.masked,
    })),
    [
      {
        index: 1,
        slot: session.slotId(COOKIE_A),
        source: "SORSA_TOKENS",
        state: "available",
        masked: session.maskToken(COOKIE_A),
      },
      {
        index: 2,
        slot: session.slotId(COOKIE_B),
        source: "SORSA_TOKENS",
        state: "available",
        masked: session.maskToken(COOKIE_B),
      },
      {
        index: 3,
        slot: session.slotId(COOKIE_C),
        source: "SORSA_TOKEN",
        state: "available",
        masked: session.maskToken(COOKIE_C),
      },
    ],
  );

  const summaryResponse = await bg.callBg({ type: "GET_COOKIE_POOL" });
  assert.equal(summaryResponse.ok, true);
  const serialized =
    JSON.stringify(imported) +
    JSON.stringify(summaryResponse) +
    JSON.stringify(bg.ruleUpdates) +
    JSON.stringify(bg.store[META_KEY]);
  for (const secret of [
    COOKIE_A,
    COOKIE_B,
    COOKIE_C,
    "ALPHA_TEST_ONLY",
    "BETA_TEST_ONLY",
    "GAMMA_TEST_ONLY",
    "session=",
  ]) {
    assert.equal(serialized.includes(secret), false, "leaked " + secret);
  }

  const saved = bg.store[POOL_KEY];
  assert.equal(saved.slots.length, 3);
  assert.equal(saved.slots[0].cookie, COOKIE_A);
  assert.equal(saved.slots[1].cookie, COOKIE_B);
  assert.equal(saved.slots[2].cookie, COOKIE_C);
  assert.equal(saved.slots[0].source, "SORSA_TOKENS");
  assert.equal(saved.slots[1].source, "SORSA_TOKENS");
  assert.equal(saved.slots[2].source, "SORSA_TOKEN");
  assert.equal(saved.keyless.limitedSince, null);
  assert.equal(saved.pathInUse, "keyless");

  assert.equal(bg.rules.size, 0);
  assert.equal(
    bg.ruleUpdates.some(
      (update) =>
        JSON.stringify(update.removeRuleIds) === JSON.stringify([COOKIE_RULE_ID]) && !update.addRules,
    ),
    true,
  );
  assert.equal(bg.store[META_KEY].rateLimitedUntil, null);
  assert.equal(bg.store[META_KEY].poolChangedAt, imported.pool.importedAt);
});

test("pooled fetch tries keyless first, rotates immediately on keyless 429, and returns to keyless after a successful probe", async () => {
  const bg = createBackground({ config: { FIRST_429_RETRY_MS: 5000 } });
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A),
    fileName: "pool.env",
  });
  assert.equal(imported.ok, true);

  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) {
      if (url === SUGGEST_URL) return jsonResponse(429, { error: "Too many requests" });
      return jsonResponse(200, { accounts: [] });
    }
    if (info.cookie === COOKIE_A) {
      if (url === SUGGEST_URL) {
        return jsonResponse(200, {
          accounts: [{ id: "alice-id", screen_name: "alice", twitter_account: false }],
        });
      }
      if (url.endsWith("/accounts/alice-id")) {
        return jsonResponse(200, {
          id: "alice-id",
          screen_name: "alice",
          score_value: 812.5,
          score_delta: 3.1,
          tags: ["Influencer"],
        });
      }
      if (url.endsWith("/accounts/alice-id/histories")) {
        return jsonResponse(200, {
          histories: [{ date: "2027-01-01T00:00:00Z", score_delta: 3.1 }],
        });
      }
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const started = Date.now();
  const result = await bg.lookupHandle("alice");
  const elapsed = Date.now() - started;
  assert.equal(result.status, "ok");
  assert.equal(result.handle, "alice");
  assert.equal(result.score_value, 812.5);
  assert.equal(result.score_delta, 3.1);

  assert.equal(bg.fetchCalls.length, 3);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_A],
  );
  assert.match(bg.fetchCalls[0].url, /\/suggest\?query=alice$/);
  assert.match(bg.fetchCalls[1].url, /\/suggest\?query=alice$/);
  assert.match(bg.fetchCalls[2].url, /\/accounts\/alice-id$/);
  const gap = bg.fetchCalls[1].startedAt - bg.fetchCalls[0].startedAt;
  assert.equal(gap >= 0 && gap < 1500, true, "expected immediate rotation, gap=" + gap + "ms");
  assert.equal(elapsed < 3000, true, "lookup unexpectedly waited: " + elapsed + "ms");

  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.count, 1);
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_A));
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.keyless.lastReason, "http_429");
  assert.equal(summary.keyless.probeWaitSecs, 0.1);
  assert.equal(summary.keyless.requestsToday, 1);
  assert.equal(Number.isFinite(summary.keyless.nextProbeAt), true);
  assert.equal(summary.entries[0].state, "available");
  assert.equal(summary.entries[0].requestsToday, 2);
  assert.equal(summary.entries[0].source, "SORSA_TOKENS");
  assert.equal(JSON.stringify(summary).includes("ALPHA_TEST_ONLY"), false);

  const rule = bg.cookieRule();
  assert.ok(rule);
  assert.equal(rule.id, COOKIE_RULE_ID);
  assert.equal(rule.priority, 1);
  assert.deepEqual(cloneJson(rule.action), {
    type: "modifyHeaders",
    requestHeaders: [{ header: "cookie", operation: "set", value: COOKIE_A }],
  });
  assert.deepEqual(cloneJson(rule.condition), {
    urlFilter: "|https://api.sorsa.io/v1/accounts/",
    resourceTypes: ["xmlhttprequest", "other"],
  });
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), COOKIE_A);
  assert.equal(bg.activeCookieForUrl(ACCOUNTS_URL + "alice-id"), COOKIE_A);
  assert.equal(bg.activeCookieForUrl("https://api.sorsa.io/v1/users/me"), null);

  await sleepUntil(summary.keyless.nextProbeAt);
  bg.setFetchHandler((url, info) => {
    assert.equal(info.cookie, null);
    assert.match(url, /\/suggest\?query=bob$/);
    return jsonResponse(200, { accounts: [] });
  });
  const probed = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=bob", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(probed), { accounts: [] });
  assert.equal(bg.fetchCalls[bg.fetchCalls.length - 1].cookie, null);

  const after = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(after.keyless.state, "available");
  assert.equal(after.keyless.lastReason, null);
  assert.equal(after.pathInUse, "keyless");
  assert.equal(after.activeCookie, null);
  assert.equal(after.entries[0].state, "available");
  assert.equal(bg.rules.size, 0);
});

test("pool rotation walks A to B, cools down when every path is limited, and still serves cached scores", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      KEYLESS_PROBE_MS: 4000,
      MAX_KEYLESS_PROBE_MS: 4000,
      ACCOUNT_PROBE_MS: 3000,
      MAX_ACCOUNT_PROBE_MS: 5000,
    },
  });
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A, COOKIE_B),
    fileName: "pool.env",
  });
  assert.equal(imported.ok, true);

  bg.store["sorsa-lens:v1:cacheduser"] = {
    fetchedAt: Date.now(),
    payload: {
      handle: "cacheduser",
      status: "ok",
      score_value: 999,
      score_delta: 5,
      tags: ["Influencer"],
      tier: "Credible",
    },
  };

  bg.setFetchHandler((url, info) => {
    if (info.cookie === COOKIE_A) {
      return jsonResponse(429, { error: "too many" }, { "Retry-After": "20" });
    }
    return jsonResponse(429, { error: "too many" });
  });

  let caught = null;
  try {
    await bg.fetchJson(SUGGEST_URL, { allowBadRequest: true });
  } catch (error) {
    caught = error;
  }
  assert.ok(caught, "expected pooled fetch to reject when every path is limited");
  assert.equal(caught.rateLimited, true);
  assert.equal(caught.status, 429);
  assert.equal(Number.isFinite(caught.retryAt), true);

  assert.equal(bg.fetchCalls.length, 3);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_B],
  );

  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.count, 2);
  assert.equal(summary.pathInUse, "waiting");
  assert.equal(summary.activeCookie, null);
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.keyless.lastReason, "http_429");
  assert.equal(summary.keyless.probeWaitSecs, 4);
  assert.equal(summary.entries[0].state, "limited");
  assert.equal(summary.entries[0].lastReason, "http_429");
  assert.equal(summary.entries[0].probeWaitSecs, 5);
  assert.equal(summary.entries[0].limitsHit, 1);
  assert.equal(summary.entries[0].requestsToday, 1);
  assert.equal(summary.entries[1].state, "limited");
  assert.equal(summary.entries[1].lastReason, "http_429");
  assert.equal(summary.entries[1].probeWaitSecs, 3);
  assert.equal(summary.entries[1].limitsHit, 1);
  assert.equal(summary.entries[1].requestsToday, 1);

  const expectedRetryAt = Math.min(
    summary.keyless.nextProbeAt,
    summary.entries[0].nextProbeAt,
    summary.entries[1].nextProbeAt,
  );
  assert.equal(caught.retryAt, expectedRetryAt);
  assert.equal(expectedRetryAt, summary.entries[1].nextProbeAt);
  await waitFor(
    () => bg.store[META_KEY] && bg.store[META_KEY].rateLimitedUntil === expectedRetryAt,
    500,
    "meta rateLimitedUntil",
  );

  assert.equal(bg.rules.size, 0);
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), null);
  const serialized = JSON.stringify(summary);
  assert.equal(serialized.includes("ALPHA_TEST_ONLY"), false);
  assert.equal(serialized.includes("BETA_TEST_ONLY"), false);

  const callsBefore = bg.fetchCalls.length;
  const blocked = await bg.lookupHandle("dave");
  assert.equal(blocked.status, "rate_limited");
  assert.equal(blocked.retryAt, expectedRetryAt);
  assert.equal(bg.fetchCalls.length, callsBefore);

  const cached = await bg.lookupHandle("cacheduser");
  assert.equal(cached.status, "ok");
  assert.equal(cached.score_value, 999);
  assert.equal(bg.fetchCalls.length, callsBefore);
});

test("pool limit reasons distinguish 429, 403, expired tokens, and exhausted quota with capped Retry-After", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      KEYLESS_PROBE_MS: 4000,
      MAX_KEYLESS_PROBE_MS: 5000,
      ACCOUNT_PROBE_MS: 3000,
      MAX_ACCOUNT_PROBE_MS: 5000,
    },
  });
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A, COOKIE_B, COOKIE_C, COOKIE_C.replace("GAMMA", "DELTA")),
    fileName: "reasons.env",
  });
  assert.equal(imported.ok, true);
  const cookieD = COOKIE_C.replace("GAMMA", "DELTA");

  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) {
      return jsonResponse(429, { error: "too many" }, { "Retry-After": "30" });
    }
    if (info.cookie === COOKIE_A) return jsonResponse(403, "forbidden");
    if (info.cookie === COOKIE_B) return jsonResponse(403, { error: "Cookie is missing" });
    if (info.cookie === COOKIE_C) return jsonResponse(401, { error: "unauthorized" });
    if (info.cookie === cookieD) {
      return jsonResponse(400, { error: "please buy premium for unlimit searches" });
    }
    return jsonResponse(404, { error: "unexpected" });
  });

  let caught = null;
  try {
    await bg.fetchJson(SEARCH_URL, { allowBadRequest: true });
  } catch (error) {
    caught = error;
  }
  assert.ok(caught);
  assert.equal(caught.rateLimited, true);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_B, COOKIE_C, cookieD],
  );

  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "waiting");
  assert.equal(summary.activeCookie, null);
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.keyless.lastReason, "http_429");
  assert.equal(summary.keyless.probeWaitSecs, 5);
  assert.deepEqual(
    summary.entries.map((entry) => ({
      state: entry.state,
      lastReason: entry.lastReason,
      probeWaitSecs: entry.probeWaitSecs,
      limitsHit: entry.limitsHit,
    })),
    [
      { state: "limited", lastReason: "http_403", probeWaitSecs: 3, limitsHit: 1 },
      { state: "limited", lastReason: "token_expired", probeWaitSecs: 3, limitsHit: 1 },
      { state: "limited", lastReason: "token_expired", probeWaitSecs: 3, limitsHit: 1 },
      { state: "limited", lastReason: "quota_exhausted", probeWaitSecs: 3, limitsHit: 1 },
    ],
  );
  assert.equal(bg.rules.size, 0);
  const serialized = JSON.stringify(summary);
  for (const secret of ["ALPHA_TEST_ONLY", "BETA_TEST_ONLY", "GAMMA_TEST_ONLY", "DELTA_TEST_ONLY"]) {
    assert.equal(serialized.includes(secret), false);
  }
});

test("keyless 401 marks keyless as limited with the opaque limited reason and rotates to the cookie", async () => {
  const bg = createBackground();
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A),
    fileName: "pool.env",
  });
  assert.equal(imported.ok, true);

  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) return jsonResponse(401, { error: "Cookie is missing" });
    if (info.cookie === COOKIE_A) return jsonResponse(200, { accounts: [] });
    return jsonResponse(404, { error: "unexpected" });
  });

  const payload = await bg.fetchJson(SUGGEST_URL, { allowBadRequest: true });
  assert.deepEqual(cloneJson(payload), { accounts: [] });
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A],
  );

  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_A));
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.keyless.lastReason, "limited");
  assert.equal(summary.keyless.probeWaitSecs, 0.1);
  assert.equal(summary.entries[0].state, "available");
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), COOKIE_A);
});

test("due probes recover an individual slot first, then switch back to keyless when its probe succeeds", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      MIN_SPACING_MS: 1,
      MAX_SPACING_MS: 2,
      KEYLESS_PROBE_MS: 100,
      MAX_KEYLESS_PROBE_MS: 400,
      ACCOUNT_PROBE_MS: 60,
      MAX_ACCOUNT_PROBE_MS: 400,
    },
  });
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A, COOKIE_B),
    fileName: "pool.env",
  });
  assert.equal(imported.ok, true);

  bg.setFetchHandler((url, info) => {
    const query = new URL(url).searchParams.get("query");
    if (query === "one") {
      if (info.cookie === null) {
        return jsonResponse(429, { error: "limit" }, { "Retry-After": "0.25" });
      }
      return jsonResponse(429, { error: "limit" });
    }
    return jsonResponse(200, { accounts: [] });
  });

  let firstErr = null;
  try {
    await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=one", {
      allowBadRequest: true,
    });
  } catch (error) {
    firstErr = error;
  }
  assert.ok(firstErr && firstErr.rateLimited);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_B],
  );

  let summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "waiting");
  assert.equal(summary.keyless.probeWaitSecs, 0.25);
  assert.equal(summary.entries[0].probeWaitSecs, 0.06);
  assert.equal(summary.entries[1].probeWaitSecs, 0.06);
  assert.equal(summary.entries[0].nextProbeAt <= summary.entries[1].nextProbeAt, true);
  assert.equal(summary.entries[1].nextProbeAt < summary.keyless.nextProbeAt, true);

  const firstSlotDue = Math.min(summary.entries[0].nextProbeAt, summary.entries[1].nextProbeAt);
  await sleepUntil(firstSlotDue);
  const two = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=two", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(two), { accounts: [] });
  assert.equal(bg.fetchCalls.length, 4);
  assert.equal(bg.fetchCalls[3].cookie, COOKIE_A);
  assert.match(bg.fetchCalls[3].url, /query=two$/);

  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.entries[0].state, "available");
  assert.equal(summary.entries[0].lastReason, null);
  assert.equal(summary.entries[1].state, "limited");
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_A));
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), COOKIE_A);

  await sleepUntil(summary.keyless.nextProbeAt);
  const three = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=three", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(three), { accounts: [] });
  assert.equal(bg.fetchCalls.length, 5);
  assert.equal(bg.fetchCalls[4].cookie, null);
  assert.match(bg.fetchCalls[4].url, /query=three$/);

  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.keyless.state, "available");
  assert.equal(summary.keyless.lastReason, null);
  assert.equal(summary.pathInUse, "keyless");
  assert.equal(summary.activeCookie, null);
  assert.equal(summary.entries[0].state, "available");
  assert.equal(summary.entries[1].state, "limited");
  assert.equal(bg.rules.size, 0);
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), null);
});

test("probe failures double the wait and cap for both keyless and cookie slots", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      MIN_SPACING_MS: 1,
      MAX_SPACING_MS: 2,
      // Keep the keyless probe well clear of cookie handling so slow CI hosts do not
      // re-probe keyless before the first cookie attempt finishes.
      KEYLESS_PROBE_MS: 200,
      MAX_KEYLESS_PROBE_MS: 600,
      ACCOUNT_PROBE_MS: 1400,
      MAX_ACCOUNT_PROBE_MS: 1400,
    },
  });
  const imported = await bg.callBg({
    type: "IMPORT_ENV",
    text: envFor(COOKIE_A),
    fileName: "pool.env",
  });
  assert.equal(imported.ok, true);

  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) return jsonResponse(429, { error: "limit" });
    if (info.cookie === COOKIE_A) {
      return jsonResponse(429, { error: "limit" }, { "Retry-After": "5" });
    }
    return jsonResponse(404, { error: "unexpected" });
  });

  const attempt = async (label) => {
    let caught = null;
    try {
      await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=" + label, {
        allowBadRequest: true,
      });
    } catch (error) {
      caught = error;
    }
    assert.ok(caught && caught.rateLimited, "expected rate limit for " + label);
    return caught;
  };

  await attempt("initial");
  let summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.keyless.probeWaitSecs, 0.2);
  assert.equal(summary.entries[0].probeWaitSecs, 1.4);
  assert.equal(summary.entries[0].limitsHit, 1);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A],
  );

  const keylessWaitSequence = [];
  let slotProbed = false;
  let lastCaught = null;
  for (let step = 0; step < 12; step += 1) {
    summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
    const nextProbeAt = Math.min(
      summary.keyless.nextProbeAt,
      ...summary.entries.map((entry) => entry.nextProbeAt),
    );
    await sleepUntil(nextProbeAt);
    const caught = await attempt("retry" + step);
    lastCaught = caught;
    const lastCookie = bg.fetchCalls[bg.fetchCalls.length - 1].cookie;
    summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
    const expectedRetryAt = Math.min(
      summary.keyless.nextProbeAt,
      ...summary.entries.map((entry) => entry.nextProbeAt),
    );
    assert.equal(caught.retryAt, expectedRetryAt);

    if (lastCookie === COOKIE_A) {
      slotProbed = true;
      assert.equal(summary.entries[0].limitsHit, 2);
      assert.equal(summary.entries[0].probeWaitSecs, 1.4);
      assert.equal(summary.keyless.probeWaitSecs, 0.6);
      break;
    }

    assert.equal(lastCookie, null);
    keylessWaitSequence.push(summary.keyless.probeWaitSecs);
    assert.equal(summary.entries[0].limitsHit, 1);
    assert.equal(summary.entries[0].probeWaitSecs, 1.4);
  }

  assert.equal(slotProbed, true);
  assert.equal(keylessWaitSequence.length >= 3, true, String(keylessWaitSequence));
  assert.equal(keylessWaitSequence[0], 0.4);
  for (const wait of keylessWaitSequence.slice(1)) assert.equal(wait, 0.6);
  assert.equal(lastCaught.retryAt, summary.keyless.nextProbeAt);
  assert.equal(bg.fetchCalls[bg.fetchCalls.length - 1].cookie, COOKIE_A);
  assert.equal(summary.keyless.probeWaitSecs, 0.6);
  assert.equal(summary.entries[0].probeWaitSecs, 1.4);
  assert.equal(summary.entries[0].limitsHit, 2);
  assert.equal(bg.rules.size, 0);
});

test("an in-flight response from the old pool is ignored after a new .env import", async () => {
  const bg = createBackground({
    config: { FIRST_429_RETRY_MS: 5000, MIN_SPACING_MS: 1, MAX_SPACING_MS: 2 },
  });
  await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_A, COOKIE_B), fileName: "old.env" });

  const staleResponse = deferred();
  const url = "https://api.sorsa.io/v1/accounts/suggest?query=race";
  let phase = "stale";
  bg.setFetchHandler(async (requestUrl, info) => {
    if (phase === "stale") return staleResponse.promise;
    if (info.cookie === null) return jsonResponse(429, { error: "limit" });
    if (info.cookie === COOKIE_C) return jsonResponse(200, { marker: "fresh" });
    return jsonResponse(404, { error: "unexpected" });
  });

  const inFlight = bg.fetchJson(url, { allowBadRequest: true });
  await waitFor(() => bg.fetchCalls.length === 1, 1000, "old pool fetch start");
  assert.equal(bg.fetchCalls[0].cookie, null);

  const imported = cloneJson(
    await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_C), fileName: "new.env" }),
  );
  assert.equal(imported.ok, true);
  assert.equal(imported.imported, 1);
  assert.equal(imported.previousCount, 2);
  assert.equal(imported.pool.count, 1);
  assert.equal(bg.store[POOL_KEY].slots.length, 1);
  assert.equal(bg.store[POOL_KEY].slots[0].cookie, COOKIE_C);

  phase = "fresh";
  staleResponse.resolve(jsonResponse(200, { marker: "stale" }));
  const result = await inFlight;
  assert.deepEqual(cloneJson(result), { marker: "fresh" });
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, null, COOKIE_C],
  );

  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.count, 1);
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_C));
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.keyless.requestsToday, 1);
  assert.equal(summary.entries[0].requestsToday, 1);
  assert.equal(summary.entries[0].source, "SORSA_TOKENS");
  assert.equal(bg.store[POOL_KEY].slots[0].slot, session.slotId(COOKIE_C));
  assert.equal(bg.activeCookieForUrl(url), COOKIE_C);
});

test("replacing and clearing the pool resets cooldown, slot state, storage, and DNR rules", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      KEYLESS_PROBE_MS: 4000,
      MAX_KEYLESS_PROBE_MS: 4000,
      ACCOUNT_PROBE_MS: 4000,
      MAX_ACCOUNT_PROBE_MS: 4000,
    },
  });
  let mode = "all-limit";
  bg.setFetchHandler((url, info) => {
    if (mode === "all-limit") return jsonResponse(429, { error: "limit" });
    if (mode === "fresh-keyless") return jsonResponse(200, { marker: "keyless" });
    if (mode === "activate-c") {
      if (info.cookie === null) return jsonResponse(429, { error: "limit" });
      if (info.cookie === COOKIE_C) return jsonResponse(200, { marker: "cookie" });
    }
    if (mode === "after-clear") return jsonResponse(200, { marker: "after-clear" });
    return jsonResponse(404, { error: "unexpected" });
  });

  const attempt = async (url) => {
    let caught = null;
    try {
      await bg.fetchJson(url, { allowBadRequest: true });
    } catch (error) {
      caught = error;
    }
    assert.ok(caught && caught.rateLimited);
    return caught;
  };

  await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_A, COOKIE_B), fileName: "first.env" });
  await attempt("https://api.sorsa.io/v1/accounts/suggest?query=q1");
  let summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.count, 2);
  assert.equal(summary.pathInUse, "waiting");
  assert.equal(summary.entries[0].state, "limited");
  assert.equal(summary.entries[1].state, "limited");
  assert.equal(bg.rules.size, 0);
  await waitFor(
    () => bg.store[META_KEY] && bg.store[META_KEY].rateLimitedUntil > Date.now(),
    500,
    "cooldown meta",
  );
  const metaBeforeReplace = cloneJson(bg.store[META_KEY]);
  await sleep(5);

  const replaced = cloneJson(
    await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_C), fileName: "replace.env" }),
  );
  assert.equal(replaced.ok, true);
  assert.equal(replaced.imported, 1);
  assert.equal(replaced.previousCount, 2);
  assert.equal(replaced.pool.count, 1);
  assert.equal(replaced.pool.pathInUse, "keyless");
  assert.equal(replaced.pool.entries[0].state, "available");
  assert.equal(replaced.pool.entries[0].requestsToday, 0);
  assert.equal(replaced.pool.entries[0].limitsHit, 0);
  assert.equal(bg.store[META_KEY].rateLimitedUntil, null);
  assert.equal(bg.store[META_KEY].poolChangedAt > metaBeforeReplace.poolChangedAt, true);
  assert.equal(bg.store[POOL_KEY].slots.length, 1);
  assert.equal(bg.store[POOL_KEY].slots[0].cookie, COOKIE_C);
  assert.equal(bg.store[POOL_KEY].slots[0].limitedSince, null);
  assert.equal(bg.store[POOL_KEY].keyless.limitedSince, null);
  assert.equal(bg.store[POOL_KEY].pathInUse, "keyless");
  assert.equal(bg.rules.size, 0);

  mode = "fresh-keyless";
  const fresh = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=q2", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(fresh), { marker: "keyless" });
  assert.equal(bg.fetchCalls[bg.fetchCalls.length - 1].cookie, null);
  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "keyless");
  assert.equal(summary.keyless.state, "available");
  assert.equal(summary.keyless.requestsToday, 1);
  assert.equal(summary.entries[0].requestsToday, 0);

  mode = "activate-c";
  const activated = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=q3", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(activated), { marker: "cookie" });
  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_C));
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.entries[0].state, "available");
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), COOKIE_C);

  mode = "all-limit";
  await attempt("https://api.sorsa.io/v1/accounts/suggest?query=q4");
  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.pathInUse, "waiting");
  assert.equal(summary.activeCookie, null);
  assert.equal(summary.entries[0].state, "limited");
  assert.equal(summary.entries[0].limitsHit, 1);
  assert.equal(bg.rules.size, 0);
  await waitFor(
    () => bg.store[META_KEY] && bg.store[META_KEY].rateLimitedUntil > Date.now(),
    500,
    "second cooldown meta",
  );
  const metaBeforeClear = cloneJson(bg.store[META_KEY]);
  await sleep(5);

  const cleared = cloneJson(await bg.callBg({ type: "CLEAR_COOKIE_POOL" }));
  assert.equal(cleared.ok, true);
  assert.equal(cleared.pool.count, 0);
  assert.deepEqual(cleared.pool.entries, []);
  assert.equal(POOL_KEY in bg.store, false);
  assert.equal(bg.rules.size, 0);
  assert.equal(bg.store[META_KEY].rateLimitedUntil, null);
  assert.equal(bg.store[META_KEY].poolChangedAt > metaBeforeClear.poolChangedAt, true);

  mode = "after-clear";
  const afterClear = await bg.fetchJson("https://api.sorsa.io/v1/accounts/suggest?query=q5", {
    allowBadRequest: true,
  });
  assert.deepEqual(cloneJson(afterClear), { marker: "after-clear" });
  summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.count, 0);
  assert.equal(summary.pathInUse, "keyless");
  assert.equal(summary.activeCookie, null);
  assert.equal(summary.keyless.state, "available");
  assert.equal(bg.fetchCalls[bg.fetchCalls.length - 1].cookie, null);
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_B, null, null, COOKIE_C, COOKIE_C, null],
  );
});

test("pool slots, limits, and counts persist across a background worker restart and re-apply the cookie rule", async () => {
  const config = {
    FIRST_429_RETRY_MS: 5000,
    MIN_SPACING_MS: 1,
    MAX_SPACING_MS: 2,
    KEYLESS_PROBE_MS: 60000,
    MAX_KEYLESS_PROBE_MS: 60000,
    ACCOUNT_PROBE_MS: 60000,
    MAX_ACCOUNT_PROBE_MS: 60000,
  };
  const bg = createBackground({ config });
  await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_A, COOKIE_B), fileName: "persist.env" });

  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) return jsonResponse(429, { error: "limit" });
    if (info.cookie === COOKIE_A) return jsonResponse(403, "forbidden");
    if (info.cookie === COOKIE_B) return jsonResponse(200, { accounts: [] });
    return jsonResponse(404, { error: "unexpected" });
  });
  const first = await bg.fetchJson(SUGGEST_URL, { allowBadRequest: true });
  assert.deepEqual(cloneJson(first), { accounts: [] });
  assert.deepEqual(
    bg.fetchCalls.map((call) => call.cookie),
    [null, COOKIE_A, COOKIE_B],
  );

  const beforeRestart = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(beforeRestart.sourceName, "persist.env");
  assert.equal(beforeRestart.pathInUse, "account");
  assert.equal(beforeRestart.activeCookie, session.slotId(COOKIE_B));
  assert.equal(beforeRestart.keyless.state, "limited");
  assert.equal(beforeRestart.entries[0].state, "limited");
  assert.equal(beforeRestart.entries[0].lastReason, "http_403");
  assert.equal(beforeRestart.entries[1].state, "available");
  assert.equal(bg.store[POOL_KEY].slots.length, 2);
  assert.equal(bg.activeCookieForUrl(SUGGEST_URL), COOKIE_B);

  const restarted = createBackground({ store: cloneJson(bg.store), config });
  assert.equal(restarted.rules.size, 0);
  const restored = cloneJson((await restarted.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(restored.count, 2);
  assert.equal(restored.importedAt, beforeRestart.importedAt);
  assert.equal(restored.sourceName, "persist.env");
  assert.equal(restored.pathInUse, "account");
  assert.equal(restored.activeCookie, session.slotId(COOKIE_B));
  assert.equal(restored.keyless.state, "limited");
  assert.equal(restored.keyless.lastReason, "http_429");
  assert.equal(restored.keyless.requestsToday, 1);
  assert.equal(restored.keyless.nextProbeAt, beforeRestart.keyless.nextProbeAt);
  assert.equal(restored.entries[0].state, "limited");
  assert.equal(restored.entries[0].lastReason, "http_403");
  assert.equal(restored.entries[0].limitsHit, 1);
  assert.equal(restored.entries[0].requestsToday, 1);
  assert.equal(restored.entries[0].nextProbeAt, beforeRestart.entries[0].nextProbeAt);
  assert.equal(restored.entries[1].state, "available");
  assert.equal(restored.entries[1].requestsToday, 1);
  const restoredText = JSON.stringify(restored);
  assert.equal(restoredText.includes("ALPHA_TEST_ONLY"), false);
  assert.equal(restoredText.includes("BETA_TEST_ONLY"), false);

  restarted.setFetchHandler((url, info) => {
    if (info.cookie === COOKIE_B) return jsonResponse(200, { accounts: [] });
    return jsonResponse(418, { error: "should have used persisted active slot" });
  });
  const afterRestart = await restarted.fetchJson(SUGGEST_URL, { allowBadRequest: true });
  assert.deepEqual(cloneJson(afterRestart), { accounts: [] });
  assert.equal(restarted.fetchCalls.length, 1);
  assert.equal(restarted.fetchCalls[0].cookie, COOKIE_B);
  const rule = restarted.cookieRule();
  assert.ok(rule);
  assert.equal(rule.action.requestHeaders[0].value, COOKIE_B);
  assert.equal(restarted.activeCookieForUrl(SUGGEST_URL), COOKIE_B);

  const afterSummary = cloneJson((await restarted.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(afterSummary.pathInUse, "account");
  assert.equal(afterSummary.activeCookie, session.slotId(COOKIE_B));
  assert.equal(afterSummary.keyless.state, "limited");
  assert.equal(afterSummary.entries[0].state, "limited");
  assert.equal(afterSummary.entries[1].state, "available");
  assert.equal(afterSummary.entries[1].requestsToday, 2);
});

test("popup uploads .env through the real popup DOM, renders masked slots and limits, and clears the pool", async () => {
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5000,
      MIN_SPACING_MS: 1,
      MAX_SPACING_MS: 2,
      KEYLESS_PROBE_MS: 120000,
      MAX_KEYLESS_PROBE_MS: 120000,
      ACCOUNT_PROBE_MS: 120000,
      MAX_ACCOUNT_PROBE_MS: 120000,
    },
  });
  const { JSDOM } = loadJsdom();
  const dom = new JSDOM(popupHtml, {
    url: "https://extension.test/popup.html",
    runScripts: "outside-only",
    pretendToBeVisual: true,
  });
  const { window } = dom;
  const intervals = [];
  const originalSetInterval = window.setInterval.bind(window);
  window.setInterval = (...args) => {
    const id = originalSetInterval(...args);
    intervals.push(id);
    return id;
  };
  window.chrome = {
    runtime: {
      sendMessage(message, callback) {
        Promise.resolve(bg.callBg(message)).then((response) => {
          if (typeof callback === "function") callback(response);
        });
      },
    },
    cookies: {
      async getAll() {
        return [];
      },
    },
  };
  window.fetch = async () => {
    throw new Error("popup must not call /users/me when no browser cookies are present");
  };

  try {
    window.eval(sessionSource);
    window.eval(popupSource);
    await window.eval("refreshPool()");

    const document = window.document;
    const status = document.getElementById("status");
    const envFile = document.getElementById("envFile");

    function upload(file) {
      Object.defineProperty(envFile, "files", { value: [file], configurable: true });
      envFile.dispatchEvent(new window.Event("change", { bubbles: true }));
    }
    function fakeFile(name, content, size) {
      return {
        name,
        size: Number.isFinite(size) ? size : Buffer.byteLength(content || ""),
        type: "",
        async text() {
          return content || "";
        },
      };
    }
    async function waitStatus(expected) {
      await waitFor(() => status.textContent === expected, 1500, "status: " + expected);
    }

    upload(fakeFile("big.env", "", 512 * 1024 + 1));
    await waitStatus("That .env file is too large.");
    assert.equal(POOL_KEY in bg.store, false);

    upload(fakeFile("other.env", "OTHER=1\n# SORSA_TOKEN=sid=ignored\n"));
    await waitStatus("No SORSA_TOKENS or SORSA_TOKEN found in that .env file.");
    assert.equal(POOL_KEY in bg.store, false);

    upload(fakeFile("bad.env", "SORSA_TOKEN=Bearer not-a-cookie\n"));
    await waitStatus("No valid Cookie header found in that .env file.");
    assert.equal(POOL_KEY in bg.store, false);

    const envText = `SORSA_TOKENS="${COOKIE_A}\\nnot-a-cookie\\n${COOKIE_B}"`;
    upload(fakeFile("my-pool.env", envText));
    await waitStatus("Imported 2 cookies from .env (1 skipped). Kept locally in this browser.");

    assert.equal(document.getElementById("poolCount").textContent, "2 cookies");
    assert.equal(document.getElementById("poolPath").textContent, "keyless");
    assert.equal(document.getElementById("poolKeyless").textContent, "not limited");
    const slotItems = [...document.querySelectorAll("#poolSlots li")];
    assert.equal(slotItems.length, 2);
    assert.equal(
      slotItems[0].querySelector("div").textContent,
      `#1 ${session.slotId(COOKIE_A)} · SORSA_TOKENS`,
    );
    assert.equal(
      slotItems[1].querySelector("div").textContent,
      `#2 ${session.slotId(COOKIE_B)} · SORSA_TOKENS`,
    );
    assert.equal(
      slotItems[0].querySelectorAll("div")[1].textContent,
      `available · ${session.maskToken(COOKIE_A)}`,
    );
    assert.equal(
      slotItems[1].querySelectorAll("div")[1].textContent,
      `available · ${session.maskToken(COOKIE_B)}`,
    );
    assert.equal(document.getElementById("poolSlots").hidden, false);

    let html = document.documentElement.outerHTML;
    for (const secret of [COOKIE_A, COOKIE_B, "ALPHA_TEST_ONLY", "BETA_TEST_ONLY", "session="]) {
      assert.equal(html.includes(secret), false, "popup DOM leaked " + secret);
    }

    bg.setFetchHandler(() => jsonResponse(429, { error: "limit" }));
    await assert.rejects(
      bg.fetchJson(SUGGEST_URL, { allowBadRequest: true }),
      (error) => error && error.rateLimited === true,
    );
    await window.eval("refreshPool()");
    await waitFor(
      () => document.getElementById("poolPath").textContent === "waiting for probe",
      1500,
      "waiting path",
    );
    assert.equal(document.getElementById("poolKeyless").textContent, "120s");
    const limitedItems = [...document.querySelectorAll("#poolSlots li")];
    assert.match(
      limitedItems[0].querySelectorAll("div")[1].textContent,
      /^limited \(http 429\) · retry in 120s · \*{8} \(\d+ chars\)$/,
    );
    assert.match(
      limitedItems[1].querySelectorAll("div")[1].textContent,
      /^limited \(http 429\) · retry in 120s · \*{8} \(\d+ chars\)$/,
    );
    assert.equal(bg.rules.size, 0);
    html = document.documentElement.outerHTML;
    for (const secret of [COOKIE_A, COOKIE_B, "ALPHA_TEST_ONLY", "BETA_TEST_ONLY"]) {
      assert.equal(html.includes(secret), false, "limited popup DOM leaked " + secret);
    }

    document.getElementById("clearPool").click();
    await waitStatus("Cookie pool cleared.");
    assert.equal(document.getElementById("poolCount").textContent, "none");
    assert.equal(document.getElementById("poolPath").textContent, "keyless");
    assert.equal(document.getElementById("poolKeyless").textContent, "—");
    assert.equal(document.getElementById("poolSlots").hidden, true);
    assert.equal(document.querySelectorAll("#poolSlots li").length, 0);
    assert.equal(POOL_KEY in bg.store, false);
    assert.equal(bg.rules.size, 0);
    assert.equal(bg.store[META_KEY].rateLimitedUntil, null);
    assert.equal(document.documentElement.outerHTML.includes("ALPHA_TEST_ONLY"), false);
  } finally {
    for (const id of intervals) window.clearInterval(id);
    dom.window.close();
  }
});

test("stale last-good scores share one histories date probe and refresh through cached account ids", async () => {
  const now = Date.now();
  const yesterday = utcDate(-1);
  const today = core.utcDayKey(now);
  const oldFetchedAt = now - 10 * 60 * 1000;
  const bg = createBackground({
    config: { PROVISIONAL_TTL_MS: 120, MAX_TRANSIENT_RETRIES: 0 },
    store: {
      "sorsa-lens:v1:alice": cachedScoreEntry("alice", { fetchedAt: oldFetchedAt, dataDate: yesterday }),
      "sorsa-lens:v1:bob": cachedScoreEntry("bob", { fetchedAt: oldFetchedAt, dataDate: yesterday, score: 66 }),
    },
  });
  let phase = "old";
  bg.setFetchHandler((url) => {
    if (/\/histories$/.test(url)) {
      return jsonResponse(200, { histories: [{ date: phase === "today" ? today + "T00:00:00Z" : yesterday, score_delta: 1 }] });
    }
    if (url === ACCOUNTS_URL + "alice-id") {
      return jsonResponse(200, { id: "alice-id", screen_name: "alice", score_value: 140, score_delta: 66, tags: ["Influencer"] });
    }
    if (url === ACCOUNTS_URL + "bob-id") {
      return jsonResponse(200, { id: "bob-id", screen_name: "bob", score_value: 140, score_delta: 74, tags: [] });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const [aliceOld, bobOld] = await Promise.all([bg.lookupHandle("alice"), bg.lookupHandle("bob")]);
  assert.equal(aliceOld.status, "ok");
  assert.equal(aliceOld.score_value, 74);
  assert.equal(aliceOld.stale, true);
  assert.equal(aliceOld.data_date, yesterday);
  assert.equal(bobOld.status, "ok");
  assert.equal(bobOld.score_value, 66);
  assert.equal(bobOld.stale, true);
  assert.equal(bobOld.data_date, yesterday);
  assert.equal(Number.isFinite(aliceOld.retryAt), true);
  assert.equal(aliceOld.retryAt, bobOld.retryAt);
  assert.equal(bg.fetchCalls.length, 1, "expected one shared histories probe");
  assert.match(bg.fetchCalls[0].url, /\/(alice|bob)-id\/histories$/);
  assert.equal(bg.fetchCalls.some((call) => call.url.includes("/suggest")), false);

  // Re-checking inside the probe TTL must not spend another request.
  const repeated = await bg.lookupHandle("alice");
  assert.equal(repeated.status, "ok");
  assert.equal(repeated.score_value, 74);
  assert.equal(repeated.stale, true);
  assert.equal(bg.fetchCalls.length, 1);

  // Once the TTL elapses and the server date flips, one shared probe is followed by cached-id account fetches only.
  phase = "today";
  await sleep(Math.max(0, aliceOld.retryAt - Date.now()) + 15);
  const refreshStartedAt = Date.now();
  const [aliceNew, bobNew] = await Promise.all([bg.lookupHandle("alice"), bg.lookupHandle("bob")]);

  for (const result of [aliceNew, bobNew]) {
    assert.equal(result.status, "ok");
    assert.equal(result.score_value, 140);
    assert.equal(result.stale, undefined);
    assert.equal(result.retryAt, undefined);
    assert.equal(core.dataDateDayKey(result.data_date), today);
  }
  const newCalls = bg.fetchCalls.slice(1);
  assert.equal(newCalls.filter((call) => /\/histories$/.test(call.url)).length, 1, "one shared probe after TTL");
  const accountCalls = newCalls.filter((call) => /\/accounts\/[^/]+$/.test(call.url)).map((call) => call.url);
  assert.deepEqual(accountCalls.sort(), [ACCOUNTS_URL + "alice-id", ACCOUNTS_URL + "bob-id"].sort());
  assert.equal(newCalls.length, 3);
  assert.equal(newCalls.some((call) => call.url.includes("/suggest") || call.url.includes("/search")), false);
  assert.equal(core.dataDateDayKey(bg.store["sorsa-lens:v1:alice"].payload.data_date), today);
  assert.equal(bg.store["sorsa-lens:v1:alice"].payload.score_value, 140);
  assert.equal(bg.store["sorsa-lens:v1:alice"].fetchedAt >= refreshStartedAt - 5, true);
  assert.equal(bg.store["sorsa-lens:v1:bob"].payload.score_value, 140);
});

test("cached handle ids persist across a background restart and skip /suggest on refresh", async () => {
  const yesterday = utcDate(-1);
  const today = core.utcDayKey(Date.now());
  const first = createBackground({ config: { PROVISIONAL_TTL_MS: 80, MAX_TRANSIENT_RETRIES: 0 } });
  first.setFetchHandler((url) => {
    if (url.includes("/suggest?query=carol")) {
      return jsonResponse(200, { accounts: [{ id: "carol-uuid", screen_name: "carol", twitter_account: false }] });
    }
    if (url === ACCOUNTS_URL + "carol-uuid") {
      return jsonResponse(200, { id: "carol-uuid", screen_name: "carol", score_value: 50, score_delta: 1, tags: [] });
    }
    if (url === ACCOUNTS_URL + "carol-uuid/histories") {
      return jsonResponse(200, { histories: [{ date: yesterday }] });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const firstRes = await first.lookupHandle("carol");
  assert.equal(firstRes.status, "ok");
  assert.equal(firstRes.stale, true);
  assert.equal(firstRes.retryAt, firstRes.fetchedAt + 80);
  assert.deepEqual(
    first.fetchCalls.map((call) => new URL(call.url).pathname),
    ["/v1/accounts/suggest", "/v1/accounts/carol-uuid", "/v1/accounts/carol-uuid/histories"],
  );
  assert.equal(first.store["sorsa-lens:handle-ids"].carol.id, "carol-uuid");

  // Let the provisional TTL pass, then boot a brand-new worker from the same persisted store.
  await sleep(100);
  const second = createBackground({ config: { PROVISIONAL_TTL_MS: 80, MAX_TRANSIENT_RETRIES: 0 }, store: first.store });
  second.setFetchHandler((url) => {
    if (url.includes("/suggest") || url.includes("/search")) {
      return jsonResponse(404, { error: "suggest/search must not be called: " + url });
    }
    if (url === ACCOUNTS_URL + "carol-uuid/histories") {
      return jsonResponse(200, { histories: [{ date: today + "T00:00:00Z" }] });
    }
    if (url === ACCOUNTS_URL + "carol-uuid") {
      return jsonResponse(200, { id: "carol-uuid", screen_name: "carol", score_value: 88, score_delta: 38, tags: [] });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const secondRes = await second.lookupHandle("carol");
  assert.equal(secondRes.status, "ok");
  assert.equal(secondRes.score_value, 88);
  assert.equal(secondRes.stale, undefined);
  assert.equal(core.dataDateDayKey(secondRes.data_date), today);
  assert.deepEqual(
    second.fetchCalls.map((call) => new URL(call.url).pathname),
    ["/v1/accounts/carol-uuid/histories", "/v1/accounts/carol-uuid"],
  );
  assert.equal(second.fetchCalls.some((call) => call.url.includes("/suggest")), false);
});

test("stale cache refresh still tries keyless first and rotates to a pool cookie after a 429", async () => {
  const now = Date.now();
  const yesterday = utcDate(-1);
  const today = core.utcDayKey(now);
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5,
      PROVISIONAL_TTL_MS: 120,
      KEYLESS_PROBE_MS: 5000,
      MAX_KEYLESS_PROBE_MS: 5000,
      ACCOUNT_PROBE_MS: 5000,
      MAX_ACCOUNT_PROBE_MS: 5000,
      MAX_TRANSIENT_RETRIES: 0,
    },
    store: {
      "sorsa-lens:v1:alice": cachedScoreEntry("alice", { fetchedAt: now - 10 * 60 * 1000, dataDate: yesterday }),
    },
  });
  const imported = await bg.callBg({ type: "IMPORT_ENV", text: envFor(COOKIE_A, COOKIE_B), fileName: "pool.env" });
  assert.equal(imported.ok, true);
  let phase = "old";
  bg.setFetchHandler((url, info) => {
    if (info.cookie === null) return jsonResponse(429, { error: "limit" });
    if (info.cookie !== COOKIE_A) return jsonResponse(404, { error: "unexpected cookie for " + url });
    if (url === ACCOUNTS_URL + "alice-id/histories") {
      return jsonResponse(200, { histories: [{ date: phase === "today" ? today + "T00:00:00Z" : yesterday }] });
    }
    if (url === ACCOUNTS_URL + "alice-id") {
      return jsonResponse(200, { id: "alice-id", screen_name: "alice", score_value: 140, score_delta: 66, tags: [] });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const stale = await bg.lookupHandle("alice");
  assert.equal(stale.status, "ok");
  assert.equal(stale.score_value, 74);
  assert.equal(stale.stale, true);
  assert.deepEqual(
    bg.fetchCalls.map((call) => ({ cookie: call.cookie, path: new URL(call.url).pathname })),
    [
      { cookie: null, path: "/v1/accounts/alice-id/histories" },
      { cookie: COOKIE_A, path: "/v1/accounts/alice-id/histories" },
    ],
  );
  const summary = cloneJson((await bg.callBg({ type: "GET_COOKIE_POOL" })).pool);
  assert.equal(summary.keyless.state, "limited");
  assert.equal(summary.pathInUse, "account");
  assert.equal(summary.activeCookie, session.slotId(COOKIE_A));

  phase = "today";
  await sleep(Math.max(0, stale.retryAt - Date.now()) + 15);
  const refreshed = await bg.lookupHandle("alice");
  assert.equal(refreshed.status, "ok");
  assert.equal(refreshed.score_value, 140);
  assert.equal(refreshed.stale, undefined);
  assert.equal(core.dataDateDayKey(refreshed.data_date), today);
  assert.deepEqual(
    bg.fetchCalls.slice(2).map((call) => ({ cookie: call.cookie, path: new URL(call.url).pathname })),
    [
      { cookie: COOKIE_A, path: "/v1/accounts/alice-id/histories" },
      { cookie: COOKIE_A, path: "/v1/accounts/alice-id" },
    ],
  );
  assert.equal(JSON.stringify(summary).includes("ALPHA_TEST_ONLY"), false);
  assert.equal(JSON.stringify(refreshed).includes("ALPHA_TEST_ONLY"), false);
});

test("stale cache keeps last-good during cooldown and network errors, while uncached handles still return rate_limited", async () => {
  const now = Date.now();
  const yesterday = utcDate(-1);
  const bg = createBackground({
    config: {
      FIRST_429_RETRY_MS: 5,
      BLOCK_COOLDOWN_MS: 400,
      MAX_BLOCK_COOLDOWN_MS: 400,
      PROVISIONAL_TTL_MS: 1000,
      MAX_TRANSIENT_RETRIES: 0,
    },
    store: {
      "sorsa-lens:v1:alice": cachedScoreEntry("alice", { fetchedAt: now - 10 * 60 * 1000, dataDate: yesterday }),
      [META_KEY]: { rateLimitedUntil: null },
    },
  });
  bg.setFetchHandler(() => jsonResponse(429, { error: "limit" }));

  const limited = await bg.lookupHandle("alice");
  assert.equal(limited.status, "ok");
  assert.equal(limited.score_value, 74);
  assert.equal(limited.stale, true);
  assert.equal(limited.data_date, yesterday);
  await waitFor(
    () => bg.store[META_KEY] && Number.isFinite(bg.store[META_KEY].rateLimitedUntil),
    500,
    "cooldown meta",
  );
  const retryAt = bg.store[META_KEY].rateLimitedUntil;
  assert.equal(limited.retryAt, retryAt);
  assert.equal(bg.fetchCalls.length, 2);
  assert.match(bg.fetchCalls[0].url, /\/alice-id\/histories$/);

  const callsDuring = bg.fetchCalls.length;
  const stillStale = await bg.lookupHandle("alice");
  assert.equal(stillStale.status, "ok");
  assert.equal(stillStale.score_value, 74);
  assert.equal(stillStale.stale, true);
  assert.equal(stillStale.retryAt, retryAt);
  assert.equal(bg.fetchCalls.length, callsDuring);

  const blocked = await bg.lookupHandle("dave");
  assert.equal(blocked.status, "rate_limited");
  assert.equal(blocked.retryAt, retryAt);
  assert.equal(blocked.score_value, undefined);
  assert.equal(bg.fetchCalls.length, callsDuring);

  // After the cooldown, a failed probe still preserves the stale last-good score.
  await sleep(Math.max(0, retryAt - Date.now()) + 12);
  bg.setFetchHandler(() => {
    throw new Error("offline");
  });
  const errored = await bg.lookupHandle("alice");
  assert.equal(errored.status, "ok");
  assert.equal(errored.score_value, 74);
  assert.equal(errored.stale, true);
  assert.equal(errored.retryAt > Date.now(), true);
  assert.equal(bg.fetchCalls.length, callsDuring + 1);

  // An uncached handle that hits 429 has no last-good to keep: it must stay rate_limited with the cooldown time.
  const fresh = createBackground({
    config: { FIRST_429_RETRY_MS: 2, BLOCK_COOLDOWN_MS: 300, MAX_BLOCK_COOLDOWN_MS: 300, MAX_TRANSIENT_RETRIES: 0 },
  });
  fresh.setFetchHandler(() => jsonResponse(429, { error: "limit" }));
  const freshLimited = await fresh.lookupHandle("dave");
  await waitFor(
    () => fresh.store[META_KEY] && Number.isFinite(fresh.store[META_KEY].rateLimitedUntil),
    500,
    "fresh cooldown meta",
  );
  assert.equal(freshLimited.status, "rate_limited");
  assert.equal(freshLimited.retryAt, fresh.store[META_KEY].rateLimitedUntil);
  assert.equal(freshLimited.score_value, undefined);
});

test("a later no_score or no_profile keeps the cached last-good score and does not overwrite the cache", async () => {
  const now = Date.now();
  const yesterday = utcDate(-1);
  const today = core.utcDayKey(now) + "T00:00:00Z";
  const oldFetchedAt = now - 10 * 60 * 1000;
  const bg = createBackground({
    config: { PROVISIONAL_TTL_MS: 5000, MAX_TRANSIENT_RETRIES: 0 },
    store: {
      "sorsa-lens:v1:alice": cachedScoreEntry("alice", { fetchedAt: oldFetchedAt, dataDate: yesterday, score: 140 }),
      "sorsa-lens:v1:bob": cachedScoreEntry("bob", { fetchedAt: oldFetchedAt, dataDate: yesterday, score: 88 }),
      "sorsa-lens:handle-ids": {
        alice: { id: "alice-id", screen_name: "alice", updatedAt: now - 1000 },
        bob: { id: "bob-id", screen_name: "bob", updatedAt: now - 1000 },
      },
    },
  });
  bg.setFetchHandler((url) => {
    if (/\/histories$/.test(url)) {
      return jsonResponse(200, { histories: [{ date: today, score_delta: null }] });
    }
    if (url === ACCOUNTS_URL + "alice-id") {
      return jsonResponse(200, { id: "alice-id", screen_name: "alice", score_value: null, score_delta: null, tags: [] });
    }
    if (url === ACCOUNTS_URL + "bob-id") {
      return jsonResponse(404, { error: "missing" });
    }
    if (url.includes("/suggest?query=bob")) {
      return jsonResponse(200, { accounts: [] });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const alice = await bg.lookupHandle("alice");
  assert.equal(alice.status, "ok");
  assert.equal(alice.score_value, 140);
  assert.equal(alice.stale, true);
  assert.equal(alice.data_date, yesterday);
  assert.equal(alice.retryAt > Date.now(), true);
  assert.equal(bg.store["sorsa-lens:v1:alice"].payload.score_value, 140);
  assert.equal(bg.store["sorsa-lens:v1:alice"].payload.status, "ok");
  assert.equal(bg.store["sorsa-lens:v1:alice"].fetchedAt, oldFetchedAt);
  assert.deepEqual(
    bg.fetchCalls.map((call) => new URL(call.url).pathname),
    ["/v1/accounts/alice-id/histories", "/v1/accounts/alice-id"],
  );

  // The server date is now known to be current, so bob goes straight to /accounts/bob-id, then /suggest.
  const bob = await bg.lookupHandle("bob");
  assert.equal(bob.status, "ok");
  assert.equal(bob.score_value, 88);
  assert.equal(bob.stale, true);
  assert.equal(bob.data_date, yesterday);
  assert.equal(bg.store["sorsa-lens:v1:bob"].payload.score_value, 88);
  assert.equal(bg.store["sorsa-lens:v1:bob"].fetchedAt, oldFetchedAt);
  assert.deepEqual(
    bg.fetchCalls.slice(2).map((call) => new URL(call.url).pathname),
    ["/v1/accounts/bob-id", "/v1/accounts/suggest"],
  );
  assert.equal(bg.fetchCalls.some((call) => call.url.includes("/search")), false);
});

test("fresh no_profile and no_score responses without data_date get retryAt without stale", async () => {
  const bg = createBackground({ config: { PROVISIONAL_TTL_MS: 7000, MAX_TRANSIENT_RETRIES: 0 } });
  bg.setFetchHandler((url) => {
    if (url.includes("/suggest?query=budihari_999")) {
      return jsonResponse(200, {
        accounts: [
          { id: "00000000-0000-0000-0000-000000000000", screen_name: "budihari_999", name: "Budi", twitter_account: true },
        ],
      });
    }
    if (url.includes("/suggest?query=noscore")) {
      return jsonResponse(200, { accounts: [{ id: "noscore-id", screen_name: "noscore", twitter_account: false }] });
    }
    if (url === ACCOUNTS_URL + "noscore-id") {
      return jsonResponse(200, { id: "noscore-id", screen_name: "noscore", score_value: null, tags: [] });
    }
    if (url === ACCOUNTS_URL + "noscore-id/histories") {
      return jsonResponse(404, { error: "none" });
    }
    return jsonResponse(404, { error: "unexpected " + url });
  });

  const noProfile = await bg.lookupHandle("budihari_999");
  assert.equal(noProfile.status, "no_profile");
  assert.equal(noProfile.stale, undefined);
  assert.equal(noProfile.retryAt, noProfile.fetchedAt + 7000);
  assert.equal(bg.fetchCalls.some((call) => call.url.includes("/search")), false);

  const noScore = await bg.lookupHandle("noscore");
  assert.equal(noScore.status, "no_score");
  assert.equal(noScore.score_value, null);
  assert.equal(noScore.stale, undefined);
  assert.equal(noScore.retryAt, noScore.fetchedAt + 7000);
});
