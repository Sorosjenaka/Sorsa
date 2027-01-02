const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const core = require("../../extension/lib/core.js");
const selectors = require("../../extension/lib/selectors.js");

function loadJsdom() {
  const roots = [
    path.join(__dirname, ".."),
    path.join(__dirname, "../.."),
  ];
  return require(require.resolve("jsdom", { paths: roots }));
}

function installDom(html, extraSettings, extraStorage) {
  const { JSDOM } = loadJsdom();
  const dom = new JSDOM(`<!doctype html><html><body>${html}</body></html>`, {
    url: "https://x.com/home",
    pretendToBeVisual: true,
  });
  const { window } = dom;
  globalThis.window = window;
  globalThis.document = window.document;
  globalThis.MutationObserver = window.MutationObserver;
  globalThis.IntersectionObserver = undefined;
  globalThis.Node = window.Node;
  globalThis.requestAnimationFrame = (cb) => setTimeout(cb, 0);
  const storageData = JSON.parse(JSON.stringify(extraStorage || {}));
  const clone = (value) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));
  globalThis.chrome = {
    runtime: {
      lastError: null,
      sendMessage(message, callback) {
        if (message.type === "GET_SETTINGS") {
          callback({
            ok: true,
            settings: { showTags: true, showDelta: true, showMentions: false, ...(extraSettings || {}) },
          });
          return;
        }
        if (message.type === "LOOKUP") {
          const handle = message.handle;
          const tagged = handle === "alice";
          callback({
            ok: true,
            result: {
              handle,
              status: "ok",
              score_value: tagged ? 584 : 125,
              score_delta: tagged ? 7.9 : 2.8,
              tags: tagged ? ["Infrastructure"] : [],
              tier: "Credible",
            },
          });
          return;
        }
        callback({ ok: false });
      },
    },
    storage: {
      local: {
        async get(key) {
          if (key === null || key === undefined) return clone(storageData);
          if (typeof key === "string") return { [key]: clone(storageData[key]) };
          if (Array.isArray(key)) {
            const out = {};
            for (const item of key) {
              if (item in storageData) out[item] = clone(storageData[item]);
            }
            return out;
          }
          return {};
        },
        async set(items) {
          for (const [key, value] of Object.entries(items || {})) storageData[key] = clone(value);
        },
        async remove(keys) {
          for (const key of Array.isArray(keys) ? keys : [keys]) delete storageData[key];
        },
      },
      onChanged: { addListener() {} },
    },
  };
  dom.storageData = storageData;
  return dom;
}

function utcDay(offsetDays = 0) {
  return new Date(Date.now() + offsetDays * 24 * 60 * 60 * 1000).toISOString().slice(0, 10);
}

function cachedPayload(handle, options = {}) {
  const score = options.score === undefined ? 74 : options.score;
  return {
    handle,
    status: options.status || "ok",
    score_value: score,
    score_delta: options.scoreDelta === undefined ? null : options.scoreDelta,
    tags: options.tags || [],
    tier: options.tier || "Unknown",
    data_date: options.dataDate === undefined ? utcDay(-1) + "T00:00:00Z" : options.dataDate,
    fetchedAt: options.fetchedAt,
  };
}

async function waitFor(predicate, timeoutMs) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error("timed out");
}

test("badge labels cover tagged and number-only variants", () => {
  assert.equal(
    core.badgeLabel(
      { status: "ok", score_value: 584, score_delta: 7.9, tags: ["Infrastructure"] },
      { showTags: true, showDelta: true },
    ),
    "584 +7.9 Infrastructure",
  );
  assert.equal(
    core.badgeLabel(
      { status: "ok", score_value: 125, score_delta: 2.8, tags: [] },
      { showTags: true, showDelta: true },
    ),
    "125 +2.8",
  );
  assert.equal(core.badgeLabel({ status: "no_profile" }, {}), "no Sorsa");
  assert.equal(core.badgeLabel({ status: "rate_limited" }, {}), "Sorsa limit");
  assert.equal(core.badgeLabel({ status: "error" }, {}), "Sorsa ?");
});

test("inline selectors skip editors, and composer mentions are found separately", () => {
  const dom = installDom(`
    <div data-testid="tweetTextarea_0" role="textbox" contenteditable="true">
      <span>@alice</span>
    </div>
    <div class="DraftEditor-root"><span>@bob</span></div>
    <div data-testid="dmComposerTextInput" contenteditable="true"><a href="/carol">@carol</a></div>
    <textarea>@dave</textarea>
    <div data-testid="User-Name"><a href="/erin">@erin</a></div>
  `);
  const { document } = dom.window;
  assert.equal(selectors.isEditableContext(document.querySelector("[data-testid='tweetTextarea_0'] span")), true);
  assert.equal(selectors.isEditableContext(document.querySelector(".DraftEditor-root span")), true);
  assert.equal(selectors.isEditableContext(document.querySelector("[data-testid='dmComposerTextInput'] a")), true);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "alice"), false);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "bob"), false);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "carol"), false);
  const profile = selectors.findHandleTargets(document.querySelector("[data-testid='User-Name']"));
  assert.equal(profile.length, 1);
  assert.equal(profile[0].handle, "erin");
  const mentions = selectors.findComposerMentions(document).map((item) => item.handle);
  assert.equal(mentions.includes("alice"), true);
  assert.equal(mentions.includes("bob"), true);
  assert.equal(mentions.includes("carol"), true);
});

