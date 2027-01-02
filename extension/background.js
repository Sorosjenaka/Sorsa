/* global SorsaLensCore, SorsaLensSession */
importScripts("lib/core.js", "lib/session.js");

const core = self.SorsaLensCore;
const session = self.SorsaLensSession;
const cfg = self.SORSA_BG_CONFIG || {};
const CACHE_PREFIX = "sorsa-lens:v1:";
const META_KEY = "sorsa-lens:meta";
const SETTINGS_KEY = "sorsa-lens:settings";
const POOL_KEY = "sorsa-lens:cookie-pool";
const HANDLE_ID_KEY = "sorsa-lens:handle-ids";
const COOKIE_RULE_ID = 9001;
const COOKIE_URL_FILTER = "|https://api.sorsa.io/v1/accounts/";
const MAX_CONCURRENCY = Number.isFinite(cfg.MAX_CONCURRENCY) ? cfg.MAX_CONCURRENCY : 1;
const MIN_SPACING_MS = Number.isFinite(cfg.MIN_SPACING_MS) ? cfg.MIN_SPACING_MS : 1000;
const MAX_SPACING_MS = Number.isFinite(cfg.MAX_SPACING_MS) ? cfg.MAX_SPACING_MS : 4000;
const BURST_LIMIT = Number.isFinite(cfg.BURST_LIMIT) ? cfg.BURST_LIMIT : 12;
const LOW_PRIORITY_BURST_CAP = Number.isFinite(cfg.LOW_PRIORITY_BURST_CAP) ? cfg.LOW_PRIORITY_BURST_CAP : 8;
const BURST_WINDOW_MS = Number.isFinite(cfg.BURST_WINDOW_MS) ? cfg.BURST_WINDOW_MS : 30 * 1000;
const FETCH_TIMEOUT_MS = Number.isFinite(cfg.FETCH_TIMEOUT_MS) ? cfg.FETCH_TIMEOUT_MS : 12 * 1000;
const FIRST_429_RETRY_MS = Number.isFinite(cfg.FIRST_429_RETRY_MS) ? cfg.FIRST_429_RETRY_MS : 3000;
const MAX_TRANSIENT_RETRIES = Number.isFinite(cfg.MAX_TRANSIENT_RETRIES) ? cfg.MAX_TRANSIENT_RETRIES : 2;
const BLOCK_COOLDOWN_MS = Number.isFinite(cfg.BLOCK_COOLDOWN_MS) ? cfg.BLOCK_COOLDOWN_MS : 120 * 1000;
const MAX_BLOCK_COOLDOWN_MS = Number.isFinite(cfg.MAX_BLOCK_COOLDOWN_MS) ? cfg.MAX_BLOCK_COOLDOWN_MS : 300 * 1000;
const SEARCH_COOLDOWN_MS = Number.isFinite(cfg.SEARCH_COOLDOWN_MS) ? cfg.SEARCH_COOLDOWN_MS : 5 * 60 * 1000;
const PROVISIONAL_TTL_MS =
  Number.isFinite(cfg.PROVISIONAL_TTL_MS) && cfg.PROVISIONAL_TTL_MS >= 0
    ? cfg.PROVISIONAL_TTL_MS
    : core.PROVISIONAL_TTL_MS;
const MAX_QUEUE_LEN = Number.isFinite(cfg.MAX_QUEUE_LEN) ? cfg.MAX_QUEUE_LEN : 40;
const KEYLESS_PROBE_MS = Number.isFinite(cfg.KEYLESS_PROBE_MS) ? cfg.KEYLESS_PROBE_MS : BLOCK_COOLDOWN_MS;
const MAX_KEYLESS_PROBE_MS = Number.isFinite(cfg.MAX_KEYLESS_PROBE_MS)
  ? cfg.MAX_KEYLESS_PROBE_MS
  : MAX_BLOCK_COOLDOWN_MS;
const ACCOUNT_PROBE_MS = Number.isFinite(cfg.ACCOUNT_PROBE_MS) ? cfg.ACCOUNT_PROBE_MS : BLOCK_COOLDOWN_MS;
const MAX_ACCOUNT_PROBE_MS = Number.isFinite(cfg.MAX_ACCOUNT_PROBE_MS)
  ? cfg.MAX_ACCOUNT_PROBE_MS
  : MAX_BLOCK_COOLDOWN_MS;
const MAX_ENV_CHARS = Number.isFinite(cfg.MAX_ENV_CHARS) ? cfg.MAX_ENV_CHARS : 512 * 1024;

const inflight = new Map();
const highQueue = [];
const lowQueue = [];
const recentFetchStarts = [];
let activeFetches = 0;
let lastFetchStart = 0;
let pumpTimer = null;
let currentSpacingMs = MIN_SPACING_MS;
let consecutiveBlocks = 0;
let cooldownStage = 0;
let consecutiveSuccesses = 0;
let pauseUntil = 0;
let blockCooldownUntil = 0;
let searchCooldownUntil = 0;
let cachedDataDate = null;
let cachedDataDateAt = 0;
let dataDateInflight = null;
let cooldownLoaded = false;
let poolState = emptyPoolState();
let poolLoaded = false;
let poolLoading = null;
let poolSaveChain = Promise.resolve();
let rotateAfterSlot = null;
let appliedCookieRule; // undefined = unknown, null = removed, string = cookie value
let cookieRuleChain = Promise.resolve();
let poolEpoch = 0;
let poolMutation = Promise.resolve();
let handleIds = {};
let handleIdsLoaded = false;
let handleIdsLoading = null;
let handleIdsSaveChain = Promise.resolve();
let dataDateCheckedAt = 0;
let dataDateHydrated = false;
let dateProbeInflight = null;

