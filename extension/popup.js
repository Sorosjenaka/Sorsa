const showTags = document.getElementById("showTags");
const showDelta = document.getElementById("showDelta");
const showMentions = document.getElementById("showMentions");
const limitState = document.getElementById("limitState");
const lastDate = document.getElementById("lastDate");
const clearCache = document.getElementById("clearCache");
const status = document.getElementById("status");
let rateLimitedUntil = 0;

function send(message) {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(message, (response) => {
      resolve(response || { ok: false });
    });
  });
}

function formatDate(value) {
  if (!value) return "—";
  return String(value).replace("T00:00:00Z", " UTC");
}

function renderLimitState() {
  if (!limitState) return;
  if (rateLimitedUntil && rateLimitedUntil > Date.now()) {
    const secs = Math.max(1, Math.ceil((rateLimitedUntil - Date.now()) / 1000));
    limitState.textContent = `Rate limited · auto-retry in ${secs}s`;
    return;
  }
  limitState.textContent = "Ready";
}

async function refresh() {
  const response = await send({ type: "GET_SETTINGS" });
  if (!response.ok) {
    status.textContent = "Could not read settings.";
    return;
  }
  showTags.checked = Boolean(response.settings.showTags);
  showDelta.checked = Boolean(response.settings.showDelta);
  if (showMentions) showMentions.checked = Boolean(response.settings.showMentions);
  rateLimitedUntil = Number(response.meta && response.meta.rateLimitedUntil) || 0;
  renderLimitState();
  lastDate.textContent = formatDate(response.meta && response.meta.lastDataDate);
}

showTags.addEventListener("change", async () => {
  await send({ type: "SET_SETTINGS", settings: { showTags: showTags.checked } });
});

showDelta.addEventListener("change", async () => {
  await send({ type: "SET_SETTINGS", settings: { showDelta: showDelta.checked } });
});

if (showMentions) {
  showMentions.addEventListener("change", async () => {
    await send({ type: "SET_SETTINGS", settings: { showMentions: showMentions.checked } });
  });
}

clearCache.addEventListener("click", async () => {
  const response = await send({ type: "CLEAR_CACHE" });
  status.textContent = response.ok ? "Cache cleared." : "Could not clear cache.";
  lastDate.textContent = "—";
  rateLimitedUntil = 0;
  renderLimitState();
});

const envFile = document.getElementById("envFile");
const clearPool = document.getElementById("clearPool");
const poolCount = document.getElementById("poolCount");
const poolPath = document.getElementById("poolPath");
const poolKeyless = document.getElementById("poolKeyless");
const poolSlots = document.getElementById("poolSlots");
let currentPool = null;

function formatCountdown(nextProbeAt) {
  if (!Number.isFinite(nextProbeAt)) return "—";
  const secs = Math.max(0, Math.ceil((nextProbeAt - Date.now()) / 1000));
  return `${secs}s`;
}

function slotStateText(entry) {
  if (entry.state !== "limited") return "available";
  const reason = entry.lastReason ? String(entry.lastReason).replace(/_/g, " ") : "";
  let text = reason ? `limited (${reason})` : "limited";
  if (Number.isFinite(entry.nextProbeAt)) {
    text += ` · retry in ${formatCountdown(entry.nextProbeAt)}`;
  }
  return text;
}

function renderPool() {
  const pool = currentPool;
  const count = pool && Number.isFinite(pool.count) ? pool.count : 0;
  if (poolCount) {
    poolCount.textContent = count ? `${count} cookie${count === 1 ? "" : "s"}` : "none";
  }
  if (poolPath) {
    if (!count) poolPath.textContent = "keyless";
    else if (pool.pathInUse === "account" && pool.activeCookie) {
      poolPath.textContent = `account · ${pool.activeCookie}`;
    } else if (pool.pathInUse === "waiting") {
      poolPath.textContent = "waiting for probe";
    } else {
      poolPath.textContent = "keyless";
    }
  }
  if (poolKeyless) {
    const keyless = (pool && pool.keyless) || {};
    if (count && keyless.state === "limited") {
      poolKeyless.textContent = formatCountdown(keyless.nextProbeAt);
    } else {
      poolKeyless.textContent = count ? "not limited" : "—";
    }
  }
  if (poolSlots) {
    const entries = pool && Array.isArray(pool.entries) ? pool.entries : [];
    poolSlots.replaceChildren();
    poolSlots.hidden = entries.length === 0;
    for (const entry of entries) {
      const item = document.createElement("li");
      const head = document.createElement("div");
      head.textContent = `#${entry.index} ${entry.slot} · ${entry.source}`;
      const meta = document.createElement("div");
      meta.className = "slot-meta";
      meta.textContent = `${slotStateText(entry)} · ${entry.masked || "********"}`;
      item.append(head, meta);
      poolSlots.appendChild(item);
    }
  }
}

async function refreshPool() {
  const response = await send({ type: "GET_COOKIE_POOL" });
  if (response.ok && response.pool) {
    currentPool = response.pool;
    renderPool();
  }
}

setInterval(renderPool, 1000);
setInterval(refreshPool, 3000);