test("copied tweet text excludes tagged and number-only badges", async () => {
  const dom = installDom(`
    <article id="tagged">
      <div data-testid="User-Name"><a href="/alice">@alice</a></div>
      <div data-testid="tweetText">hello from alice</div>
    </article>
    <article id="plain">
      <div data-testid="User-Name"><a href="/bob">@bob</a></div>
      <div data-testid="tweetText">hello from bob</div>
    </article>
    <div data-testid="tweetTextarea_0" role="textbox" contenteditable="true">
      <span>@alice</span> draft mention
    </div>
  `);
  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");
  const { document, window } = dom.window;
  await waitFor(() => document.querySelectorAll(".sorsa-lens-badge").length >= 2, 2000);

  const badges = [...document.querySelectorAll(".sorsa-lens-badge")].filter(
    (badge) => !badge.closest(".sorsa-lens-composer-scores"),
  );
  assert.equal(badges.length, 2);
  for (const badge of badges) {
    assert.equal(badge.textContent, "");
    assert.equal(badge.getAttribute("contenteditable"), "false");
    assert.equal(badge.previousElementSibling.matches("a[href]"), true);
  }
  const tagged = badges.find((badge) => badge.dataset.sorsaLensFor === "alice");
  const plain = badges.find((badge) => badge.dataset.sorsaLensFor === "bob");
  assert.equal(tagged.dataset.label, "584 +7.9 Infrastructure");
  assert.equal(plain.dataset.label, "125 +2.8");

  for (const id of ["tagged", "plain"]) {
    const article = document.getElementById(id);
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(article);
    selection.removeAllRanges();
    selection.addRange(range);
    const copied = selection.toString();
    assert.equal(copied.includes("584"), false, copied);
    assert.equal(copied.includes("+7.9"), false, copied);
    assert.equal(copied.includes("Infrastructure"), false, copied);
    assert.equal(copied.includes("125"), false, copied);
    assert.equal(copied.includes("+2.8"), false, copied);
    assert.match(copied, /hello from/);
  }

  const composer = document.querySelector("[data-testid='tweetTextarea_0']");
  const composerText = composer.textContent;
  await waitFor(() => document.querySelector(".sorsa-lens-composer-scores .sorsa-lens-badge"), 2000);
  assert.equal(composer.textContent, composerText);
  assert.equal(composer.querySelector(".sorsa-lens-badge"), null);
  assert.equal(composer.querySelector(".sorsa-lens-composer-scores"), null);
  const overlay = document.querySelector(".sorsa-lens-composer-scores");
  assert.equal(composer.contains(overlay), false);
  const overlayBadge = overlay.querySelector(".sorsa-lens-badge");
  assert.equal(overlayBadge.dataset.sorsaLensFor, "alice");
  assert.equal(overlayBadge.dataset.label, "584 +7.9 Infrastructure");
  assert.equal(overlayBadge.textContent, "");

  const composerSelection = window.getSelection();
  const composerRange = document.createRange();
  composerRange.selectNodeContents(composer);
  composerSelection.removeAllRanges();
  composerSelection.addRange(composerRange);
  const composerCopy = composerSelection.toString();
  assert.equal(composerCopy.includes("@alice"), true);
  assert.equal(composerCopy.includes("584"), false, composerCopy);
  assert.equal(composerCopy.includes("Infrastructure"), false, composerCopy);
});

test("selectors handle BiDi marks, typeahead rows, bio mentions, and in-place DOM recycling", async () => {
  const dom = installDom(`
    <div data-testid="UserName"><span>\u200e@alice\u200f</span></div>
    <div data-testid="TypeaheadUser"><span>\u2066@bob\u2069</span></div>
    <div data-testid="UserDescription">Founder of <a href="/carol">@carol</a></div>
    <div data-testid="UserCell" id="recycled">
      <a href="/alice" id="display">Alice (@other)</a>
      <a href="/alice" id="handleLink">@alice</a>
    </div>
  `, { showMentions: true });
  const { document } = dom.window;
  assert.equal(selectors.exactAtText(document.querySelector("[data-testid='UserName'] span")), "alice");
  assert.equal(selectors.exactAtText(document.querySelector("[data-testid='TypeaheadUser'] span")), "bob");

  const cellTargets = selectors.findHandleTargets(document.getElementById("recycled"));
  assert.deepEqual(
    cellTargets.map((t) => ({ id: t.element.id, handle: t.handle })),
    [{ id: "handleLink", handle: "alice" }],
  );

  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");

  await waitFor(() => document.querySelectorAll(".sorsa-lens-badge").length >= 4, 2000);
  const link = document.getElementById("handleLink");
  assert.equal(link.nextElementSibling.dataset.sorsaLensFor, "alice");

  // Simulate X virtualized list recycling: update href and text in-place without adding DOM nodes
  link.setAttribute("href", "/bob");
  link.textContent = "@bob";
  await waitFor(
    () => link.nextElementSibling && link.nextElementSibling.dataset.sorsaLensFor === "bob",
    2000,
  );
  assert.equal(link.nextElementSibling.dataset.label, "125 +2.8");
});