const DEFAULT_SETTINGS = {
  showTags: true,
  showDelta: true,
  showMentions: false,
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function makeRateLimitError(retryAt, message) {
  const error = new Error(message || "Sorsa rate limit cooling down");
  error.status = 429;
  error.rateLimited = true;
  error.retryAt = retryAt;
  return error;
}

async function getSettings() {
  const stored = await chrome.storage.local.get(SETTINGS_KEY);
  return { ...DEFAULT_SETTINGS, ...(stored[SETTINGS_KEY] || {}) };
}

async function setMeta(patch) {
  const stored = await chrome.storage.local.get(META_KEY);
  const next = { ...(stored[META_KEY] || {}), ...patch };
  await chrome.storage.local.set({ [META_KEY]: next });
  return next;
}

async function ensureCooldownLoaded() {
  if (cooldownLoaded) return;
  cooldownLoaded = true;
  try {
    const stored = await chrome.storage.local.get(META_KEY);
    const meta = stored[META_KEY];
    if (meta && Number.isFinite(meta.rateLimitedUntil) && meta.rateLimitedUntil > Date.now()) {
      blockCooldownUntil = Math.max(blockCooldownUntil, meta.rateLimitedUntil);
    }
  } catch {
    // Ignore storage read issues on startup.
  }
}

function utcDayKey(ms) {
  return new Date(Number.isFinite(ms) ? ms : Date.now()).toISOString().slice(0, 10);
}

function freshKeylessState() {
  return { limitedSince: null, nextProbeAt: null, probeWaitMs: 0, lastReason: null, requestsToday: 0 };
}

function emptyPoolState() {
  return {
    version: 1,
    importedAt: null,
    sourceName: null,
    requestsDay: utcDayKey(),
    keyless: freshKeylessState(),
    activeCookie: null,
    rotateAfterSlot: null,
    pathInUse: "keyless",
    slots: [],
  };
}

function clonePool() {
  return JSON.parse(JSON.stringify(poolState));
}

function sanitizeSourceName(name) {
  const base = String(name == null ? "" : name)
    .split(/[\\/]/)
    .pop()
    .replace(/[\u0000-\u001f]/g, "")
    .trim()
    .slice(0, 80);
  return base || ".env";
}

function normalizeSavedPool(saved) {
  const today = utcDayKey();
  const sameDay = saved.requestsDay === today;
  const slots = [];
  for (const raw of saved.slots || []) {
    if (!raw || typeof raw.cookie !== "string" || !raw.cookie) continue;
    const slot = typeof raw.slot === "string" && raw.slot ? raw.slot : session ? session.slotId(raw.cookie) : "";
    slots.push({
      slot,
      cookie: raw.cookie,
      source: typeof raw.source === "string" ? raw.source : "env",
      limitedSince: Number.isFinite(raw.limitedSince) ? raw.limitedSince : null,
      nextProbeAt: Number.isFinite(raw.nextProbeAt) ? raw.nextProbeAt : null,
      probeWaitMs: Number.isFinite(raw.probeWaitMs) ? raw.probeWaitMs : 0,
      limitsHit: Number.isFinite(raw.limitsHit) ? raw.limitsHit : 0,
      lastReason: typeof raw.lastReason === "string" ? raw.lastReason : null,
      requestsToday: sameDay && Number.isFinite(raw.requestsToday) ? raw.requestsToday : 0,
    });
  }
  const keyless = (saved && saved.keyless) || {};
  return {
    version: 1,
    importedAt: Number.isFinite(saved.importedAt) ? saved.importedAt : null,
    sourceName: typeof saved.sourceName === "string" ? saved.sourceName.slice(0, 80) : null,
    requestsDay: today,
    keyless: {
      limitedSince: Number.isFinite(keyless.limitedSince) ? keyless.limitedSince : null,
      nextProbeAt: Number.isFinite(keyless.nextProbeAt) ? keyless.nextProbeAt : null,
      probeWaitMs: Number.isFinite(keyless.probeWaitMs) ? keyless.probeWaitMs : 0,
      lastReason: typeof keyless.lastReason === "string" ? keyless.lastReason : null,
      requestsToday: sameDay && Number.isFinite(keyless.requestsToday) ? keyless.requestsToday : 0,
    },
    activeCookie: typeof saved.activeCookie === "string" ? saved.activeCookie : null,
    rotateAfterSlot: typeof saved.rotateAfterSlot === "string" ? saved.rotateAfterSlot : null,
    pathInUse: saved.pathInUse === "account" || saved.pathInUse === "waiting" ? saved.pathInUse : "keyless",
    slots,
  };
}

function ensurePoolLoaded() {
  if (poolLoaded) return Promise.resolve();
  if (poolLoading) return poolLoading;
  poolLoading = (async () => {
    try {
      const stored = await chrome.storage.local.get(POOL_KEY);
      const saved = stored && stored[POOL_KEY];
      poolState =
        saved && Array.isArray(saved.slots) && saved.slots.length
          ? normalizeSavedPool(saved)
          : emptyPoolState();
      rotateAfterSlot = poolState.rotateAfterSlot || null;
    } catch {
      poolState = emptyPoolState();
      rotateAfterSlot = null;
    } finally {
      poolLoaded = true;
      poolLoading = null;
    }
  })();
  return poolLoading;
}

function hasPool() {
  return poolLoaded && poolState.slots.length > 0;
}

function ensurePoolDay(now) {
  const day = utcDayKey(now);
  if (poolState.requestsDay === day) return false;
  poolState.requestsDay = day;
  poolState.keyless.requestsToday = 0;
  for (const slot of poolState.slots) slot.requestsToday = 0;
  return true;
}

function savePool() {
  let snapshot;
  try {
    snapshot = clonePool();
  } catch {
    snapshot = poolState;
  }
  poolSaveChain = poolSaveChain
    .catch(() => {})
    .then(() => chrome.storage.local.set({ [POOL_KEY]: snapshot }))
    .catch(() => {});
  return poolSaveChain;
}

function removePoolStorage() {
  poolSaveChain = poolSaveChain
    .catch(() => {})
    .then(() => chrome.storage.local.remove(POOL_KEY))
    .catch(() => {});
  return poolSaveChain;
}

function resetRateLimitState() {
  consecutiveBlocks = 0;
  cooldownStage = 0;
  consecutiveSuccesses = 0;
  pauseUntil = 0;
  blockCooldownUntil = 0;
  searchCooldownUntil = 0;
}

function findSlotIndex(slotIdValue) {
  return poolState.slots.findIndex((slot) => slot.slot === slotIdValue);
}

function clearKeyless() {
  const requestsToday = poolState.keyless.requestsToday || 0;
  poolState.keyless = { ...freshKeylessState(), requestsToday };
  poolState.activeCookie = null;
  poolState.pathInUse = "keyless";
  rotateAfterSlot = null;
  poolState.rotateAfterSlot = null;
}

function markKeylessLimited(now, reason, retryAfterSec) {
  const keyless = poolState.keyless;
  if (!keyless.limitedSince) {
    keyless.limitedSince = now;
    keyless.probeWaitMs = KEYLESS_PROBE_MS;
  } else {
    keyless.probeWaitMs = Math.min(
      MAX_KEYLESS_PROBE_MS,
      Math.max(keyless.probeWaitMs * 2, KEYLESS_PROBE_MS),
    );
  }
  let waitMs = keyless.probeWaitMs;
  if (Number.isFinite(retryAfterSec) && retryAfterSec > 0) {
    waitMs = Math.min(MAX_KEYLESS_PROBE_MS, Math.max(waitMs, retryAfterSec * 1000));
  }
  keyless.probeWaitMs = waitMs;
  keyless.nextProbeAt = now + waitMs;
  if (reason) keyless.lastReason = reason;
  poolState.pathInUse = "waiting";
}

function markSlotLimited(index, now, reason, retryAfterSec) {
  const slot = poolState.slots[index];
  if (!slot) return;
  if (!slot.limitedSince) {
    slot.limitedSince = now;
    slot.probeWaitMs = ACCOUNT_PROBE_MS;
  } else {
    slot.probeWaitMs = Math.min(
      MAX_ACCOUNT_PROBE_MS,
      Math.max(slot.probeWaitMs * 2, ACCOUNT_PROBE_MS),
    );
  }
  let waitMs = slot.probeWaitMs;
  if (Number.isFinite(retryAfterSec) && retryAfterSec > 0) {
    waitMs = Math.min(MAX_ACCOUNT_PROBE_MS, Math.max(waitMs, retryAfterSec * 1000));
  }
  slot.probeWaitMs = waitMs;
  slot.nextProbeAt = now + waitMs;
  slot.limitsHit = (slot.limitsHit || 0) + 1;
  if (reason) slot.lastReason = reason;
  poolState.activeCookie = null;
  poolState.pathInUse = "waiting";
  rotateAfterSlot = slot.slot;
  poolState.rotateAfterSlot = slot.slot;
}

function clearSlotLimit(index) {
  const slot = poolState.slots[index];
  if (!slot) return;
  slot.limitedSince = null;
  slot.nextProbeAt = null;
  slot.probeWaitMs = 0;
  slot.lastReason = null;
}

function earliestProbeAt(now, keyless, slots) {
  let earliest = Infinity;
  if (keyless.limitedSince && Number.isFinite(keyless.nextProbeAt)) {
    earliest = Math.min(earliest, keyless.nextProbeAt);
  }
  for (const slot of slots) {
    if (slot.limitedSince && Number.isFinite(slot.nextProbeAt)) {
      earliest = Math.min(earliest, slot.nextProbeAt);
    }
  }
  if (!Number.isFinite(earliest) || earliest <= now) return now + 1000;
  return earliest;
}

function acquirePath(now) {
  if (!hasPool()) return { kind: "keyless" };
  ensurePoolDay(now);
  const keyless = poolState.keyless;
  if (!keyless.limitedSince) {
    poolState.activeCookie = null;
    poolState.pathInUse = "keyless";
    rotateAfterSlot = null;
    poolState.rotateAfterSlot = null;
    return { kind: "keyless" };
  }
  if (Number.isFinite(keyless.nextProbeAt) && keyless.nextProbeAt <= now) {
    poolState.pathInUse = "waiting";
    return { kind: "keyless", probe: true };
  }
  const slots = poolState.slots;
  const len = slots.length;
  const activeIndex = poolState.activeCookie ? findSlotIndex(poolState.activeCookie) : -1;
  if (activeIndex >= 0 && !slots[activeIndex].limitedSince) {
    poolState.pathInUse = "account";
    return { kind: "cookie", index: activeIndex };
  }
  const cursor = rotateAfterSlot || poolState.activeCookie;
  const afterIndex = cursor ? findSlotIndex(cursor) : -1;
  const start = (afterIndex >= 0 ? afterIndex + 1 : 0) % len;
  for (let offset = 0; offset < len; offset += 1) {
    const index = (start + offset) % len;
    if (!slots[index].limitedSince) {
      poolState.activeCookie = slots[index].slot;
      poolState.rotateAfterSlot = slots[index].slot;
      rotateAfterSlot = slots[index].slot;
      poolState.pathInUse = "account";
      return { kind: "cookie", index };
    }
  }
  let probeIndex = -1;
  let bestAt = Infinity;
  for (let offset = 0; offset < len; offset += 1) {
    const index = (start + offset) % len;
    const slot = slots[index];
    if (
      slot.limitedSince &&
      Number.isFinite(slot.nextProbeAt) &&
      slot.nextProbeAt <= now &&
      slot.nextProbeAt < bestAt
    ) {
      bestAt = slot.nextProbeAt;
      probeIndex = index;
    }
  }
  if (probeIndex >= 0) {
    poolState.activeCookie = slots[probeIndex].slot;
    poolState.rotateAfterSlot = slots[probeIndex].slot;
    rotateAfterSlot = slots[probeIndex].slot;
    poolState.pathInUse = "account";
    return { kind: "cookie", index: probeIndex, probe: true };
  }
  poolState.activeCookie = null;
  poolState.pathInUse = "waiting";
  return { kind: "waiting", retryAt: earliestProbeAt(now, keyless, slots) };
}

function buildCookieRule(cookie) {
  return {
    id: COOKIE_RULE_ID,
    priority: 1,
    action: {
      type: "modifyHeaders",
      requestHeaders: [{ header: "cookie", operation: "set", value: cookie }],
    },
    condition: {
      urlFilter: COOKIE_URL_FILTER,
      resourceTypes: ["xmlhttprequest", "other"],
    },
  };
}

function applyCookieRule(cookie) {
  const dnr = chrome.declarativeNetRequest;
  if (!dnr || typeof dnr.updateSessionRules !== "function") return Promise.resolve();
  const target = cookie || null;
  cookieRuleChain = cookieRuleChain
    .catch(() => {})
    .then(async () => {
      if (appliedCookieRule === target) return;
      const update = { removeRuleIds: [COOKIE_RULE_ID] };
      if (target) update.addRules = [buildCookieRule(target)];
      await dnr.updateSessionRules(update);
      appliedCookieRule = target;
    });
  return cookieRuleChain;
}

function applyPathCookieRule(path) {
  if (path && path.kind === "cookie") {
    const slot = poolState.slots[path.index];
    return applyCookieRule(slot ? slot.cookie : null);
  }
  return applyCookieRule(null);
}

function withPoolMutation(fn) {
  const run = poolMutation.catch(() => {}).then(fn);
  poolMutation = run.catch(() => {});
  return run;
}

async function waitPoolMutation() {
  try {
    await poolMutation;
  } catch {
    // A failed import/clear leaves the previous state in place.
  }
}

async function importEnvPool(text, fileName) {
  if (!session || typeof session.parseEnvPool !== "function") {
    return { ok: false, error: "Cookie pool parser unavailable." };
  }
  if (typeof text !== "string" || !text.trim()) {
    return { ok: false, error: "That .env file is empty." };
  }
  if (text.length > MAX_ENV_CHARS) {
    return { ok: false, error: "That .env file is too large." };
  }
  const parsed = session.parseEnvPool(text);
  if (!parsed.found) {
    return { ok: false, error: "No SORSA_TOKENS or SORSA_TOKEN found in that .env file." };
  }
  if (!parsed.entries.length) {
    return { ok: false, error: "No valid Cookie header found in that .env file." };
  }
  return withPoolMutation(async () => {
    await ensurePoolLoaded();
    const now = Date.now();
    const previousCount = poolState.slots.length;
    poolEpoch += 1;
    await applyCookieRule(null);
    poolState = {
      version: 1,
      importedAt: now,
      sourceName: sanitizeSourceName(fileName),
      requestsDay: utcDayKey(now),
      keyless: freshKeylessState(),
      activeCookie: null,
      rotateAfterSlot: null,
      pathInUse: "keyless",
      slots: parsed.entries.map((entry) => ({
        slot: entry.slot,
        cookie: entry.cookie,
        source: entry.source,
        limitedSince: null,
        nextProbeAt: null,
        probeWaitMs: 0,
        limitsHit: 0,
        lastReason: null,
        requestsToday: 0,
      })),
    };
    rotateAfterSlot = null;
    resetRateLimitState();
    await savePool();
    await setMeta({ rateLimitedUntil: null, poolChangedAt: now });
    return {
      ok: true,
      imported: parsed.entries.length,
      skipped: parsed.invalidCount,
      previousCount,
      pool: session.summarizePool(poolState, now),
    };
  });
}

async function clearCookiePool() {
  return withPoolMutation(async () => {
    await ensurePoolLoaded();
    const now = Date.now();
    poolEpoch += 1;
    await applyCookieRule(null);
    poolState = emptyPoolState();
    rotateAfterSlot = null;
    resetRateLimitState();
    await removePoolStorage();
    await setMeta({ rateLimitedUntil: null, poolChangedAt: now });
    return {
      ok: true,
      pool: session
        ? session.summarizePool(poolState, now)
        : { count: 0, entries: [], pathInUse: "keyless", activeCookie: null },
    };
  });
}

async function getPoolSummary() {
  await waitPoolMutation();
  await ensurePoolLoaded();
  const now = Date.now();
  if (hasPool() && ensurePoolDay(now)) await savePool();
  if (!session) {
    return {
      count: 0,
      importedAt: null,
      sourceName: null,
      pathInUse: "keyless",
      activeCookie: null,
      keyless: { state: "available", nextProbeAt: null, countdownSecs: null },
      entries: [],
    };
  }
  return session.summarizePool(poolState, now);
}

function ensureHandleIdsLoaded() {
  if (handleIdsLoaded) return Promise.resolve();
  if (handleIdsLoading) return handleIdsLoading;
  handleIdsLoading = (async () => {
    try {
      const stored = await chrome.storage.local.get(HANDLE_ID_KEY);
      const saved = stored && stored[HANDLE_ID_KEY];
      const next = {};
      if (saved && typeof saved === "object") {
        for (const [rawKey, rawValue] of Object.entries(saved)) {
          const key = core.handleKey(rawKey);
          const id =
            typeof rawValue === "string"
              ? rawValue
              : rawValue && typeof rawValue.id === "string"
                ? rawValue.id
                : null;
          if (!key || !id) continue;
          next[key] = {
            id,
            screen_name: rawValue && typeof rawValue.screen_name === "string" ? rawValue.screen_name : null,
            updatedAt: rawValue && Number.isFinite(rawValue.updatedAt) ? rawValue.updatedAt : Date.now(),
          };
        }
      }
      handleIds = next;
    } catch {
      handleIds = {};
    } finally {
      handleIdsLoaded = true;
      handleIdsLoading = null;
    }
  })();
  return handleIdsLoading;
}

function saveHandleIds() {
  const snapshot = {};
  for (const [key, value] of Object.entries(handleIds)) {
    if (!value || typeof value.id !== "string" || !value.id) continue;
    snapshot[key] = {
      id: value.id,
      screen_name: value.screen_name || null,
      updatedAt: Number.isFinite(value.updatedAt) ? value.updatedAt : Date.now(),
    };
  }
  handleIdsSaveChain = handleIdsSaveChain
    .catch(() => {})
    .then(() => chrome.storage.local.set({ [HANDLE_ID_KEY]: snapshot }))
    .catch(() => {});
  return handleIdsSaveChain;
}

function cachedHandleId(key) {
  const entry = handleIds[key];
  return entry && typeof entry.id === "string" && entry.id ? entry.id : null;
}

function rememberHandleId(key, id, screenName) {
  if (!key || typeof id !== "string" || !id) return Promise.resolve();
  const existing = handleIds[key];
  if (existing && existing.id === id) {
    if (screenName && existing.screen_name !== screenName) {
      existing.screen_name = screenName;
      return saveHandleIds();
    }
    return Promise.resolve();
  }
  handleIds[key] = {
    id,
    screen_name: screenName || null,
    updatedAt: Date.now(),
  };
  return saveHandleIds();
}

function forgetHandleId(key) {
  if (!key || !handleIds[key]) return Promise.resolve();
  delete handleIds[key];
  return saveHandleIds();
}

async function hydrateDataDateFromMeta() {
  if (dataDateHydrated) return;
  dataDateHydrated = true;
  try {
    const stored = await chrome.storage.local.get(META_KEY);
    const meta = stored && stored[META_KEY];
    if (meta && typeof meta.lastDataDate === "string" && meta.lastDataDate) {
      if (!cachedDataDate) {
        cachedDataDate = meta.lastDataDate;
        cachedDataDateAt = Number.isFinite(meta.lastFetchAt) ? meta.lastFetchAt : 0;
        dataDateCheckedAt = cachedDataDateAt;
      }
    }
  } catch {
    // Ignore storage read issues on startup.
  }
}

async function rememberDataDate(date, observedAt) {
  if (!core.dataDateDayKey(date)) return;
  const at = Number.isFinite(observedAt) ? observedAt : Date.now();
  cachedDataDate = date;
  cachedDataDateAt = at;
  dataDateCheckedAt = at;
  try {
    const stored = await chrome.storage.local.get(META_KEY);
    const next = {
      ...(stored[META_KEY] || {}),
      lastDataDate: date,
      lastFetchAt: at,
    };
    delete next.clearedAt;
    await chrome.storage.local.set({ [META_KEY]: next });
  } catch {
    // Metadata persistence is best effort.
  }
}

async function readableCacheEntry(key) {
  const storageKey = CACHE_PREFIX + key;
  const stored = await chrome.storage.local.get(storageKey);
  const entry = stored[storageKey];
  if (!entry || typeof entry !== "object" || !entry.payload || typeof entry.payload !== "object") return null;
  return entry;
}

async function writeCache(key, payload, fetchedAt) {
  const at = Number.isFinite(fetchedAt) ? fetchedAt : Date.now();
  const storageKey = CACHE_PREFIX + key;
  await chrome.storage.local.set({
    [storageKey]: { fetchedAt: at, payload },
  });
  if (payload && payload.id) {
    await rememberHandleId(key, payload.id, payload.screen_name);
  }
  if (payload && payload.data_date) {
    await rememberDataDate(payload.data_date, at);
  }
}

async function shareableDataDate(nowMs) {
  const now = Number.isFinite(nowMs) ? nowMs : Date.now();
  await hydrateDataDateFromMeta();
  if (!cachedDataDate) return null;
  if (core.isDataDateCurrent(cachedDataDate, now)) return cachedDataDate;
  const checkedAt = dataDateCheckedAt || cachedDataDateAt;
  if (Number.isFinite(checkedAt) && checkedAt <= now && now - checkedAt < PROVISIONAL_TTL_MS) {
    return cachedDataDate;
  }
  return null;
}

function freshResult(payload, fetchedAt, nowMs) {
  const now = Number.isFinite(nowMs) ? nowMs : Date.now();
  const at = Number.isFinite(fetchedAt) ? fetchedAt : now;
  const result = { ...payload, fetchedAt: at };
  const dataDay = payload ? core.dataDateDayKey(payload.data_date) : null;
  if (dataDay && !core.isDataDateCurrent(payload.data_date, now)) {
    result.stale = true;
    result.retryAt = at + PROVISIONAL_TTL_MS;
    if (result.retryAt <= now) result.retryAt = now + PROVISIONAL_TTL_MS;
  } else if (!dataDay && payload && (payload.status === "no_profile" || payload.status === "no_score")) {
    result.retryAt = at + PROVISIONAL_TTL_MS;
    if (result.retryAt <= now) result.retryAt = now + PROVISIONAL_TTL_MS;
  }
  return result;
}

function staleResult(payload, fetchedAt, retryAt) {
  const now = Date.now();
  const at = Number.isFinite(fetchedAt) ? fetchedAt : now;
  const until = Number.isFinite(retryAt) && retryAt > now ? retryAt : now + PROVISIONAL_TTL_MS;
  return { ...payload, fetchedAt: at, stale: true, retryAt: until };
}

async function probeServerDataDate(lastGood, priority) {
  const now = Date.now();
  await hydrateDataDateFromMeta();
  if (cachedDataDate && core.isDataDateCurrent(cachedDataDate, now)) {
    return { current: true, date: cachedDataDate };
  }
  const checkedAt = dataDateCheckedAt || cachedDataDateAt || 0;
  if (cachedDataDate && checkedAt && checkedAt <= now && now - checkedAt < PROVISIONAL_TTL_MS) {
    return { current: false, date: cachedDataDate, retryAt: checkedAt + PROVISIONAL_TTL_MS };
  }
  const probeId = lastGood && typeof lastGood.id === "string" && lastGood.id ? lastGood.id : null;
  if (!probeId) {
    return { current: false, date: cachedDataDate, retryAt: now + PROVISIONAL_TTL_MS };
  }
  if (dateProbeInflight) return dateProbeInflight;
  const run = (async () => {
    try {
      const fetched = await fetchJson(
        core.API_BASE + "/" + encodeURIComponent(probeId) + "/histories",
        { priority: priority || "high" },
      );
      const doneAt = Date.now();
      if (!fetched || fetched.__httpStatus === 404) {
        dataDateCheckedAt = doneAt;
        return { current: false, date: cachedDataDate, retryAt: doneAt + PROVISIONAL_TTL_MS, probeFailed: true };
      }
      const date = core.dataDateFromHistory(fetched);
      if (!date) {
        dataDateCheckedAt = doneAt;
        return { current: false, date: cachedDataDate, retryAt: doneAt + PROVISIONAL_TTL_MS, probeFailed: true };
      }
      await rememberDataDate(date, doneAt);
      if (core.isDataDateCurrent(date, doneAt)) {
        return { current: true, date };
      }
      return { current: false, date, retryAt: doneAt + PROVISIONAL_TTL_MS };
    } catch (error) {
      if (error && error.rateLimited) {
        return {
          current: false,
          rateLimited: true,
          retryAt: error.retryAt || blockCooldownUntil || Date.now() + BLOCK_COOLDOWN_MS,
          error,
        };
      }
      const doneAt = Date.now();
      dataDateCheckedAt = doneAt;
      return { current: false, date: cachedDataDate, retryAt: doneAt + PROVISIONAL_TTL_MS, probeFailed: true, error };
    }
  })();
  dateProbeInflight = run.finally(() => {
    dateProbeInflight = null;
  });
  return dateProbeInflight;
}

async function clearCache() {
  handleIdsSaveChain = handleIdsSaveChain.catch(() => {});
  await handleIdsSaveChain;
  const all = await chrome.storage.local.get(null);
  const keys = Object.keys(all).filter((key) => key.startsWith(CACHE_PREFIX));
  if (!keys.includes(HANDLE_ID_KEY)) keys.push(HANDLE_ID_KEY);
  await chrome.storage.local.remove(keys);
  handleIds = {};
  handleIdsLoaded = true;
  cachedDataDate = null;
  cachedDataDateAt = 0;
  dataDateCheckedAt = 0;
  dataDateHydrated = false;
  dataDateInflight = null;
  dateProbeInflight = null;
  consecutiveBlocks = 0;
  cooldownStage = 0;
  consecutiveSuccesses = 0;
  currentSpacingMs = MIN_SPACING_MS;
  pauseUntil = 0;
  blockCooldownUntil = 0;
  searchCooldownUntil = 0;
  recentFetchStarts.length = 0;
  await setMeta({
    lastDataDate: null,
    lastFetchAt: null,
    rateLimitedUntil: null,
    clearedAt: Date.now(),
  });
}

function pruneBurstWindow(now) {
  while (recentFetchStarts.length && now - recentFetchStarts[0] >= BURST_WINDOW_MS) {
    recentFetchStarts.shift();
  }
}

function flushQueuesForRateLimit(retryAt) {
  const error = makeRateLimitError(retryAt);
  while (highQueue.length) {
    const job = highQueue.shift();
    job.reject(error);
  }
  while (lowQueue.length) {
    const job = lowQueue.shift();
    job.reject(error);
  }
}

function scheduleFetch(task, priority) {
  return new Promise((resolve, reject) => {
    const now = Date.now();
    if (now < blockCooldownUntil) {
      reject(makeRateLimitError(blockCooldownUntil));
      return;
    }
    const target = priority === "low" ? lowQueue : highQueue;
    if (target.length >= MAX_QUEUE_LEN) {
      const dropped = target.shift();
      if (dropped) dropped.reject(makeRateLimitError(now + 15000, "Sorsa lookup queue busy"));
    }
    target.push({ task, resolve, reject });
    pumpFetch();
  });
}

function hasQueuedJobs() {
  return highQueue.length > 0 || lowQueue.length > 0;
}

function schedulePump(waitMs) {
  if (pumpTimer) return;
  pumpTimer = setTimeout(() => {
    pumpTimer = null;
    pumpFetch();
  }, Math.max(10, waitMs));
}

function pumpFetch() {
  if (!hasQueuedJobs()) return;
  const now = Date.now();
  if (now < blockCooldownUntil) {
    flushQueuesForRateLimit(blockCooldownUntil);
    return;
  }
  if (activeFetches >= MAX_CONCURRENCY) return;

  pruneBurstWindow(now);
  const usingLow = highQueue.length === 0 && lowQueue.length > 0;
  let burstWait = 0;
  if (recentFetchStarts.length >= BURST_LIMIT) {
    burstWait = recentFetchStarts[0] + BURST_WINDOW_MS - now;
  } else if (usingLow && recentFetchStarts.length >= LOW_PRIORITY_BURST_CAP) {
    burstWait = recentFetchStarts[0] + BURST_WINDOW_MS - now;
  }

  const wait = Math.max(
    0,
    lastFetchStart + currentSpacingMs - now,
    pauseUntil - now,
    burstWait,
  );
  if (wait > 0) {
    schedulePump(wait);
    return;
  }

  const job = highQueue.length ? highQueue.shift() : lowQueue.shift();
  if (!job) return;
  activeFetches += 1;
  const startedAt = Date.now();
  lastFetchStart = startedAt;
  recentFetchStarts.push(startedAt);
  Promise.resolve()
    .then(job.task)
    .then(job.resolve, job.reject)
    .finally(() => {
      activeFetches -= 1;
      pumpFetch();
    });
  if (activeFetches < MAX_CONCURRENCY && hasQueuedJobs()) pumpFetch();
}

function noteSuccess() {
  const wasBlocked = consecutiveBlocks > 0 || cooldownStage > 0 || blockCooldownUntil > 0;
  consecutiveBlocks = 0;
  cooldownStage = 0;
  blockCooldownUntil = 0;
  consecutiveSuccesses += 1;
  if (consecutiveSuccesses >= 6 && currentSpacingMs > MIN_SPACING_MS) {
    consecutiveSuccesses = 0;
    currentSpacingMs = Math.max(MIN_SPACING_MS, Math.floor(currentSpacingMs * 0.85));
  }
  if (wasBlocked) {
    setMeta({ rateLimitedUntil: null }).catch(() => {});
  }
}

function enterRateLimitCooldown(retryAfterSec) {
  consecutiveSuccesses = 0;
  cooldownStage = Math.min(cooldownStage + 1, 3);
  const baseCooldown = Math.min(MAX_BLOCK_COOLDOWN_MS, BLOCK_COOLDOWN_MS * cooldownStage);
  const cooldownMs =
    Number.isFinite(retryAfterSec) && retryAfterSec > 0
      ? Math.min(MAX_BLOCK_COOLDOWN_MS, Math.max(baseCooldown, retryAfterSec * 1000))
      : baseCooldown;
  currentSpacingMs = Math.min(MAX_SPACING_MS, Math.max(currentSpacingMs * 2, MIN_SPACING_MS * 2));
  blockCooldownUntil = Math.max(blockCooldownUntil, Date.now() + cooldownMs);
  consecutiveBlocks = 0;
  setMeta({ rateLimitedUntil: blockCooldownUntil }).catch(() => {});
  flushQueuesForRateLimit(blockCooldownUntil);
  return blockCooldownUntil;
}

async function rawFetchWithTimeout(url) {
  const controller = typeof AbortController === "function" ? new AbortController() : null;
  const timer = controller ? setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS) : null;
  try {
    return await fetch(url, {
      method: "GET",
      credentials: "omit",
      cache: "no-store",
      headers: { Accept: "application/json" },
      signal: controller ? controller.signal : undefined,
    });
  } finally {
    if (timer) clearTimeout(timer);
  }
}

