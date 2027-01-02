/* global SorsaLensCore, SorsaLensSelectors */
(function () {
  const core = globalThis.SorsaLensCore;
  const selectors = globalThis.SorsaLensSelectors;
  if (!core || !selectors) return;

  const BADGE_CLASS = "sorsa-lens-badge";
  const STRIP_CLASS = "sorsa-lens-composer-scores";
  const CACHE_PREFIX = "sorsa-lens:v1:";
  const composerIds = new WeakMap();
  const composersByKey = new Map();
  let composerSeq = 0;
  const MARK_ATTR = "data-sorsa-lens";
  const contentConfig =
    globalThis.SORSA_CONTENT_CONFIG && typeof globalThis.SORSA_CONTENT_CONFIG === "object"
      ? globalThis.SORSA_CONTENT_CONFIG
      : {};
  const ERROR_RETRY_MS =
    Number.isFinite(contentConfig.ERROR_RETRY_MS) && contentConfig.ERROR_RETRY_MS >= 0
      ? contentConfig.ERROR_RETRY_MS
      : 15 * 1000;
  const PROVISIONAL_TTL_MS =
    Number.isFinite(contentConfig.PROVISIONAL_TTL_MS) && contentConfig.PROVISIONAL_TTL_MS >= 0
      ? contentConfig.PROVISIONAL_TTL_MS
      : core.PROVISIONAL_TTL_MS;
  const STALE_RETRY_MIN_MS =
    Number.isFinite(contentConfig.STALE_RETRY_MIN_MS) && contentConfig.STALE_RETRY_MIN_MS >= 0
      ? contentConfig.STALE_RETRY_MIN_MS
      : 1500;
  const RETRY_SLACK_MS =
    Number.isFinite(contentConfig.RETRY_SLACK_MS) && contentConfig.RETRY_SLACK_MS >= 0
      ? contentConfig.RETRY_SLACK_MS
      : 1000;
  const VIEWPORT_SETTLE_MS = 180;
  const pending = new Map();
  const resolved = new Map();
  const observedMeta = new WeakMap();
  const settleTimers = new WeakMap();
  const deferredVisible = new Set();
  let settings = { showTags: true, showDelta: true, showMentions: false };
  let scanTimer = null;
  let scanQueued = false;
  let dailyTimer = null;
  let retryTimer = null;
  let rateLimitTimer = null;
  let staleTimer = null;
  let staleTimerAt = 0;
  let lastUrl = typeof location !== "undefined" ? location.href : "";
  const queuedRoots = new Set();

  const viewportObserver =
    typeof IntersectionObserver === "function"
      ? new IntersectionObserver(
          (entries) => {
            for (const entry of entries) {
              const target = entry.target;
              const existingTimer = settleTimers.get(target);
              if (!entry.isIntersecting) {
                if (existingTimer) {
                  clearTimeout(existingTimer);
                  settleTimers.delete(target);
                }
                continue;
              }
              const meta = observedMeta.get(target);
              if (!meta || existingTimer) continue;
              const timer = setTimeout(() => {
                settleTimers.delete(target);
                const latest = observedMeta.get(target);
                if (!latest || !target.isConnected) return;
                if (isTabHidden()) {
                  deferredVisible.add(target);
                  return;
                }
                viewportObserver.unobserve(target);
                observedMeta.delete(target);
                fetchAndRender(target, latest.handle, latest.priority);
              }, VIEWPORT_SETTLE_MS);
              if (timer && typeof timer.unref === "function") timer.unref();
              settleTimers.set(target, timer);
            }
          },
          { rootMargin: "100px 0px" },
        )
      : null;

  function isTabHidden() {
    return typeof document !== "undefined" && document.visibilityState === "hidden";
  }

  function isProvisionalResult(result, nowMs) {
    if (!result) return false;
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    if (core.dataDateDayKey(result.data_date)) {
      return !core.isDataDateCurrent(result.data_date, now);
    }
    return result.status === "no_profile" || result.status === "no_score";
  }

  function isStaleResult(result, nowMs) {
    if (!result) return false;
    if (result.stale === true) return true;
    if (result.status !== "ok") return false;
    return isProvisionalResult(result, nowMs);
  }

  function retryAtFor(result, fetchedAt, nowMs) {
    if (!result) return 0;
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    if (Number.isFinite(result.retryAt) && result.retryAt > 0) return result.retryAt;
    const at = Number.isFinite(fetchedAt) && fetchedAt > 0 ? fetchedAt : now;
    if (result.status === "error" || result.status === "rate_limited") return now + ERROR_RETRY_MS;
    if (result.stale === true) return at + PROVISIONAL_TTL_MS;
    if (isProvisionalResult(result, now)) return at + PROVISIONAL_TTL_MS;
    return 0;
  }

  function hasScore(result) {
    return Boolean(
      result && result.status === "ok" && result.score_value !== null && result.score_value !== undefined,
    );
  }

  function needsLastGood(previous, incoming) {
    if (!hasScore(previous) || !incoming) return false;
    return (
      incoming.status === "no_score" ||
      incoming.status === "no_profile" ||
      incoming.status === "error" ||
      incoming.status === "rate_limited"
    );
  }

  function preserveLastGood(previous, incoming, nowMs) {
    if (!hasScore(previous)) return null;
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    const retryAt =
      incoming && Number.isFinite(incoming.retryAt) && incoming.retryAt > now
        ? incoming.retryAt
        : now + (incoming ? PROVISIONAL_TTL_MS : ERROR_RETRY_MS);
    return { ...previous, stale: true, retryAt };
  }

  async function readLocalCache(key) {
    try {
      if (!chrome || !chrome.storage || !chrome.storage.local || typeof chrome.storage.local.get !== "function") {
        return null;
      }
      const storageKey = CACHE_PREFIX + key;
      const stored = await chrome.storage.local.get(storageKey);
      const entry = stored && stored[storageKey];
      if (!entry || typeof entry !== "object" || !entry.payload || typeof entry.payload !== "object") return null;
      const now = Date.now();
      const state = core.cacheEntryState(entry, now, PROVISIONAL_TTL_MS);
      if (state !== "fresh" && state !== "stale" && state !== "expired") return null;
      const payload = entry.payload;
      const cached = {
        result: payload,
        fetchedAt: entry.fetchedAt,
        retryAt: retryAtFor(payload, entry.fetchedAt, now),
      };
      resolved.set(key, cached);
      return cached;
    } catch {
      return null;
    }
  }

  function removeOwnBadge(badge) {
    if (!badge) return;
    if (badge.dataset) badge.dataset.sorsaOwnRemove = "1";
    badge.remove();
  }

  function send(message) {
    return new Promise((resolve) => {
      try {
        chrome.runtime.sendMessage(message, (response) => {
          if (chrome.runtime.lastError) {
            resolve({ ok: false, error: chrome.runtime.lastError.message });
            return;
          }
          resolve(response || { ok: false });
        });
      } catch (error) {
        resolve({ ok: false, error: String(error) });
      }
    });
  }

  function cacheFresh(entry) {
    if (!entry || !entry.result) return false;
    const now = Date.now();
    const result = entry.result;
    if (
      (result.status === "error" || result.status === "rate_limited" || result.stale === true) &&
      Number.isFinite(entry.retryAt)
    ) {
      return now < entry.retryAt;
    }
    return core.cacheEntryState({ fetchedAt: entry.fetchedAt, payload: result }, now, PROVISIONAL_TTL_MS) === "fresh";
  }

  function lookup(handle, priority) {
    const key = core.handleKey(handle);
    if (!key) return Promise.resolve({ status: "invalid_handle" });
    const cached = resolved.get(key);
    if (cacheFresh(cached)) return Promise.resolve(cached.result);
    if (pending.has(key)) return pending.get(key);
    const promise = send({ type: "LOOKUP", handle: key, priority: priority || "high" }).then((response) => {
      pending.delete(key);
      const now = Date.now();
      const previousEntry = resolved.get(key) || null;
      const previous = previousEntry ? previousEntry.result : null;
      const incoming = response && response.ok && response.result ? response.result : null;
      let result;
      let fetchedAt;
      if (incoming && !needsLastGood(previous, incoming)) {
        result = incoming;
        fetchedAt = Number.isFinite(incoming.fetchedAt) && incoming.fetchedAt > 0 ? incoming.fetchedAt : now;
      } else {
        const preserved = preserveLastGood(previous, incoming, now);
        if (preserved) {
          result = preserved;
          fetchedAt =
            previousEntry && Number.isFinite(previousEntry.fetchedAt) && previousEntry.fetchedAt > 0
              ? previousEntry.fetchedAt
              : Number.isFinite(previous && previous.fetchedAt)
                ? previous.fetchedAt
                : now;
        } else if (incoming) {
          result = incoming;
          fetchedAt = Number.isFinite(incoming.fetchedAt) && incoming.fetchedAt > 0 ? incoming.fetchedAt : now;
        } else {
          result = { handle: key, status: "error", error: response && response.error };
          fetchedAt = now;
        }
      }
      const retryAt = retryAtFor(result, fetchedAt, now);
      resolved.set(key, { result, fetchedAt, retryAt });
      return result;
    });
    pending.set(key, promise);
    return promise;
  }

  function badgeState(result, entry) {
    const now = Date.now();
    const payload = result || { status: "error" };
    const fetchedAt =
      entry && Number.isFinite(entry.fetchedAt) && entry.fetchedAt > 0
        ? entry.fetchedAt
        : Number.isFinite(payload.fetchedAt) && payload.fetchedAt > 0
          ? payload.fetchedAt
          : now;
    const retryAt =
      entry && Number.isFinite(entry.retryAt) && entry.retryAt > 0
        ? entry.retryAt
        : retryAtFor(payload, fetchedAt, now);
    return {
      result: payload,
      fetchedAt,
      retryAt,
      stale: isStaleResult(payload, now),
    };
  }

  function badgeTitle(result, state) {
    if (!result || result.status === "no_profile") return "No Sorsa profile";
    const retryAt = state && Number.isFinite(state.retryAt) ? state.retryAt : result.retryAt;
    if (result.status === "rate_limited") {
      const secs = Number.isFinite(retryAt) ? Math.max(1, Math.ceil((retryAt - Date.now()) / 1000)) : 60;
      return "Sorsa rate limit · retrying automatically in " + secs + "s";
    }
    if (result.status === "error") return "Sorsa data unavailable";
    const parts = [];
    if (result.score_value !== null && result.score_value !== undefined) {
      parts.push("Sorsa " + result.score_value);
    } else {
      parts.push("Sorsa score not available yet");
    }
    if (result.tier) parts.push(result.tier);
    if (result.tags && result.tags.length) parts.push(result.tags.join(", "));
    if (result.score_delta !== null && result.score_delta !== undefined) {
      parts.push("Δ " + result.score_delta);
    }
    if (result.data_date) parts.push(result.data_date);
    if (state && state.stale) {
      const secs = Number.isFinite(retryAt) ? Math.max(0, Math.ceil((retryAt - Date.now()) / 1000)) : 0;
      parts.push(
        secs > 0
          ? "showing last score · next check in " + secs + "s"
          : "showing last score · checking for today's update",
      );
    }
    return parts.join(" · ") || "Sorsa";
  }

  function armBadgeRetry(result, state) {
    if (!result) return;
    if (result.status === "error") {
      scheduleErrorRetry();
    } else if (result.status === "rate_limited") {
      scheduleRateLimitRetry(state.retryAt);
    } else if (state.stale && state.retryAt > Date.now()) {
      scheduleStaleRetry(state.retryAt);
    }
  }

  function isEmptyBadge(result) {
    return (
      result.status === "no_profile" ||
      result.status === "no_score" ||
      result.status === "error" ||
      result.status === "rate_limited"
    );
  }

  function placementFor(target) {
    return selectors.badgeHost(target) || target;
  }

  function renderBadge(target, handle, result, entry) {
    if (!target || !target.isConnected) return;
    if (selectors.isEditableContext(target)) {
      removeBadgeNear(target);
      return;
    }
    const host = placementFor(target);
    if (!host || !host.parentElement || selectors.isEditableContext(host)) return;
    let badge = host.nextElementSibling;
    if (badge && badge.classList && badge.classList.contains(BADGE_CLASS) && badge.dataset.sorsaLensFor !== handle.toLowerCase()) {
      removeOwnBadge(badge);
      badge = null;
    }
    if (!badge || !badge.classList || !badge.classList.contains(BADGE_CLASS)) {
      badge = document.createElement("a");
      badge.className = BADGE_CLASS;
      badge.target = "_blank";
      badge.rel = "noopener noreferrer";
      host.insertAdjacentElement("afterend", badge);
    }

    const key = handle.toLowerCase();
    const view = badgeState(result, entry);
    const payload = view.result;
    const label = core.badgeLabel(payload, settings);
    badge.dataset.sorsaLensFor = key;
    badge.dataset.status = payload.status || "";
    badge.dataset.scoreValue = payload.score_value === null || payload.score_value === undefined ? "" : String(payload.score_value);
    badge.dataset.scoreDelta = payload.score_delta === null || payload.score_delta === undefined ? "" : String(payload.score_delta);
    badge.dataset.tags = (payload.tags || []).join("|");
    badge.dataset.tier = payload.tier || "";
    badge.dataset.label = label;
    badge.dataset.fetchedAt = String(view.fetchedAt);
    badge.dataset.dataDate = payload.data_date || "";
    badge.dataset.stale = view.stale ? "true" : "false";
    badge.dataset.retryAt = view.retryAt > 0 ? String(view.retryAt) : "";
    badge.href = core.PROFILE_BASE + encodeURIComponent(handle);
    badge.title = badgeTitle(payload, view);
    badge.setAttribute("aria-label", badge.title);
    badge.setAttribute("contenteditable", "false");
    badge.setAttribute("draggable", "false");
    const delta = Number(payload.score_delta);
    badge.dataset.deltaSign = !settings.showDelta || !Number.isFinite(delta) || delta === 0 ? "flat" : delta > 0 ? "up" : "down";

    const tier = core.tierForScore(payload.score_value);
    badge.style.setProperty("--sorsa-lens-color", payload.status === "ok" ? tier.color : "#9ca3af");
    armBadgeRetry(payload, view);
    badge.replaceChildren();
    badge.classList.toggle("sorsa-lens-empty", isEmptyBadge(payload));
  }

  function scheduleStaleRetry(retryAt) {
    if (!Number.isFinite(retryAt) || retryAt <= 0) return;
    if (staleTimer) {
      if (retryAt >= staleTimerAt) return;
      clearTimeout(staleTimer);
      staleTimer = null;
      staleTimerAt = 0;
    }
    const waitMs = Math.max(STALE_RETRY_MIN_MS, retryAt - Date.now() + RETRY_SLACK_MS);
    staleTimerAt = retryAt;
    staleTimer = setTimeout(() => {
      staleTimer = null;
      staleTimerAt = 0;
      const now = Date.now();
      let nextRetryAt = 0;
      for (const [key, entry] of resolved.entries()) {
        if (!entry || !entry.result) continue;
        if (!isStaleResult(entry.result, now)) continue;
        if (entry.retryAt <= now) {
          resolved.delete(key);
        } else if (!nextRetryAt || entry.retryAt < nextRetryAt) {
          nextRetryAt = entry.retryAt;
        }
      }
      if (nextRetryAt) scheduleStaleRetry(nextRetryAt);
      const staleBadges = document.querySelectorAll("." + BADGE_CLASS + "[data-status='ok'][data-stale='true']");
      if (staleBadges.length || nextRetryAt) queueScan(document);
    }, waitMs);
    if (staleTimer && typeof staleTimer.unref === "function") staleTimer.unref();
  }

  function scheduleRateLimitRetry(retryAt) {
    if (rateLimitTimer) return;
    const waitMs = Number.isFinite(retryAt) ? Math.max(1500, retryAt - Date.now() + 1000) : 60 * 1000;
    rateLimitTimer = setTimeout(() => {
      rateLimitTimer = null;
      for (const [key, entry] of resolved.entries()) {
        if (entry && entry.result && entry.result.status === "rate_limited" && Date.now() >= entry.retryAt) {
          resolved.delete(key);
        }
      }
      const limited = document.querySelectorAll("." + BADGE_CLASS + "[data-status='rate_limited']");
      if (!limited.length) return;
      queueScan(document);
    }, waitMs);
    if (rateLimitTimer && typeof rateLimitTimer.unref === "function") rateLimitTimer.unref();
  }

  function retryRateLimitedBadges() {
    if (rateLimitTimer) {
      clearTimeout(rateLimitTimer);
      rateLimitTimer = null;
    }
    for (const [key, entry] of resolved.entries()) {
      const result = entry && entry.result;
      if (!result) continue;
      if (result.status === "rate_limited" || (result.status === "ok" && result.stale === true)) {
        resolved.delete(key);
      }
    }
    const badges = document.querySelectorAll(
      "." + BADGE_CLASS + "[data-status='rate_limited'], ." + BADGE_CLASS + "[data-status='ok'][data-stale='true']",
    );
    for (const badge of badges) {
      if (badge.closest && badge.closest("." + STRIP_CLASS)) continue;
      const host = badge.previousElementSibling;
      if (host) clearMarkTree(host);
      removeOwnBadge(badge);
    }
    queueScan(document);
  }

  function scheduleErrorRetry() {
    if (retryTimer) return;
    retryTimer = setTimeout(() => {
      retryTimer = null;
      const errored = document.querySelectorAll("." + BADGE_CLASS + "[data-status='error']");
      if (!errored.length) return;
      for (const badge of errored) {
        const key = badge.dataset.sorsaLensFor;
        if (key) {
          const entry = resolved.get(key);
          if (entry && entry.result && entry.result.status === "error" && Date.now() >= entry.retryAt) {
            resolved.delete(key);
          }
        }
      }
      queueScan(document);
    }, ERROR_RETRY_MS + 1000);
    if (retryTimer && typeof retryTimer.unref === "function") retryTimer.unref();
  }

  function clearMarkTree(node) {
    if (!node) return;
    if (node.removeAttribute) node.removeAttribute(MARK_ATTR);
    if (node.querySelectorAll) {
      node.querySelectorAll("[" + MARK_ATTR + "]").forEach((child) => child.removeAttribute(MARK_ATTR));
    }
  }

  function purgeStaleBadges(scope) {
    const root = scope && scope.querySelectorAll ? scope : document;
    const badges = [];
    if (root.matches && root.matches("." + BADGE_CLASS)) badges.push(root);
    badges.push(...root.querySelectorAll("." + BADGE_CLASS));
    for (const badge of badges) {
      if (badge.closest("." + STRIP_CLASS)) continue;
      const host = badge.previousElementSibling;
      const expected = badge.dataset.sorsaLensFor;
      if (!host || !expected) {
        removeOwnBadge(badge);
        continue;
      }
      const fromText = selectors.exactAtText(host);
      if (fromText) {
        if (fromText.toLowerCase() !== expected) {
          clearMarkTree(host);
          removeOwnBadge(badge);
        }
        continue;
      }
      if (host.matches && host.matches("a[href]")) {
        if (typeof selectors.anchorContainsHandle === "function" && selectors.anchorContainsHandle(host, expected)) {
          continue;
        }
        const fromHref = selectors.handleFromHref(host.getAttribute("href") || host.href);
        const validHref = fromHref ? core.handleKey(fromHref) : null;
        if (validHref && validHref !== expected) {
          clearMarkTree(host);
          removeOwnBadge(badge);
        }
      }
    }
  }

  function existingBadge(target) {
    const host = placementFor(target);
    const badge = host && host.nextElementSibling;
    if (badge && badge.classList && badge.classList.contains(BADGE_CLASS)) return badge;
    return null;
  }

  function removeBadgeNear(target) {
    const badge = existingBadge(target);
    if (badge) removeOwnBadge(badge);
    if (target && target.removeAttribute) target.removeAttribute(MARK_ATTR);
  }

  function purgeEditableBadges(root) {
    const scope = root && root.querySelectorAll ? root : document;
    const badges = [];
    if (scope.matches && scope.matches("." + BADGE_CLASS)) badges.push(scope);
    badges.push(...scope.querySelectorAll("." + BADGE_CLASS));
    for (const badge of badges) {
      const host = badge.previousElementSibling;
      if (selectors.isEditableContext(badge) || (host && selectors.isEditableContext(host))) {
        clearMarkTree(host);
        removeOwnBadge(badge);
      }
    }
  }

  function shouldSkip(target, key) {
    if (target.getAttribute(MARK_ATTR) !== key) return false;
    const badge = existingBadge(target);
    if (!badge || badge.dataset.sorsaLensFor !== key) return false;
    const now = Date.now();
    const status = badge.dataset.status || "";
    const fetchedAt = Number(badge.dataset.fetchedAt || 0);
    if (status === "rate_limited") {
      const retryAt = Number(badge.dataset.retryAt || 0);
      return retryAt > 0 && now < retryAt;
    }
    if (status === "error") {
      return fetchedAt > 0 && now < fetchedAt + ERROR_RETRY_MS;
    }
    if (badge.dataset.stale === "true") {
      const retryAt = Number(badge.dataset.retryAt || 0);
      if (retryAt > 0) return now < retryAt;
      return fetchedAt > 0 && now < fetchedAt + PROVISIONAL_TTL_MS;
    }
    const payload = { status, data_date: badge.dataset.dataDate || null };
    return core.cacheEntryState({ fetchedAt, payload }, now, PROVISIONAL_TTL_MS) === "fresh";
  }

  async function fetchAndRender(target, normalized, priority) {
    const key = normalized.toLowerCase();
    if (!target || !target.isConnected) return;
    if (target.getAttribute(MARK_ATTR) !== key) return;
    if (selectors.isEditableContext(target)) {
      removeBadgeNear(target);
      return;
    }
    const result = await lookup(normalized, priority);
    if (!target.isConnected) return;
    if (target.getAttribute(MARK_ATTR) !== key) return;
    if (selectors.isEditableContext(target)) {
      removeBadgeNear(target);
      return;
    }
    renderBadge(target, normalized, result || { status: "error" }, resolved.get(key) || null);
  }

  async function decorate(target, handle, priority) {
    const normalized = core.normalizeHandle(handle);
    if (!normalized || !target) return;
    if (selectors.isEditableContext(target)) {
      removeBadgeNear(target);
      return;
    }
    const key = normalized.toLowerCase();
    if (shouldSkip(target, key)) return;
    const prevObs = observedMeta.get(target);
    if (prevObs && prevObs.handle.toLowerCase() === key && target.getAttribute(MARK_ATTR) === key) {
      return;
    }
    target.setAttribute(MARK_ATTR, key);

    const memCached = resolved.get(key);
    if (cacheFresh(memCached)) {
      renderBadge(target, normalized, memCached.result, memCached);
      return;
    }
    const localCached = await readLocalCache(key);
    if (!target.isConnected || target.getAttribute(MARK_ATTR) !== key) return;
    if (localCached) {
      renderBadge(target, normalized, localCached.result, localCached);
      if (cacheFresh(localCached)) return;
    }
    if (isTabHidden()) {
      observedMeta.set(target, { handle: normalized, priority: priority || "high" });
      deferredVisible.add(target);
      return;
    }
    if (viewportObserver) {
      observedMeta.set(target, { handle: normalized, priority: priority || "high" });
      viewportObserver.observe(target);
      return;
    }
    fetchAndRender(target, normalized, priority);
  }

  function composerKey(composer) {
    if (!composerIds.has(composer)) {
      composerSeq += 1;
      composerIds.set(composer, String(composerSeq));
    }
    const key = composerIds.get(composer);
    composersByKey.set(key, composer);
    return key;
  }

  function overlayHost(composer) {
    let host = composer.parentElement;
    while (host && host !== document.body && selectors.isEditableContext(host)) {
      host = host.parentElement;
    }
    return host || document.body;
  }

  function ensureStrip(composer) {
    const host = overlayHost(composer);
    const key = composerKey(composer);
    let strip = host.querySelector("." + STRIP_CLASS + "[data-sorsa-composer='" + key + "']");
    if (!strip) {
      strip = document.createElement("div");
      strip.className = STRIP_CLASS;
      strip.dataset.sorsaComposer = key;
      strip.setAttribute("contenteditable", "false");
      strip.setAttribute("aria-hidden", "false");
      host.appendChild(strip);
    }
    positionStrip(strip, composer, host);
    return strip;
  }

  function positionStrip(strip, composer, host) {
    const rect = composer.getBoundingClientRect();
    if (host === document.body) {
      strip.style.position = "fixed";
      strip.style.left = rect.left + "px";
      strip.style.top = rect.bottom + 4 + "px";
      return;
    }
    if (host.style.position === "" || host.style.position === "static") {
      host.style.position = "relative";
    }
    const hostRect = host.getBoundingClientRect();
    strip.style.position = "absolute";
    strip.style.left = rect.left - hostRect.left + "px";
    strip.style.top = rect.bottom - hostRect.top + 4 + "px";
  }

  function renderComposerBadge(strip, handle, result, entry) {
    const key = handle.toLowerCase();
    let badge = strip.querySelector("." + BADGE_CLASS + "[data-sorsa-lens-for='" + key + "']");
    if (!badge) {
      badge = document.createElement("a");
      badge.className = BADGE_CLASS;
      badge.target = "_blank";
      badge.rel = "noopener noreferrer";
      strip.appendChild(badge);
    }
    const mention = document.createElement("span");
    mention.className = "sorsa-lens-mention";
    mention.dataset.handle = "@" + handle;
    mention.setAttribute("aria-hidden", "true");
    const view = badgeState(result, entry);
    const payload = view.result;
    badge.dataset.sorsaLensFor = key;
    badge.dataset.status = payload.status || "";
    badge.dataset.scoreValue = payload.score_value === null || payload.score_value === undefined ? "" : String(payload.score_value);
    badge.dataset.scoreDelta = payload.score_delta === null || payload.score_delta === undefined ? "" : String(payload.score_delta);
    badge.dataset.tags = (payload.tags || []).join("|");
    badge.dataset.tier = payload.tier || "";
    badge.dataset.label = core.badgeLabel(payload, settings);
    badge.dataset.fetchedAt = String(view.fetchedAt);
    badge.dataset.dataDate = payload.data_date || "";
    badge.dataset.stale = view.stale ? "true" : "false";
    badge.dataset.retryAt = view.retryAt > 0 ? String(view.retryAt) : "";
    badge.href = core.PROFILE_BASE + encodeURIComponent(handle);
    badge.title = "@" + handle + " · " + badgeTitle(payload, view);
    badge.setAttribute("aria-label", badge.title);
    badge.setAttribute("contenteditable", "false");
    const delta = Number(payload.score_delta);
    badge.dataset.deltaSign = !settings.showDelta || !Number.isFinite(delta) || delta === 0 ? "flat" : delta > 0 ? "up" : "down";
    const tier = core.tierForScore(payload.score_value);
    badge.style.setProperty("--sorsa-lens-color", payload.status === "ok" ? tier.color : "#9ca3af");
    armBadgeRetry(payload, view);
    badge.replaceChildren(mention);
    badge.classList.toggle("sorsa-lens-empty", isEmptyBadge(payload));
  }

  async function decorateComposer(composer, handle) {
    const normalized = core.normalizeHandle(handle);
    if (!normalized || !composer || !composer.isConnected) return;
    const before = composer.textContent;
    const strip = ensureStrip(composer);
    const result = await lookup(normalized);
    if (!composer.isConnected) return;
    if (composer.textContent !== before) {
      // Typing continued while the lookup ran. The next scan will refresh the overlay.
    }
    renderComposerBadge(
      strip,
      normalized,
      result || { status: "error" },
      resolved.get(normalized.toLowerCase()) || null,
    );
  }

  function scanComposers(scope) {
    const mentions = selectors.findComposerMentions(scope && scope.querySelectorAll ? scope : document);
    const live = new Map();
    for (const item of mentions) {
      const key = composerKey(item.composer);
      if (!live.has(key)) live.set(key, { composer: item.composer, handles: new Set() });
      live.get(key).handles.add(item.handle.toLowerCase());
      decorateComposer(item.composer, item.handle);
    }
    document.querySelectorAll("." + STRIP_CLASS).forEach((strip) => {
      const composer = composersByKey.get(strip.dataset.sorsaComposer);
      if (!composer || !composer.isConnected) {
        strip.remove();
        return;
      }
      const scopeNode = scope && scope.querySelectorAll ? scope : document;
      if (scopeNode !== document && scopeNode !== composer && !scopeNode.contains(composer)) return;
      const entry = live.get(strip.dataset.sorsaComposer);
      const handles = entry ? entry.handles : new Set();
      strip.querySelectorAll("." + BADGE_CLASS).forEach((badge) => {
        if (!handles.has(badge.dataset.sorsaLensFor)) badge.remove();
      });
      if (!handles.size) strip.remove();
    });
  }

  function scanScope(scope) {
    const root = scope && scope.querySelectorAll ? scope : document;
    purgeEditableBadges(root);
    purgeStaleBadges(root);
    scanComposers(scope);
    if (scope && scope !== document && selectors.isEditableContext(scope)) return;
    const regions = selectors.identityRegions(scope);
    for (const region of regions) {
      const isPrimary =
        !selectors.PRIMARY_IDENTITY_REGION ||
        (typeof region.matches === "function" && region.matches(selectors.PRIMARY_IDENTITY_REGION));
      if (!isPrimary && !settings.showMentions) continue;
      const priority = isPrimary ? "high" : "low";
      const targets = selectors.findHandleTargets(region);
      for (const item of targets) {
        decorate(item.element, item.handle, priority);
      }
    }
    if (settings.showMentions && typeof selectors.findFallbackHandleTargets === "function") {
      for (const item of selectors.findFallbackHandleTargets(scope)) {
        decorate(item.element, item.handle, "low");
      }
    }
  }

  function scanRoot(node) {
    if (!node || node === document || node === document.documentElement || node === document.body) {
      scanScope(document);
      return;
    }
    const region = node.closest && node.closest(selectors.IDENTITY_REGION);
    if (region) scanScope(region);
    scanScope(node);
  }

  function scan() {
    scanQueued = false;
    const roots = [...queuedRoots];
    queuedRoots.clear();
    if (!roots.length || roots.some((node) => node === document || node === document.documentElement || node === document.body)) {
      scanScope(document);
      return;
    }
    for (const root of roots) {
      if (root && root.isConnected) scanRoot(root);
    }
  }

  function queueScan(root) {
    queuedRoots.add(root || document);
    if (scanQueued) return;
    scanQueued = true;
    if (scanTimer) return;
    scanTimer = setTimeout(() => {
      scanTimer = null;
      const run = () => scan();
      if (typeof requestIdleCallback === "function") {
        requestIdleCallback(run, { timeout: 400 });
      } else {
        requestAnimationFrame(run);
      }
    }, 120);
    if (scanTimer && typeof scanTimer.unref === "function") scanTimer.unref();
  }

  function isOwnBadgeNode(node) {
    return Boolean(node && node.classList && node.classList.contains(BADGE_CLASS));
  }

  function clearBadges() {
    resolved.clear();
    deferredVisible.clear();
    if (staleTimer) {
      clearTimeout(staleTimer);
      staleTimer = null;
      staleTimerAt = 0;
    }
    if (viewportObserver) viewportObserver.disconnect();
    document.querySelectorAll("[" + MARK_ATTR + "]").forEach((node) => node.removeAttribute(MARK_ATTR));
    document.querySelectorAll("." + BADGE_CLASS).forEach((node) => removeOwnBadge(node));
    document.querySelectorAll("." + STRIP_CLASS).forEach((node) => node.remove());
    queueScan(document);
  }

  function scheduleDailyRefresh() {
    if (dailyTimer) clearTimeout(dailyTimer);
    const wait = Math.max(1000, core.nextUtcMidnightMs(Date.now()) - Date.now() + 1000);
    dailyTimer = setTimeout(() => {
      clearBadges();
      scheduleDailyRefresh();
    }, wait);
    if (dailyTimer && typeof dailyTimer.unref === "function") dailyTimer.unref();
  }

  function isHandleRelevantMutation(mutation, element, node) {
    if (mutation.type === "attributes") return true;
    const text = (node && node.textContent) || "";
    if (text.includes("@")) return true;
    if (element.hasAttribute && element.hasAttribute(MARK_ATTR)) return true;
    if (element.closest && element.closest("[" + MARK_ATTR + "]")) return true;
    const next = element.nextElementSibling;
    if (next && isOwnBadgeNode(next)) return true;
    return false;
  }

  const observer = new MutationObserver((mutations) => {
    if (typeof location !== "undefined" && location.href !== lastUrl) {
      lastUrl = location.href;
      queueScan(document);
    }
    for (const mutation of mutations) {
      if (mutation.type === "attributes" || mutation.type === "characterData") {
        const node = mutation.target;
        const element = node && node.nodeType === 1 ? node : node && node.parentElement;
        if (!element) continue;
        if (isOwnBadgeNode(element) || (element.closest && element.closest("." + BADGE_CLASS))) continue;
        if (selectors.isEditableContext(element)) {
          purgeEditableBadges(element);
          queueScan(document);
          continue;
        }
        if (!isHandleRelevantMutation(mutation, element, node)) continue;
        const region = element.closest && element.closest(selectors.IDENTITY_REGION);
        if (region) {
          queueScan(region);
        } else if (
          (element.matches && (element.matches("a[href]") || element.hasAttribute(MARK_ATTR))) ||
          (element.closest && element.closest("a[href], [" + MARK_ATTR + "]"))
        ) {
          queueScan(element.parentElement || element);
        } else if (mutation.type === "characterData" && (node.textContent || "").includes("@")) {
          queueScan(element);
        }
        continue;
      }
      if (mutation.removedNodes && mutation.removedNodes.length) {
        let badgeRemoved = false;
        for (const removed of mutation.removedNodes) {
          if (removed.nodeType !== 1) continue;
          if (isOwnBadgeNode(removed)) {
            if (removed.dataset && removed.dataset.sorsaOwnRemove === "1") continue;
            badgeRemoved = true;
            break;
          }
          if (removed.querySelector) {
            const inner = removed.querySelector("." + BADGE_CLASS);
            if (inner && (!inner.dataset || inner.dataset.sorsaOwnRemove !== "1")) {
              badgeRemoved = true;
              break;
            }
          }
        }
        if (badgeRemoved && mutation.target && mutation.target.isConnected && !selectors.isEditableContext(mutation.target)) {
          queueScan(mutation.target);
        }
      }
      if (!mutation.addedNodes || !mutation.addedNodes.length) continue;
      for (const node of mutation.addedNodes) {
        if (node.nodeType !== 1 || isOwnBadgeNode(node)) continue;
        if (node.classList && node.classList.contains(STRIP_CLASS)) continue;
        if (selectors.isEditableContext(node)) {
          purgeEditableBadges(node);
          queueScan(document);
          continue;
        }
        queueScan(node);
      }
    }
  });

  observer.observe(document.documentElement, {
    childList: true,
    subtree: true,
    attributes: true,
    characterData: true,
    attributeFilter: ["contenteditable", "role", "data-testid", "href"],
  });

  if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("popstate", () => {
      if (typeof location !== "undefined") lastUrl = location.href;
      queueScan(document);
    });
  }

  if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
    document.addEventListener("visibilitychange", () => {
      if (isTabHidden()) return;
      for (const target of [...deferredVisible]) {
        deferredVisible.delete(target);
        if (!target || !target.isConnected) continue;
        const meta = observedMeta.get(target);
        if (!meta) continue;
        if (viewportObserver) {
          viewportObserver.observe(target);
        } else {
          fetchAndRender(target, meta.handle, meta.priority);
        }
      }
      queueScan(document);
    });
  }

  send({ type: "GET_SETTINGS" }).then((response) => {
    if (response && response.ok && response.settings) {
      settings = { showTags: true, showDelta: true, showMentions: false, ...response.settings };
    }
    scanScope(document);
    scheduleDailyRefresh();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local") return;
    if (changes["sorsa-lens:settings"]) {
      settings = {
        showTags: true,
        showDelta: true,
        showMentions: false,
        ...(changes["sorsa-lens:settings"].newValue || {}),
      };
      clearBadges();
    }
    const metaChange = changes["sorsa-lens:meta"];
    if (metaChange) {
      const prevCleared = metaChange.oldValue && metaChange.oldValue.clearedAt;
      const nextCleared = metaChange.newValue && metaChange.newValue.clearedAt;
      if (nextCleared && nextCleared !== prevCleared) {
        clearBadges();
      }
      const prevPoolChanged = metaChange.oldValue && metaChange.oldValue.poolChangedAt;
      const nextPoolChanged = metaChange.newValue && metaChange.newValue.poolChangedAt;
      if (nextPoolChanged && nextPoolChanged !== prevPoolChanged) {
        retryRateLimitedBadges();
      }
    }
  });
})();