test("concatenated UserCell anchors, nested quote mentions, and React badge removals stay badged", async () => {
  const dom = installDom(`
    <div data-testid="UserCell" id="concatCell">
      <a href="/alice" id="concatLink"><div><span>Alice Smith</span></div><div><span>@alice</span></div></a>
    </div>
    <article id="quoteCard">
      <a href="/bob/status/123" id="outerLink">
        <div data-testid="User-Name"><span id="quotedHandle">@alice</span></div>
      </a>
    </article>
  `);
  const { document } = dom.window;
  const concatLink = document.getElementById("concatLink");
  assert.equal(selectors.anchorContainsHandle(concatLink, "alice"), true);
  assert.equal(selectors.anchorContainsHandle(concatLink, "other"), false);
  assert.equal(selectors.badgeHost(document.getElementById("quotedHandle")).id, "quotedHandle");

  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");

  await waitFor(
    () =>
      concatLink.nextElementSibling &&
      concatLink.nextElementSibling.dataset.sorsaLensFor === "alice" &&
      document.getElementById("quotedHandle").nextElementSibling &&
      document.getElementById("quotedHandle").nextElementSibling.dataset.sorsaLensFor === "alice",
    2000,
  );

  // Simulate another DOM mutation inside the quote card; badge on @alice inside /bob/status/123 must survive
  const tick = document.createElement("span");
  tick.textContent = "1m";
  document.getElementById("outerLink").appendChild(tick);
  await new Promise((resolve) => setTimeout(resolve, 250));
  assert.equal(document.getElementById("quotedHandle").nextElementSibling.dataset.sorsaLensFor, "alice");

  // Simulate X React externally removing our badge sibling; content.js must re-attach it automatically
  concatLink.nextElementSibling.remove();
  await waitFor(
    () => concatLink.nextElementSibling && concatLink.nextElementSibling.dataset.sorsaLensFor === "alice",
    2000,
  );
});

test("background worker skips /search for non-truncated placeholders and keeps score if /histories fails", async () => {
  const fs = require("node:fs");
  const vm = require("node:vm");
  const bgSource = fs.readFileSync(path.join(__dirname, "../../extension/background.js"), "utf8");
  const store = {};
  const fetchedUrls = [];
  let listener = null;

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
            if (key === null) return { ...store };
            return { [key]: store[key] };
          },
          async set(obj) {
            Object.assign(store, obj);
          },
          async remove(keys) {
            for (const k of Array.isArray(keys) ? keys : [keys]) delete store[k];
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
    },
    async fetch(url) {
      fetchedUrls.push(url);
      if (url.includes("/suggest?query=budi_999")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              accounts: [
                { id: "00000000-0000-0000-0000-000000000000", screen_name: "budi_999", name: "Budi", twitter_account: true },
              ],
            };
          },
        };
      }
      if (url.includes("/suggest?query=alice")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              accounts: [{ id: "alice-id", screen_name: "alice", twitter_account: false }],
            };
          },
        };
      }
      if (url.endsWith("/alice-id")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              id: "alice-id",
              screen_name: "alice",
              name: "Alice",
              score_value: 742.1,
              score_delta: 4.2,
              tags: ["Influencer"],
            };
          },
        };
      }
      if (url.endsWith("/alice-id/histories")) {
        return {
          ok: false,
          status: 500,
          headers: { get: () => null },
          async text() {
            return "internal error";
          },
        };
      }
      throw new Error("unexpected fetch: " + url);
    },
  };
  sandbox.self = sandbox;
  sandbox.SorsaLensCore = core;
  sandbox.SORSA_BG_CONFIG = { MIN_SPACING_MS: 20, FIRST_429_RETRY_MS: 50, BURST_LIMIT: 20, BURST_WINDOW_MS: 1000 };
  vm.runInNewContext(bgSource, sandbox);

  const callBg = (message) =>
    new Promise((resolve) => {
      listener(message, {}, resolve);
    });

  const placeholderRes = await callBg({ type: "LOOKUP", handle: "budi_999", priority: "high" });
  assert.equal(placeholderRes.ok, true);
  assert.equal(placeholderRes.result.status, "no_profile");
  assert.equal(fetchedUrls.some((u) => u.includes("/search")), false);

  const aliceRes = await callBg({ type: "LOOKUP", handle: "alice", priority: "high" });
  assert.equal(aliceRes.ok, true);
  assert.equal(aliceRes.result.status, "ok");
  assert.equal(aliceRes.result.score_value, 742.1);
  assert.equal(aliceRes.result.score_delta, 4.2);
});