async function fetchJsonDirect(url, options) {
  const allowBadRequest = Boolean(options && options.allowBadRequest);
  const priority = (options && options.priority) || "high";
  let blockRetry = 0;
  let transientAttempt = 0;
  let delay = 1000;
  while (true) {
    if (Date.now() < blockCooldownUntil) {
      throw makeRateLimitError(blockCooldownUntil);
    }
    let response;
    try {
      response = await scheduleFetch(() => rawFetchWithTimeout(url), priority);
    } catch (networkErr) {
      if (networkErr && networkErr.rateLimited) throw networkErr;
      if (transientAttempt < MAX_TRANSIENT_RETRIES) {
        transientAttempt += 1;
        await sleep(Math.min(delay, 3000));
        delay = Math.min(delay * 2, 8000);
        continue;
      }
      throw networkErr;
    }
    if (response.status === 429 || response.status === 403) {
      consecutiveBlocks += 1;
      const retryAfter = Number(response.headers.get("Retry-After"));
      if (consecutiveBlocks === 1 && blockRetry === 0 && FIRST_429_RETRY_MS > 0) {
        const waitMs =
          Number.isFinite(retryAfter) && retryAfter > 0
            ? Math.min(10 * 1000, retryAfter * 1000)
            : FIRST_429_RETRY_MS;
        currentSpacingMs = Math.min(MAX_SPACING_MS, Math.max(currentSpacingMs * 2, MIN_SPACING_MS * 2));
        pauseUntil = Math.max(pauseUntil, Date.now() + waitMs);
        blockRetry += 1;
        await sleep(waitMs);
        continue;
      }
      const until = enterRateLimitCooldown(retryAfter);
      throw makeRateLimitError(until, "Sorsa HTTP " + response.status);
    }
    if (response.status >= 500 && response.status < 600) {
      if (transientAttempt < MAX_TRANSIENT_RETRIES) {
        transientAttempt += 1;
        await sleep(Math.min(delay, 3000));
        delay = Math.min(delay * 2, 8000);
        continue;
      }
      const error = new Error("Sorsa HTTP " + response.status);
      error.status = response.status;
      throw error;
    }
    noteSuccess();
    if (response.status === 404) {
      return { __httpStatus: 404 };
    }
    if (response.status === 400 && allowBadRequest) {
      const body = (await response.text()).toLowerCase();
      if (body.includes("please buy premium")) {
        searchCooldownUntil = Date.now() + SEARCH_COOLDOWN_MS;
        throw makeRateLimitError(searchCooldownUntil, "Sorsa search quota limit");
      }
      return { __httpStatus: 400 };
    }
    if (!response.ok) {
      const error = new Error("Sorsa HTTP " + response.status);
      error.status = response.status;
      throw error;
    }
    return response.json();
  }
}

