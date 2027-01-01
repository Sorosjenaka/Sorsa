/* global SorsaLensCore */
importScripts("lib/core.js");

const core = self.SorsaLensCore;
const cfg = self.SORSA_BG_CONFIG || {};
const CACHE_PREFIX = "sorsa-lens:v1:";
const META_KEY = "sorsa-lens:meta";
const SETTINGS_KEY = "sorsa-lens:settings";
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
const MAX_QUEUE_LEN = Number.isFinite(cfg.MAX_QUEUE_LEN) ? cfg.MAX_QUEUE_LEN : 40;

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

async function readCache(key) {
  const storageKey = CACHE_PREFIX + key;
  const stored = await chrome.storage.local.get(storageKey);
  const entry = stored[storageKey];
  if (!core.isCacheFresh(entry, Date.now())) {
    if (entry) await chrome.storage.local.remove(storageKey);
    return null;
  }
  return entry.payload;
}

async function writeCache(key, payload) {
  const storageKey = CACHE_PREFIX + key;
  await chrome.storage.local.set({
    [storageKey]: { fetchedAt: Date.now(), payload },
  });
  if (payload && payload.data_date) {
    cachedDataDate = payload.data_date;
    cachedDataDateAt = Date.now();
    const stored = await chrome.storage.local.get(META_KEY);
    const next = {
      ...(stored[META_KEY] || {}),
      lastDataDate: payload.data_date,
      lastFetchAt: cachedDataDateAt,
    };
    delete next.clearedAt;
    await chrome.storage.local.set({ [META_KEY]: next });
  }
}

async function knownDataDateToday() {
  if (cachedDataDate && core.isCacheFresh({ fetchedAt: cachedDataDateAt }, Date.now())) {
    return cachedDataDate;
  }
  const stored = await chrome.storage.local.get(META_KEY);
  const meta = stored[META_KEY];
  if (meta && meta.lastDataDate && core.isCacheFresh({ fetchedAt: meta.lastFetchAt }, Date.now())) {
    cachedDataDate = meta.lastDataDate;
    cachedDataDateAt = meta.lastFetchAt;
    return cachedDataDate;
  }
  cachedDataDate = null;
  cachedDataDateAt = 0;
  return null;
}

async function clearCache() {
  const all = await chrome.storage.local.get(null);
  const keys = Object.keys(all).filter((key) => key.startsWith(CACHE_PREFIX));
  if (keys.length) await chrome.storage.local.remove(keys);
  cachedDataDate = null;
  cachedDataDateAt = 0;
  dataDateInflight = null;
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
  if (pumpTimer && typeof pumpTimer.unref === "function") pumpTimer.unref();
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

async function fetchJson(url, options) {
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

async function resolveHistories(account) {
  if (!account || !account.id) return null;
  const hasDelta = account.score_delta !== null && account.score_delta !== undefined && account.score_delta !== "";
  const cachedDate = await knownDataDateToday();
  if (hasDelta && cachedDate) {
    return { histories: [{ date: cachedDate, score_delta: account.score_delta }] };
  }
  const underRatePressure =
    currentSpacingMs > MIN_SPACING_MS || Date.now() < pauseUntil || Date.now() < blockCooldownUntil;
  if (hasDelta && underRatePressure) {
    return null;
  }
  if (hasDelta && dataDateInflight) {
    const sharedDate = await dataDateInflight;
    if (sharedDate) {
      return { histories: [{ date: sharedDate, score_delta: account.score_delta }] };
    }
    return null;
  }
  const run = (async () => {
    try {
      const fetched = await fetchJson(core.API_BASE + "/" + encodeURIComponent(account.id) + "/histories", {
        priority: hasDelta ? "high" : "low",
      });
      if (fetched && fetched.__httpStatus === 404) return null;
      const date = core.dataDateFromHistory(fetched);
      if (date) {
        cachedDataDate = date;
        cachedDataDateAt = Date.now();
      }
      return fetched;
    } catch {
      return null;
    }
  })();
  if (hasDelta) {
    dataDateInflight = run
      .then((fetched) => core.dataDateFromHistory(fetched) || cachedDataDate)
      .finally(() => {
        dataDateInflight = null;
      });
  }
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

async function lookupHandle(handle, options) {
  await ensureCooldownLoaded();
  const key = core.handleKey(handle);
  if (!key) {
    return { handle, status: "invalid_handle" };
  }
  const cached = await readCache(key);
  if (cached) return cached;
  if (Date.now() < blockCooldownUntil) {
    return { handle: key, status: "rate_limited", retryAt: blockCooldownUntil };
  }
  if (inflight.has(key)) return inflight.get(key);

  const priority = (options && options.priority) || "high";
  const promise = (async () => {
    const again = await readCache(key);
    if (again) return again;
    if (Date.now() < blockCooldownUntil) {
      return { handle: key, status: "rate_limited", retryAt: blockCooldownUntil };
    }
    try {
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
        account = await fetchJson(core.API_BASE + "/" + encodeURIComponent(match.account.id), {
          priority,
        });
        if (account && account.__httpStatus === 404) {
          account = await lookupViaSearch(key, priority);
        }
        if (!account || account.__httpStatus === 404) {
          const missing = core.buildLookupResult(key, suggest, null, null);
          missing.status = "no_profile";
          await writeCache(key, missing);
          return missing;
        }
        histories = await resolveHistories(account);
      } else if (core.shouldFallbackToSearch(suggest, key)) {
        account = await lookupViaSearch(key, priority);
        if (account) {
          histories = await resolveHistories(account);
        }
      }
      const result = core.buildLookupResult(key, suggest, account, histories);
      await writeCache(key, result);
      return result;
    } catch (error) {
      if (error && error.rateLimited) {
        return {
          handle: key,
          status: "rate_limited",
          retryAt: error.retryAt || blockCooldownUntil || Date.now() + BLOCK_COOLDOWN_MS,
          error: error.message,
        };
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
  return false;
});