test("background worker pauses politely on 429 and prioritizes high over low requests", async () => {
  const fs = require("node:fs");
  const vm = require("node:vm");
  const bgSource = fs.readFileSync(path.join(__dirname, "../../extension/background.js"), "utf8");
  const store = {};
  const suggestOrder = [];
  let rateLimitHits = 0;
  let historiesHits = 0;
  let listener = null;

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
            if (key === null) return { ...store };
            return { [key]: store[key] };
          },
          async set(obj) {
            Object.assign(store, obj);
          },
          async remove(keys) {
            for (const k of Array.isArray(keys) ? keys : [keys]) delete store[k];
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
    },
    async fetch(url) {
      const m = url.match(/\/suggest\?query=([^&]+)/);
      if (m) {
        const h = decodeURIComponent(m[1]);
        if (h === "flaky" && rateLimitHits === 0) {
          rateLimitHits += 1;
          return {
            ok: false,
            status: 429,
            headers: { get: (name) => (name.toLowerCase() === "retry-after" ? "1" : null) },
            async text() {
              return "rate limited";
            },
          };
        }
        suggestOrder.push(h);
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              accounts: [{ id: h + "-id", screen_name: h, twitter_account: false }],
            };
          },
        };
      }
      if (url.includes("/search?query=x")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              id: "x-id",
              screen_name: "X",
              score_value: 3347.74,
              score_delta: 0.5,
              tags: ["Project"],
            };
          },
        };
      }
      const idMatch = url.match(/\/accounts\/([^/?]+)$/);
      if (idMatch) {
        const handle = idMatch[1].replace(/-id$/, "");
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              id: idMatch[1],
              screen_name: handle,
              score_value: 500,
              score_delta: 1.0,
              tags: ["Influencer"],
            };
          },
        };
      }
      if (url.endsWith("/histories")) {
        historiesHits += 1;
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return {
              histories: [{ date: "2027-01-01T00:00:00Z", score_delta: 1.0 }],
            };
          },
        };
      }
      throw new Error("unexpected fetch: " + url);
    },
  };
  sandbox.self = sandbox;
  sandbox.SorsaLensCore = core;
  sandbox.SORSA_BG_CONFIG = { MIN_SPACING_MS: 20, FIRST_429_RETRY_MS: 50, BURST_LIMIT: 20, BURST_WINDOW_MS: 1000 };
  vm.runInNewContext(bgSource, sandbox);

  const callBg = (message) =>
    new Promise((resolve) => {
      listener(message, {}, resolve);
    });

  // Queue flaky (triggers 429 once), two low-priority mentions, and a high-priority author
  const results = await Promise.all([
    callBg({ type: "LOOKUP", handle: "flaky", priority: "high" }),
    callBg({ type: "LOOKUP", handle: "low1", priority: "low" }),
    callBg({ type: "LOOKUP", handle: "low2", priority: "low" }),
    callBg({ type: "LOOKUP", handle: "urgent", priority: "high" }),
  ]);

  assert.equal(rateLimitHits, 1);
  for (const res of results) {
    assert.equal(res.ok, true);
    assert.equal(res.result.status, "ok");
    assert.equal(res.result.score_value, 500);
  }
  assert.equal(historiesHits <= 1, true, `expected <=1 histories call, got ${historiesHits}`);
  assert.equal(suggestOrder.indexOf("urgent") < suggestOrder.indexOf("low2"), true, String(suggestOrder));

  const xRes = await callBg({ type: "LOOKUP", handle: "x", priority: "high" });
  assert.equal(xRes.ok, true);
  assert.equal(xRes.result.status, "ok");
  assert.equal(xRes.result.score_value, 3347.74);
});

