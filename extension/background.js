/* global SorsaLensCore */
importScripts("lib/core.js");

const core = self.SorsaLensCore;
const CACHE_PREFIX = "sorsa-lens:v1:";
const META_KEY = "sorsa-lens:meta";
const SETTINGS_KEY = "sorsa-lens:settings";
const MAX_CONCURRENCY = 3;
const MIN_SPACING_MS = 150;
const MAX_SPACING_MS = 3000;
const MAX_RETRIES = 4;
const MAX_RETRY_WAIT_MS = 60 * 1000;
const BLOCK_COOLDOWN_MS = 30 * 1000;
const SEARCH_COOLDOWN_MS = 10 * 60 * 1000;

const inflight = new Map();
const queue = [];
let active = 0;
let lastStart = 0;
let currentSpacingMs = MIN_SPACING_MS;
let consecutiveBlocks = 0;
let consecutiveSuccesses = 0;
let blockCooldownUntil = 0;
let searchCooldownUntil = 0;
let cachedDataDate = null;
let cachedDataDateAt = 0;

const DEFAULT_SETTINGS = {
  showTags: true,
  showDelta: true,
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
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
  consecutiveBlocks = 0;
  consecutiveSuccesses = 0;
  currentSpacingMs = MIN_SPACING_MS;
  blockCooldownUntil = 0;
  searchCooldownUntil = 0;
  await setMeta({ lastDataDate: null, lastFetchAt: null, clearedAt: Date.now() });
}

function enqueue(task) {
  return new Promise((resolve, reject) => {
    queue.push({ task, resolve, reject });
    pump();
  });
}

function pump() {
  if (active >= MAX_CONCURRENCY || !queue.length) return;
  const wait = Math.max(0, currentSpacingMs - (Date.now() - lastStart));
  if (wait > 0) {
    setTimeout(pump, wait);
    return;
  }
  const job = queue.shift();
  active += 1;
  lastStart = Date.now();
  Promise.resolve()
    .then(job.task)
    .then(job.resolve, job.reject)
    .finally(() => {
      active -= 1;
      pump();
    });
  if (active < MAX_CONCURRENCY) pump();
}

function noteSuccess() {
  consecutiveBlocks = 0;
  consecutiveSuccesses += 1;
  if (consecutiveSuccesses >= 10 && currentSpacingMs > MIN_SPACING_MS) {
    consecutiveSuccesses = 0;
    currentSpacingMs = Math.max(MIN_SPACING_MS, Math.floor(currentSpacingMs * 0.9));
  }
}

function noteBlock() {
  consecutiveSuccesses = 0;
  currentSpacingMs = Math.min(MAX_SPACING_MS, Math.max(currentSpacingMs * 2, MIN_SPACING_MS * 2));
}

async function fetchJson(url, options) {
  const allowBadRequest = Boolean(options && options.allowBadRequest);
  if (Date.now() < blockCooldownUntil) {
    const error = new Error("Sorsa rate limit cooling down");
    error.status = 429;
    error.hardStop = true;
    throw error;
  }
  let attempt = 0;
  let delay = 800;
  while (true) {
    const response = await fetch(url, {
      method: "GET",
      credentials: "omit",
      cache: "no-store",
      headers: { Accept: "application/json" },
    });
    if (response.status === 429 || response.status === 403) {
      consecutiveBlocks += 1;
      noteBlock();
      if (consecutiveBlocks >= 6) {
        blockCooldownUntil = Date.now() + BLOCK_COOLDOWN_MS;
        consecutiveBlocks = 0;
        const error = new Error("Sorsa rate limit or forbidden");
        error.status = response.status;
        error.hardStop = true;
        throw error;
      }
      if (attempt >= MAX_RETRIES) {
        const error = new Error("Sorsa HTTP " + response.status);
        error.status = response.status;
        throw error;
      }
      const retryAfter = Number(response.headers.get("Retry-After"));
      const waitMs = Math.min(
        MAX_RETRY_WAIT_MS,
        Number.isFinite(retryAfter) && retryAfter > 0 ? retryAfter * 1000 : delay,
      );
      await sleep(waitMs);
      delay = Math.min(delay * 2, 16000);
      attempt += 1;
      continue;
    }
    noteSuccess();
    if (response.status === 404) {
      return { __httpStatus: 404 };
    }
    if (response.status === 400 && allowBadRequest) {
      const body = (await response.text()).toLowerCase();
      if (body.includes("please buy premium")) {
        searchCooldownUntil = Date.now() + SEARCH_COOLDOWN_MS;
        const error = new Error("Sorsa search quota limit");
        error.status = 429;
        throw error;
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
  const fetched = await fetchJson(core.API_BASE + "/" + encodeURIComponent(account.id) + "/histories");
  if (fetched && fetched.__httpStatus === 404) return null;
  return fetched;
}

async function lookupViaSearch(key) {
  if (Date.now() < searchCooldownUntil) {
    const error = new Error("Sorsa search limit cooling down");
    error.status = 429;
    throw error;
  }
  const searched = await fetchJson(core.API_BASE + "/search?query=" + encodeURIComponent(key), {
    allowBadRequest: true,
  });
  const searchMatch = core.exactSearchMatch(searched, key);
  return searchMatch && searchMatch.account ? searchMatch.account : null;
}

async function lookupHandle(handle) {
  const key = core.handleKey(handle);
  if (!key) {
    return { handle, status: "invalid_handle" };
  }
  const cached = await readCache(key);
  if (cached) return cached;
  if (inflight.has(key)) return inflight.get(key);

  const promise = enqueue(async () => {
    const again = await readCache(key);
    if (again) return again;
    const suggest = await fetchJson(core.API_BASE + "/suggest?query=" + encodeURIComponent(key));
    const match = core.exactSuggestMatch(suggest, key);
    let account = null;
    let histories = null;
    if (match && !match.placeholder && match.account && match.account.id) {
      account = await fetchJson(core.API_BASE + "/" + encodeURIComponent(match.account.id));
      if (account && account.__httpStatus === 404) {
        account = await lookupViaSearch(key);
      }
      if (!account || account.__httpStatus === 404) {
        const missing = core.buildLookupResult(key, suggest, null, null);
        missing.status = "no_profile";
        await writeCache(key, missing);
        return missing;
      }
      histories = await resolveHistories(account);
    } else if (core.shouldFallbackToSearch(suggest, key) || (match && match.placeholder)) {
      account = await lookupViaSearch(key);
      if (account) {
        histories = await resolveHistories(account);
      }
    }
    const result = core.buildLookupResult(key, suggest, account, histories);
    await writeCache(key, result);
    return result;
  }).finally(() => {
    inflight.delete(key);
  });

  inflight.set(key, promise);
  return promise;
}

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  const type = message && message.type;
  if (type === "LOOKUP") {
    lookupHandle(message.handle)
      .then((result) => sendResponse({ ok: true, result }))
      .catch((error) =>
        sendResponse({
          ok: false,
          error: String(error && error.message ? error.message : error),
          status: error && error.status,
          hardStop: Boolean(error && error.hardStop),
        }),
      );
    return true;
  }
  if (type === "GET_SETTINGS") {
    Promise.all([getSettings(), chrome.storage.local.get(META_KEY)]).then(([settings, stored]) => {
      sendResponse({ ok: true, settings, meta: stored[META_KEY] || {} });
    });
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
    chrome.storage.local.get(META_KEY).then((stored) => {
      sendResponse({ ok: true, meta: stored[META_KEY] || {} });
    });
    return true;
  }
  return false;
});