function retryAfterSeconds(response) {
  try {
    const raw = response.headers && response.headers.get("Retry-After");
    const value = Number(raw);
    return Number.isFinite(value) && value > 0 ? value : null;
  } catch {
    return null;
  }
}

async function poolLimitReason(response, path) {
  if (response.status === 429) return "http_429";
  if (response.status === 401) return path.kind === "cookie" ? "token_expired" : "limited";
  if (response.status === 403) {
    if (path.kind === "cookie") {
      let body = "";
      try {
        if (typeof response.text === "function") {
          body = String(await response.text()).toLowerCase();
        }
      } catch {
        body = "";
      }
      if (
        body.includes("cookie is missing") ||
        body.includes("unauthorized") ||
        body.includes("token") ||
        body.includes("account is blocked")
      ) {
        return "token_expired";
      }
      return "http_403";
    }
    return "http_403";
  }
  return "limited";
}

function markPathSuccess(path) {
  if (path.kind === "cookie") {
    const slot = poolState.slots[path.index];
    if (!slot) return;
    poolState.pathInUse = "account";
    poolState.activeCookie = slot.slot;
    poolState.rotateAfterSlot = slot.slot;
    rotateAfterSlot = slot.slot;
    clearSlotLimit(path.index);
  } else {
    clearKeyless();
  }
}