if (envFile) {
  envFile.addEventListener("change", async () => {
    const file = envFile.files && envFile.files[0];
    if (!file) return;
    try {
      if (file.size > 512 * 1024) {
        status.textContent = "That .env file is too large.";
        return;
      }
      const text = await file.text();
      const response = await send({ type: "IMPORT_ENV", text, fileName: file.name });
      if (!response.ok) {
        status.textContent = response.error || "Could not import that .env file.";
        return;
      }
      currentPool = response.pool;
      renderPool();
      const skipped = Number(response.skipped) || 0;
      const noun = response.imported === 1 ? "cookie" : "cookies";
      status.textContent = `Imported ${response.imported} ${noun} from .env${skipped ? ` (${skipped} skipped)` : ""}. Kept locally in this browser.`;
      await refresh();
    } catch (_err) {
      status.textContent = "Could not read that .env file.";
    } finally {
      envFile.value = "";
    }
  });
}

if (clearPool) {
  clearPool.addEventListener("click", async () => {
    const response = await send({ type: "CLEAR_COOKIE_POOL" });
    if (!response.ok) {
      status.textContent = response.error || "Could not clear cookie pool.";
      return;
    }
    currentPool = response.pool || null;
    renderPool();
    status.textContent = "Cookie pool cleared.";
    await refresh();
  });
}

const loginState = document.getElementById("loginState");
const accountName = document.getElementById("accountName");
const quotaUsed = document.getElementById("quotaUsed");
const quotaRemaining = document.getElementById("quotaRemaining");
const quotaReset = document.getElementById("quotaReset");
const copyToken = document.getElementById("copyToken");
const downloadToken = document.getElementById("downloadToken");
const statusFile = document.getElementById("statusFile");
const session = globalThis.SorsaLensSession;
let currentToken = "";
let loadedStatus = null;

function renderTimers() {
  renderLimitState();
  const pathInUse = document.getElementById("pathInUse");
  const keylessCountdown = document.getElementById("keylessCountdown");
  const accountCountdown = document.getElementById("accountCountdown");
  if (!loadedStatus) {
    pathInUse.textContent = "unknown";
    keylessCountdown.textContent = "unknown";
    accountCountdown.textContent = "unknown";
    return;
  }
  const timers = session.pathTimers(loadedStatus, Date.now());
  pathInUse.textContent = String(timers.path);
  keylessCountdown.textContent = timers.keyless === null ? "unknown" : `${timers.keyless}s`;
  accountCountdown.textContent = timers.account === null ? "unknown" : `${timers.account}s`;
}

setInterval(renderTimers, 1000);

function showQuota(quota) {
  quotaUsed.textContent = String(quota.used);
  quotaRemaining.textContent = String(quota.remaining);
  quotaReset.textContent = String(quota.reset);
}

async function readSessionCookies() {
  const groups = await Promise.all([
    chrome.cookies.getAll({ domain: "sorsa.io" }),
    chrome.cookies.getAll({ url: "https://api.sorsa.io/" }),
    chrome.cookies.getAll({ url: "https://app.sorsa.io/" }),
  ]);
  const seen = new Set();
  const cookies = [];
  for (const cookie of groups.flat()) {
    const key = `${cookie.name}=${cookie.value}`;
    if (seen.has(key)) continue;
    seen.add(key);
    cookies.push(cookie);
  }
  return cookies;
}

async function refreshSession() {
  showQuota(session.quotaFromProfile(null));
  try {
    const cookies = await readSessionCookies();
    currentToken = session.cookieHeader(cookies);
    if (!currentToken) {
      loginState.textContent = "logged out";
      accountName.textContent = "unknown";
      return;
    }
    const response = await fetch("https://api.sorsa.io/v1/users/me", {
      credentials: "include",
      headers: { Accept: "application/json" },
    });
    if (response.status === 401) {
      loginState.textContent = "logged out";
      accountName.textContent = "unknown";
      currentToken = "";
      return;
    }
    if (!response.ok) {
      loginState.textContent = "unknown";
      accountName.textContent = "unknown";
      return;
    }
    const profile = await response.json();
    loginState.textContent = "logged in";
    accountName.textContent = String(session.accountLabel(profile));
    showQuota(session.quotaFromProfile(profile));
  } catch (_err) {
    loginState.textContent = "unknown";
    accountName.textContent = "unknown";
  }
}

copyToken.addEventListener("click", async () => {
  if (!currentToken) {
    status.textContent = "No logged-in Sorsa session to copy.";
    return;
  }
  await navigator.clipboard.writeText(currentToken);
  status.textContent = "Token copied. Paste it into the sorsa-lens token file.";
});

downloadToken.addEventListener("click", () => {
  if (!currentToken) {
    status.textContent = "No logged-in Sorsa session to download.";
    return;
  }
  const blob = new Blob([`${currentToken}\n`], { type: "text/plain" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = "sorsa-lens-token";
  link.click();
  URL.revokeObjectURL(url);
  status.textContent = "Token file downloaded. Keep it private.";
});

statusFile.addEventListener("change", async () => {
  const file = statusFile.files && statusFile.files[0];
  if (!file) return;
  try {
    const parsed = JSON.parse(await file.text());
    loadedStatus = parsed;
    renderTimers();
    const quota = session.quotaFromStatus(parsed);
    if (quota.state !== "unknown") showQuota(quota);
    status.textContent =
      quota.state === "unknown"
        ? "Status file has no tracked quota. Remaining stays unknown."
        : "Loaded CLI tracked count. Remaining and reset stay unknown unless the API reported them.";
  } catch (_err) {
    status.textContent = "Could not read that status file.";
  }
});

refresh();
refreshPool();
refreshSession();