test("background worker enforces 30s burst guard and fails fast on sustained 429 while serving cache", async () => {
  const fs = require("node:fs");
  const vm = require("node:vm");
  const bgSource = fs.readFileSync(path.join(__dirname, "../../extension/background.js"), "utf8");
  const store = {};
  const fetchTimes = [];
  let force429 = false;
  let listener = null;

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
    SORSA_BG_CONFIG: {
      MAX_CONCURRENCY: 1,
      MIN_SPACING_MS: 15,
      BURST_LIMIT: 4,
      LOW_PRIORITY_BURST_CAP: 3,
      BURST_WINDOW_MS: 240,
      FIRST_429_RETRY_MS: 20,
      BLOCK_COOLDOWN_MS: 300,
      MAX_BLOCK_COOLDOWN_MS: 600,
    },
    chrome: {
      storage: {
        local: {
          async get(key) {
            if (key === null) return { ...store };
            return { [key]: store[key] };
          },
          async set(obj) {
            Object.assign(store, obj);
          },
          async remove(keys) {
            for (const k of Array.isArray(keys) ? keys : [keys]) delete store[k];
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
    },
    async fetch(url) {
      fetchTimes.push(Date.now());
      if (force429) {
        return {
          ok: false,
          status: 429,
          headers: { get: () => null },
          async text() {
            return '{"error":"Too many requests"}';
          },
        };
      }
      if (url.includes("/suggest?query=")) {
        const h = decodeURIComponent(url.split("query=")[1]);
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return { accounts: [{ id: h + "-id", screen_name: h, twitter_account: false }] };
          },
        };
      }
      if (url.endsWith("/histories")) {
        return {
          ok: true,
          status: 200,
          headers: { get: () => null },
          async json() {
            return { histories: [{ date: "2027-01-01T00:00:00Z", score_delta: 1.0 }] };
          },
        };
      }
      const h = url.split("/").pop().replace(/-id$/, "");
      return {
        ok: true,
        status: 200,
        headers: { get: () => null },
        async json() {
          return { id: h + "-id", screen_name: h, score_value: 600, score_delta: 1.0, tags: ["Influencer"] };
        },
      };
    },
  };
  sandbox.self = sandbox;
  sandbox.SorsaLensCore = core;
  vm.runInNewContext(bgSource, sandbox);

  const callBg = (message) => new Promise((resolve) => listener(message, {}, resolve));

  // 3 handles = ~7 requests; with BURST_LIMIT=4 per 240ms, the 5th request must wait past the window
  const okBatch = await Promise.all([
    callBg({ type: "LOOKUP", handle: "u1", priority: "high" }),
    callBg({ type: "LOOKUP", handle: "u2", priority: "high" }),
    callBg({ type: "LOOKUP", handle: "u3", priority: "high" }),
  ]);
  for (const r of okBatch) assert.equal(r.result.status, "ok");
  assert.equal(fetchTimes.length >= 5, true);
  assert.equal(fetchTimes[4] - fetchTimes[0] >= 220, true, `burst guard did not delay 5th fetch: ${fetchTimes}`);

  // Sustained 429: queued lookups fail fast with rate_limited (not silent hang), while cached u1 still succeeds
  force429 = true;
  const [lim1, lim2, cachedU1] = await Promise.all([
    callBg({ type: "LOOKUP", handle: "blocked1", priority: "high" }),
    callBg({ type: "LOOKUP", handle: "blocked2", priority: "high" }),
    callBg({ type: "LOOKUP", handle: "u1", priority: "high" }),
  ]);
  assert.equal(lim1.ok, true);
  assert.equal(lim1.result.status, "rate_limited");
  assert.equal(lim2.result.status, "rate_limited");
  assert.equal(cachedU1.result.status, "ok");
  assert.equal(cachedU1.result.score_value, 600);
  assert.equal(store["sorsa-lens:meta"].rateLimitedUntil > Date.now(), true);

  // After cooldown expires, new lookups automatically succeed again
  force429 = false;
  await new Promise((resolve) => setTimeout(resolve, 350));
  const recovered = await callBg({ type: "LOOKUP", handle: "after_cooldown", priority: "high" });
  assert.equal(recovered.ok, true);
  assert.equal(recovered.result.status, "ok");
  assert.equal(recovered.result.score_value, 600);
});

test("content script defers off-screen/hidden lookups via IntersectionObserver and skips bio mentions by default", async () => {
  const dom = installDom(`
    <div data-testid="UserCell"><a href="/alice" id="primaryUser">@alice</a></div>
    <div data-testid="UserDescription">Partner <a href="/bob" id="bioMention">@bob</a></div>
  `);
  const { document } = dom.window;
  const lookedUp = [];
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookedUp.push(message.handle);
      callback({
        ok: true,
        result: { handle: message.handle, status: "ok", score_value: 700, score_delta: 2, tags: ["Influencer"], tier: "Credible" },
      });
      return;
    }
    callback({ ok: false });
  };

  let ioCallback = null;
  const observed = new Set();
  globalThis.IntersectionObserver = class {
    constructor(cb) {
      ioCallback = cb;
    }
    observe(el) {
      observed.add(el);
    }
    unobserve(el) {
      observed.delete(el);
    }
    disconnect() {
      observed.clear();
    }
  };

  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");

  await new Promise((resolve) => setTimeout(resolve, 260));
  // Nothing looked up yet because primaryUser has not entered viewport, and bioMention is skipped by default
  assert.deepEqual(lookedUp, []);
  const primaryUser = document.getElementById("primaryUser");
  assert.equal(observed.has(primaryUser), true);
  assert.equal(observed.has(document.getElementById("bioMention")), false);

  // Bring primaryUser into viewport -> settles after 180ms and fetches ONLY alice
  ioCallback([{ target: primaryUser, isIntersecting: true }]);
  await waitFor(
    () => primaryUser.nextElementSibling && primaryUser.nextElementSibling.dataset.sorsaLensFor === "alice",
    2000,
  );
  assert.deepEqual(lookedUp, ["alice"]);
});