async function poolAttempt(url, allowBadRequest) {
  const epoch = poolEpoch;
  if (Date.now() < blockCooldownUntil) {
    throw makeRateLimitError(blockCooldownUntil);
  }
  const now = Date.now();
  const path = acquirePath(now);
  if (path.kind === "waiting") {
    const retryAt = path.retryAt || now + 1000;
    blockCooldownUntil = Math.max(blockCooldownUntil, retryAt);
    consecutiveSuccesses = 0;
    setMeta({ rateLimitedUntil: blockCooldownUntil }).catch(() => {});
    flushQueuesForRateLimit(blockCooldownUntil);
    await applyCookieRule(null);
    await savePool();
    throw makeRateLimitError(blockCooldownUntil, "Sorsa pool cooling down");
  }
  await applyPathCookieRule(path);
  if (epoch !== poolEpoch) return { kind: "stale" };
  if (path.kind === "cookie") {
    const slot = poolState.slots[path.index];
    if (slot) slot.requestsToday = (slot.requestsToday || 0) + 1;
  } else {
    poolState.keyless.requestsToday = (poolState.keyless.requestsToday || 0) + 1;
  }
  savePool();
  const response = await rawFetchWithTimeout(url);
  if (epoch !== poolEpoch) return { kind: "stale" };
  const receivedAt = Date.now();
  if (response.status === 429 || response.status === 403 || response.status === 401) {
    const retryAfterSec = retryAfterSeconds(response);
    const reason = await poolLimitReason(response, path);
    if (epoch !== poolEpoch) return { kind: "stale" };
    consecutiveBlocks += 1;
    currentSpacingMs = Math.min(MAX_SPACING_MS, Math.max(currentSpacingMs * 2, MIN_SPACING_MS * 2));
    if (path.kind === "cookie") {
      markSlotLimited(path.index, receivedAt, reason, retryAfterSec);
    } else {
      markKeylessLimited(receivedAt, reason, retryAfterSec);
    }
    await savePool();
    return { kind: "limited" };
  }
  if (response.status >= 500 && response.status < 600) {
    return { kind: "transient", status: response.status };
  }
  if (response.status === 400 && allowBadRequest) {
    const body = (await response.text()).toLowerCase();
    if (epoch !== poolEpoch) return { kind: "stale" };
    if (body.includes("please buy premium")) {
      consecutiveBlocks += 1;
      currentSpacingMs = Math.min(MAX_SPACING_MS, Math.max(currentSpacingMs * 2, MIN_SPACING_MS * 2));
      if (path.kind === "cookie") {
        markSlotLimited(path.index, receivedAt, "quota_exhausted", null);
      } else {
        markKeylessLimited(receivedAt, "quota_exhausted", null);
      }
      await savePool();
      return { kind: "limited" };
    }
    markPathSuccess(path);
    await savePool();
    noteSuccess();
    return { kind: "bad_request" };
  }
  markPathSuccess(path);
  await savePool();
  noteSuccess();
  return { kind: "response", response };
}