test("content script retries rate-limited badges immediately when the cookie pool changes", async () => {
  const dom = installDom(`
    <div data-testid="UserCell"><a href="/alice" id="poolRetryAlice">@alice</a></div>
  `);
  const { document } = dom.window;
  let lookupCount = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({
        ok: true,
        settings: { showTags: true, showDelta: true, showMentions: false },
      });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      if (lookupCount === 1) {
        callback({
          ok: true,
          result: {
            handle: "alice",
            status: "rate_limited",
            retryAt: Date.now() + 60_000,
            error: "Sorsa pool cooling down",
          },
        });
        return;
      }
      callback({
        ok: true,
        result: {
          handle: "alice",
          status: "ok",
          score_value: 734,
          score_delta: 2.1,
          tags: [],
          tier: "Credible",
        },
      });
      return;
    }
    callback({ ok: false });
  };

  let storageListener = null;
  globalThis.chrome.storage.onChanged.addListener = (listener) => {
    storageListener = listener;
  };

  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");

  await waitFor(
    () => {
      const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
      return badge && badge.dataset.status === "rate_limited";
    },
    2000,
    "initial rate-limited badge",
  );
  assert.equal(lookupCount, 1);
  const limitedBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(limitedBadge.dataset.label, "Sorsa limit");

  // Unrelated storage events must not trigger an immediate rescan/lookup.
  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 200 },
      },
    },
    "sync",
  );
  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 100, lastDataDate: "2027-01-01" },
      },
    },
    "local",
  );
  await new Promise((resolve) => setTimeout(resolve, 260));
  assert.equal(lookupCount, 1);
  assert.equal(
    document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']").dataset.status,
    "rate_limited",
  );

  // A real local pool change clears the rate-limited badge and retries without waiting 60s.
  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 200 },
      },
    },
    "local",
  );

  await waitFor(
    () => {
      const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
      return badge && badge.dataset.status === "ok" && badge.dataset.label === "734 +2.1";
    },
    2000,
    "retried ok badge",
  );
  assert.equal(lookupCount, 2);
  const badges = document.querySelectorAll(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(badges.length, 1);
  assert.equal(badges[0].dataset.status, "ok");
});

function loadContent(config) {
  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  if (config) globalThis.SORSA_CONTENT_CONFIG = config;
  else delete globalThis.SORSA_CONTENT_CONFIG;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");
}

test("content script renders stale local cache immediately, then refreshes with one deferred lookup", async () => {
  const fetchedAt = Date.now() - 10 * 60 * 1000;
  const yesterday = utcDay(-1) + "T00:00:00Z";
  const today = utcDay(0);
  const dom = installDom(
    `<div data-testid="UserCell"><a href="/alice" id="swrAlice">@alice</a></div>`,
    null,
    {
      "sorsa-lens:v1:alice": {
        fetchedAt,
        payload: cachedPayload("alice", { score: 74, dataDate: yesterday }),
      },
    },
  );
  const { document } = dom.window;
  let lookupCount = 0;
  let pendingLookup = null;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      pendingLookup = callback;
      return;
    }
    callback({ ok: false });
  };

  loadContent({ PROVISIONAL_TTL_MS: 5000 });

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "74";
  }, 2000);
  const staleBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(staleBadge.dataset.status, "ok");
  assert.equal(staleBadge.dataset.label, "74");
  assert.equal(staleBadge.dataset.stale, "true");
  assert.equal(staleBadge.dataset.dataDate, yesterday);
  assert.equal(staleBadge.dataset.fetchedAt, String(fetchedAt));
  assert.equal(staleBadge.dataset.retryAt, String(fetchedAt + 5000));
  assert.equal(lookupCount, 1, "one revalidation lookup while the stale cache is displayed");
  assert.equal(typeof pendingLookup, "function");

  // Revalidation finishes while the old score stays on screen.
  const freshFetchedAt = Date.now();
  pendingLookup({
    ok: true,
    result: {
      handle: "alice",
      status: "ok",
      score_value: 140,
      score_delta: 66,
      tags: [],
      tier: "Noted",
      data_date: today + "T00:00:00Z",
      fetchedAt: freshFetchedAt,
    },
  });
  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "140" && badge.dataset.stale === "false";
  }, 2000);
  const freshBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(freshBadge.dataset.label, "140 +66");
  assert.equal(freshBadge.dataset.dataDate, today + "T00:00:00Z");
  assert.equal(freshBadge.dataset.fetchedAt, String(freshFetchedAt));
  assert.equal(freshBadge.dataset.retryAt, "");
  assert.equal(lookupCount, 1);
  delete globalThis.SORSA_CONTENT_CONFIG;
});