async function fetchJsonWithPool(url, options) {
  const allowBadRequest = Boolean(options && options.allowBadRequest);
  const priority = (options && options.priority) || "high";
  let transientAttempt = 0;
  let delay = 1000;
  while (true) {
    if (Date.now() < blockCooldownUntil) {
      throw makeRateLimitError(blockCooldownUntil);
    }
    const startEpoch = poolEpoch;
    let outcome;
    try {
      outcome = await scheduleFetch(() => poolAttempt(url, allowBadRequest), priority);
    } catch (networkErr) {
      if (networkErr && networkErr.rateLimited) throw networkErr;
      if (transientAttempt < MAX_TRANSIENT_RETRIES) {
        transientAttempt += 1;
        await sleep(Math.min(delay, 3000));
        delay = Math.min(delay * 2, 8000);
        continue;
      }
      throw networkErr;
    }
    if (outcome.kind === "stale" || startEpoch !== poolEpoch) {
      await waitPoolMutation();
      if (!hasPool()) return fetchJsonDirect(url, options);
      continue;
    }
    if (outcome.kind === "limited") continue;
    if (outcome.kind === "transient") {
      if (transientAttempt < MAX_TRANSIENT_RETRIES) {
        transientAttempt += 1;
        await sleep(Math.min(delay, 3000));
        delay = Math.min(delay * 2, 8000);
        continue;
      }
      const error = new Error("Sorsa HTTP " + outcome.status);
      error.status = outcome.status;
      throw error;
    }
    if (outcome.kind === "bad_request") {
      return { __httpStatus: 400 };
    }
    const response = outcome.response;
    if (response.status === 404) {
      return { __httpStatus: 404 };
    }
    if (!response.ok) {
      const error = new Error("Sorsa HTTP " + response.status);
      error.status = response.status;
      throw error;
    }
    return response.json();
  }
}