test("content script retries a stale badge at its retryAt and upgrades 74 to 140", async () => {
  const dom = installDom(`<div data-testid="UserCell"><a href="/alice" id="retryAlice">@alice</a></div>`);
  const { document } = dom.window;
  let lookupCount = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      if (lookupCount === 1) {
        callback({
          ok: true,
          result: {
            handle: "alice",
            status: "ok",
            score_value: 74,
            score_delta: null,
            tags: [],
            tier: "Unknown",
            data_date: utcDay(-1) + "T00:00:00Z",
            fetchedAt: Date.now(),
            stale: true,
            retryAt: Date.now() + 80,
          },
        });
        return;
      }
      callback({
        ok: true,
        result: {
          handle: "alice",
          status: "ok",
          score_value: 140,
          score_delta: 66,
          tags: [],
          tier: "Noted",
          data_date: utcDay(0) + "T00:00:00Z",
          fetchedAt: Date.now(),
        },
      });
      return;
    }
    callback({ ok: false });
  };

  loadContent({ PROVISIONAL_TTL_MS: 80, STALE_RETRY_MIN_MS: 20, RETRY_SLACK_MS: 10 });

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "74" && badge.dataset.stale === "true";
  }, 2000);
  const firstBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(firstBadge.dataset.label, "74");
  assert.equal(Number(firstBadge.dataset.retryAt) > 0, true);
  assert.equal(lookupCount, 1);

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "140" && badge.dataset.stale === "false";
  }, 2500);
  const retriedBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(retriedBadge.dataset.label, "140 +66");
  assert.equal(retriedBadge.dataset.dataDate, utcDay(0) + "T00:00:00Z");
  assert.equal(retriedBadge.dataset.retryAt, "");
  assert.equal(lookupCount, 2);

  // Once fresh for today, the badge stops polling.
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(lookupCount, 2);
  delete globalThis.SORSA_CONTENT_CONFIG;
});

test("content script serves a fresh same-day local cache with zero lookups", async () => {
  const fetchedAt = Date.now() - 60 * 1000;
  const today = utcDay(0);
  const dom = installDom(
    `<div data-testid="UserCell"><a href="/alice" id="freshAlice">@alice</a></div>`,
    null,
    {
      "sorsa-lens:v1:alice": {
        fetchedAt,
        payload: cachedPayload("alice", {
          score: 140,
          scoreDelta: 2.5,
          tags: ["Influencer"],
          tier: "Noted",
          dataDate: today + "T00:00:00Z",
        }),
      },
    },
  );
  const { document } = dom.window;
  let lookupCount = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      callback({ ok: false, error: "lookup must not be called" });
      return;
    }
    callback({ ok: false });
  };

  loadContent();

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "140";
  }, 2000);
  const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(badge.dataset.label, "140 +2.5 Influencer");
  assert.equal(badge.dataset.status, "ok");
  assert.equal(badge.dataset.stale, "false");
  assert.equal(badge.dataset.dataDate, today + "T00:00:00Z");
  assert.equal(badge.dataset.fetchedAt, String(fetchedAt));
  assert.equal(badge.dataset.retryAt, "");

  await new Promise((resolve) => setTimeout(resolve, 350));
  assert.equal(lookupCount, 0);
});

test("content script shows a clear no score badge without hammering lookups", async () => {
  const dom = installDom(
    `<div data-testid="UserCell"><a href="/alice" id="noScoreAlice">@alice</a></div>`,
  );
  const { document } = dom.window;
  let lookupCount = 0;
  let retryAt = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      retryAt = Date.now() + 300000;
      callback({
        ok: true,
        result: {
          handle: "alice",
          status: "no_score",
          score_value: null,
          score_delta: null,
          tags: [],
          data_date: null,
          fetchedAt: Date.now(),
          retryAt,
        },
      });
      return;
    }
    callback({ ok: false });
  };

  loadContent();

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.status === "no_score";
  }, 2000);
  const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(badge.dataset.label, "no score");
  assert.equal(badge.classList.contains("sorsa-lens-empty"), true);
  assert.equal(badge.dataset.scoreValue, "");
  assert.equal(badge.dataset.stale, "false");
  assert.equal(badge.dataset.retryAt, String(retryAt));
  assert.equal(lookupCount, 1);

  // Force another scan of the same identity region; a provisional no_score must stay cached.
  document.querySelector("[data-testid='UserCell']").appendChild(document.createElement("span"));
  await new Promise((resolve) => setTimeout(resolve, 350));
  assert.equal(lookupCount, 1);
});

test("content script keeps last-good score through rate limits and network errors after a pool change", async () => {
  const fetchedAt = Date.now() - 10 * 60 * 1000;
  const yesterday = utcDay(-1) + "T00:00:00Z";
  const dom = installDom(
    `<div data-testid="UserCell"><a href="/alice" id="keepAlice">@alice</a></div>`,
    null,
    {
      "sorsa-lens:v1:alice": {
        fetchedAt,
        payload: cachedPayload("alice", {
          score: 140,
          scoreDelta: 66,
          tags: ["Influencer"],
          tier: "Noted",
          dataDate: yesterday,
        }),
      },
    },
  );
  const { document } = dom.window;
  let lookupCount = 0;
  let rateLimitRetryAt = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      if (lookupCount === 1) {
        rateLimitRetryAt = Date.now() + 120000;
        callback({
          ok: true,
          result: { handle: "alice", status: "rate_limited", retryAt: rateLimitRetryAt, error: "cooling down" },
        });
        return;
      }
      if (lookupCount === 2) {
        callback({ ok: false, error: "worker offline" });
        return;
      }
      callback({
        ok: true,
        result: {
          handle: "alice",
          status: "ok",
          score_value: 140,
          score_delta: 66,
          tags: ["Influencer"],
          tier: "Noted",
          data_date: utcDay(0) + "T00:00:00Z",
          fetchedAt: Date.now(),
        },
      });
      return;
    }
    callback({ ok: false });
  };
  let storageListener = null;
  globalThis.chrome.storage.onChanged.addListener = (listener) => {
    storageListener = listener;
  };

  loadContent({ PROVISIONAL_TTL_MS: 5000, ERROR_RETRY_MS: 30000, STALE_RETRY_MIN_MS: 20, RETRY_SLACK_MS: 10 });

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.retryAt === String(rateLimitRetryAt) && rateLimitRetryAt > 0;
  }, 2000);
  const limitedBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(limitedBadge.dataset.status, "ok");
  assert.equal(limitedBadge.dataset.scoreValue, "140");
  assert.equal(limitedBadge.dataset.label, "140 +66 Influencer");
  assert.equal(limitedBadge.dataset.stale, "true");
  assert.equal(limitedBadge.dataset.dataDate, yesterday);
  assert.equal(limitedBadge.dataset.fetchedAt, String(fetchedAt));
  assert.equal(lookupCount, 1);

  // Pool change retries the stale badge; when the worker is unreachable, last-good stays visible.
  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 200 },
      },
    },
    "local",
  );
  const beforeError = Date.now();
  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.retryAt && badge.dataset.retryAt !== String(rateLimitRetryAt);
  }, 2500);
  const errorBadge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  const afterError = Date.now();
  assert.equal(lookupCount, 2);
  assert.equal(errorBadge.dataset.status, "ok");
  assert.equal(errorBadge.dataset.scoreValue, "140");
  assert.equal(errorBadge.dataset.label, "140 +66 Influencer");
  assert.equal(errorBadge.dataset.stale, "true");
  assert.equal(errorBadge.dataset.dataDate, yesterday);
  assert.equal(errorBadge.dataset.fetchedAt, String(fetchedAt));
  const errorRetryAt = Number(errorBadge.dataset.retryAt);
  assert.equal(errorRetryAt >= beforeError + 30000 - 50, true);
  assert.equal(errorRetryAt <= afterError + 30000 + 50, true);
  delete globalThis.SORSA_CONTENT_CONFIG;
});

test("content script retries a stale ok badge immediately when the cookie pool changes", async () => {
  const dom = installDom(`<div data-testid="UserCell"><a href="/alice" id="stalePoolAlice">@alice</a></div>`);
  const { document } = dom.window;
  let lookupCount = 0;
  globalThis.chrome.runtime.sendMessage = (message, callback) => {
    if (message.type === "GET_SETTINGS") {
      callback({ ok: true, settings: { showTags: true, showDelta: true, showMentions: false } });
      return;
    }
    if (message.type === "LOOKUP") {
      lookupCount += 1;
      if (lookupCount === 1) {
        callback({
          ok: true,
          result: {
            handle: "alice",
            status: "ok",
            score_value: 74,
            score_delta: null,
            tags: [],
            tier: "Unknown",
            data_date: utcDay(-1) + "T00:00:00Z",
            fetchedAt: Date.now(),
            stale: true,
            retryAt: Date.now() + 60000,
          },
        });
        return;
      }
      callback({
        ok: true,
        result: {
          handle: "alice",
          status: "ok",
          score_value: 140,
          score_delta: 66,
          tags: [],
          tier: "Noted",
          data_date: utcDay(0) + "T00:00:00Z",
          fetchedAt: Date.now(),
        },
      });
      return;
    }
    callback({ ok: false });
  };
  let storageListener = null;
  globalThis.chrome.storage.onChanged.addListener = (listener) => {
    storageListener = listener;
  };

  loadContent({ PROVISIONAL_TTL_MS: 5000, STALE_RETRY_MIN_MS: 20, RETRY_SLACK_MS: 10 });

  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "74" && badge.dataset.stale === "true";
  }, 2000);
  assert.equal(lookupCount, 1);

  // The stale badge waits for its retryAt on its own; unrelated meta changes do not force a retry.
  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 100, lastDataDate: "2027-01-01" },
      },
    },
    "local",
  );
  await new Promise((resolve) => setTimeout(resolve, 250));
  assert.equal(lookupCount, 1);

  storageListener(
    {
      "sorsa-lens:meta": {
        oldValue: { poolChangedAt: 100 },
        newValue: { poolChangedAt: 200 },
      },
    },
    "local",
  );
  await waitFor(() => {
    const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
    return badge && badge.dataset.scoreValue === "140" && badge.dataset.stale === "false";
  }, 2500);
  const badge = document.querySelector(".sorsa-lens-badge[data-sorsa-lens-for='alice']");
  assert.equal(lookupCount, 2);
  assert.equal(badge.dataset.label, "140 +66");
  assert.equal(badge.dataset.retryAt, "");
  assert.equal(document.querySelectorAll(".sorsa-lens-badge[data-sorsa-lens-for='alice']").length, 1);
  delete globalThis.SORSA_CONTENT_CONFIG;
});