async function fetchJson(url, options) {
  await ensurePoolLoaded();
  await waitPoolMutation();
  if (!hasPool()) return fetchJsonDirect(url, options);
  return fetchJsonWithPool(url, options);
}

async function resolveHistories(account) {
  if (!account || !account.id) return null;
  const hasDelta = account.score_delta !== null && account.score_delta !== undefined && account.score_delta !== "";
  const delta = hasDelta ? account.score_delta : null;
  const now = Date.now();
  const cachedDate = await shareableDataDate(now);
  if (cachedDate) {
    return { histories: [{ date: cachedDate, score_delta: delta }] };
  }
  const underRatePressure =
    currentSpacingMs > MIN_SPACING_MS || now < pauseUntil || now < blockCooldownUntil;
  if (hasDelta && underRatePressure) {
    return null;
  }
  if (dataDateInflight) {
    const sharedDate = await dataDateInflight;
    if (sharedDate) {
      return { histories: [{ date: sharedDate, score_delta: delta }] };
    }
    return null;
  }
  const run = (async () => {
    try {
      const fetched = await fetchJson(core.API_BASE + "/" + encodeURIComponent(account.id) + "/histories", {
        priority: hasDelta ? "high" : "low",
      });
      if (!fetched || fetched.__httpStatus === 404) return null;
      const date = core.dataDateFromHistory(fetched);
      if (date) {
        await rememberDataDate(date, Date.now());
      }
      return fetched;
    } catch {
      return null;
    }
  })();
  dataDateInflight = run
    .then((fetched) => core.dataDateFromHistory(fetched) || cachedDataDate)
    .finally(() => {
      dataDateInflight = null;
    });
  return run;
}

async function lookupViaSearch(key, priority) {
  if (Date.now() < searchCooldownUntil) {
    throw makeRateLimitError(searchCooldownUntil, "Sorsa search limit cooling down");
  }
  const searched = await fetchJson(core.API_BASE + "/search?query=" + encodeURIComponent(key), {
    allowBadRequest: true,
    priority,
  });
  const searchMatch = core.exactSearchMatch(searched, key);
  return searchMatch && searchMatch.account ? searchMatch.account : null;
}

async function fetchFreshResult(key, priority) {
  const idHint = cachedHandleId(key);
  if (idHint) {
    const account = await fetchJson(core.API_BASE + "/" + encodeURIComponent(idHint), { priority });
    if (!account || account.__httpStatus === 404) {
      await forgetHandleId(key);
    } else {
      const accountKey = typeof account.screen_name === "string" ? core.handleKey(account.screen_name) : null;
      if (accountKey === key && account.id) {
        await rememberHandleId(key, account.id, account.screen_name);
        const histories = await resolveHistories(account);
        return core.buildLookupResult(key, { accounts: [] }, account, histories);
      }
      if (accountKey && accountKey !== key) {
        await forgetHandleId(key);
      }
      // If screen_name is missing/unusable, fall through to the suggest/search flow.
    }
  }

  let suggest = { accounts: [] };
  let match = null;
  if (key.length > 1) {
    suggest = await fetchJson(core.API_BASE + "/suggest?query=" + encodeURIComponent(key), {
      allowBadRequest: true,
      priority,
    });
    if (!suggest || suggest.__httpStatus === 400) {
      suggest = { accounts: [] };
    }
    match = core.exactSuggestMatch(suggest, key);
  }
  let account = null;
  let histories = null;
  if (match && !match.placeholder && match.account && match.account.id) {
    const matchedId = match.account.id;
    await rememberHandleId(key, matchedId, match.account.screen_name);
    account = await fetchJson(core.API_BASE + "/" + encodeURIComponent(matchedId), { priority });
    if (account && account.__httpStatus === 404) {
      await forgetHandleId(key);
      account = await lookupViaSearch(key, priority);
    }
    if (!account || account.__httpStatus === 404) {
      const missing = core.buildLookupResult(key, suggest, null, null);
      missing.status = "no_profile";
      return missing;
    }
    if (account.id) {
      await rememberHandleId(key, account.id, account.screen_name || match.account.screen_name);
    }
    histories = await resolveHistories(account);
  } else if (core.shouldFallbackToSearch(suggest, key)) {
    account = await lookupViaSearch(key, priority);
    if (account) {
      if (account.id) await rememberHandleId(key, account.id, account.screen_name);
      histories = await resolveHistories(account);
    }
  }
  return core.buildLookupResult(key, suggest, account, histories);
}

function hasScoredPayload(payload) {
  return Boolean(
    payload &&
      payload.status === "ok" &&
      payload.score_value !== null &&
      payload.score_value !== undefined,
  );
}

async function lookupHandle(handle, options) {
  await Promise.all([ensureCooldownLoaded(), ensurePoolLoaded(), ensureHandleIdsLoaded()]);
  const key = core.handleKey(handle);
  if (!key) {
    return { handle, status: "invalid_handle" };
  }
  const priority = (options && options.priority) || "high";
  const entry = await readableCacheEntry(key);
  const now = Date.now();
  if (entry) {
    const state = core.cacheEntryState(entry, now, PROVISIONAL_TTL_MS);
    if (state === "fresh") return freshResult(entry.payload, entry.fetchedAt, now);
    if (now < blockCooldownUntil) {
      return staleResult(entry.payload, entry.fetchedAt, blockCooldownUntil);
    }
  } else if (now < blockCooldownUntil) {
    return { handle: key, status: "rate_limited", retryAt: blockCooldownUntil };
  }
  if (inflight.has(key)) return inflight.get(key);

  const promise = (async () => {
    const again = await readableCacheEntry(key);
    const startedAt = Date.now();
    if (again) {
      const state = core.cacheEntryState(again, startedAt, PROVISIONAL_TTL_MS);
      if (state === "fresh") return freshResult(again.payload, again.fetchedAt, startedAt);
      if (startedAt < blockCooldownUntil) {
        return staleResult(again.payload, again.fetchedAt, blockCooldownUntil);
      }
    } else if (startedAt < blockCooldownUntil) {
      return { handle: key, status: "rate_limited", retryAt: blockCooldownUntil };
    }

    const previous = again ? again.payload : null;
    const previousFetchedAt = again ? again.fetchedAt : 0;
    if (previous && previous.id) {
      await rememberHandleId(key, previous.id, previous.screen_name);
    }
    try {
      const previousDay = previous ? core.dataDateDayKey(previous.data_date) : null;
      if (previousDay && !core.isDataDateCurrent(previous.data_date, Date.now())) {
        const probeId = (previous && previous.id) || cachedHandleId(key);
        if (probeId) {
          const probe = await probeServerDataDate({ ...(previous || {}), id: probeId }, priority);
          if (probe && probe.rateLimited) {
            return staleResult(
              previous,
              previousFetchedAt,
              probe.retryAt || blockCooldownUntil || Date.now() + PROVISIONAL_TTL_MS,
            );
          }
          if (!probe || !probe.current) {
            return staleResult(
              previous,
              previousFetchedAt,
              probe && Number.isFinite(probe.retryAt) ? probe.retryAt : Date.now() + PROVISIONAL_TTL_MS,
            );
          }
        }
      }
      const fresh = await fetchFreshResult(key, priority);
      const storedAt = Date.now();
      if (hasScoredPayload(previous) && fresh && (fresh.status === "no_score" || fresh.status === "no_profile")) {
        return staleResult(previous, previousFetchedAt, storedAt + PROVISIONAL_TTL_MS);
      }
      await writeCache(key, fresh, storedAt);
      return freshResult(fresh, storedAt, storedAt);
    } catch (error) {
      if (error && error.rateLimited) {
        const retryAt = error.retryAt || blockCooldownUntil || Date.now() + BLOCK_COOLDOWN_MS;
        if (previous) return staleResult(previous, previousFetchedAt, retryAt);
        return {
          handle: key,
          status: "rate_limited",
          retryAt,
          error: error.message,
        };
      }
      if (previous) {
        return staleResult(previous, previousFetchedAt, Date.now() + PROVISIONAL_TTL_MS);
      }
      throw error;
    }
  })().finally(() => {
    inflight.delete(key);
  });

  inflight.set(key, promise);
  return promise;
}

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const type = message && message.type;
  if (type === "LOOKUP") {
    lookupHandle(message.handle, { priority: message.priority })
      .then((result) => sendResponse({ ok: true, result }))
      .catch((error) =>
        sendResponse({
          ok: false,
          error: String(error && error.message ? error.message : error),
          status: error && error.status,
          rateLimited: Boolean(error && error.rateLimited),
          retryAt: error && error.retryAt,
        }),
      );
    return true;
  }
  if (type === "GET_SETTINGS") {
    Promise.all([ensureCooldownLoaded(), getSettings(), chrome.storage.local.get(META_KEY)]).then(
      ([, settings, stored]) => {
        const meta = { ...(stored[META_KEY] || {}) };
        if (blockCooldownUntil > Date.now()) meta.rateLimitedUntil = blockCooldownUntil;
        sendResponse({ ok: true, settings, meta });
      },
    );
    return true;
  }
  if (type === "SET_SETTINGS") {
    getSettings()
      .then((current) => {
        const next = { ...current, ...(message.settings || {}) };
        return chrome.storage.local.set({ [SETTINGS_KEY]: next }).then(() => next);
      })
      .then((settings) => sendResponse({ ok: true, settings }));
    return true;
  }
  if (type === "CLEAR_CACHE") {
    clearCache().then(() => sendResponse({ ok: true }));
    return true;
  }
  if (type === "GET_META") {
    Promise.all([ensureCooldownLoaded(), chrome.storage.local.get(META_KEY)]).then(([, stored]) => {
      const meta = { ...(stored[META_KEY] || {}) };
      if (blockCooldownUntil > Date.now()) meta.rateLimitedUntil = blockCooldownUntil;
      sendResponse({ ok: true, meta });
    });
    return true;
  }
  if (type === "IMPORT_ENV") {
    importEnvPool(message.text, message.fileName)
      .then(sendResponse)
      .catch(() => sendResponse({ ok: false, error: "Could not import that .env file." }));
    return true;
  }
  if (type === "GET_COOKIE_POOL") {
    getPoolSummary()
      .then((pool) => sendResponse({ ok: true, pool }))
      .catch(() => sendResponse({ ok: false, error: "Could not read cookie pool." }));
    return true;
  }
  if (type === "CLEAR_COOKIE_POOL") {
    clearCookiePool()
      .then(sendResponse)
      .catch(() => sendResponse({ ok: false, error: "Could not clear cookie pool." }));
    return true;
  }
  return false;
});
