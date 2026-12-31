/* global SorsaLensCore, SorsaLensSelectors */
(function () {
  const core = globalThis.SorsaLensCore;
  const selectors = globalThis.SorsaLensSelectors;
  if (!core || !selectors) return;

  const BADGE_CLASS = "sorsa-lens-badge";
  const MARK_ATTR = "data-sorsa-lens";
  const ERROR_RETRY_MS = 30 * 1000;
  const pending = new Map();
  const resolved = new Map();
  let settings = { showTags: true, showDelta: true };
  let scanTimer = null;
  let scanQueued = false;
  let dailyTimer = null;
  const queuedRoots = new Set();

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
    if (!entry) return false;
    if (entry.result && entry.result.status === "error") {
      return Date.now() < entry.retryAt;
    }
    return core.isCacheFresh({ fetchedAt: entry.fetchedAt }, Date.now());
  }

  function lookup(handle) {
    const key = core.handleKey(handle);
    if (!key) return Promise.resolve({ status: "invalid_handle" });
    const cached = resolved.get(key);
    if (cacheFresh(cached)) return Promise.resolve(cached.result);
    if (pending.has(key)) return pending.get(key);
    const promise = send({ type: "LOOKUP", handle: key }).then((response) => {
      pending.delete(key);
      const result =
        !response || !response.ok
          ? { handle: key, status: "error", error: response && response.error }
          : response.result;
      resolved.set(key, {
        result,
        fetchedAt: Date.now(),
        retryAt: Date.now() + ERROR_RETRY_MS,
      });
      return result;
    });
    pending.set(key, promise);
    return promise;
  }

  function badgeTitle(result) {
    if (!result || result.status === "no_profile") return "No Sorsa profile";
    if (result.status === "error") return "Sorsa data unavailable";
    const parts = [];
    if (result.score_value !== null && result.score_value !== undefined) {
      parts.push("Sorsa " + result.score_value);
    }
    if (result.tier) parts.push(result.tier);
    if (result.tags && result.tags.length) parts.push(result.tags.join(", "));
    if (result.score_delta !== null && result.score_delta !== undefined) {
      parts.push("Δ " + result.score_delta);
    }
    if (result.data_date) parts.push(result.data_date);
    return parts.join(" · ") || "Sorsa";
  }

  function renderBadge(target, handle, result) {
    if (!target || !target.isConnected) return;
    const parent = target.parentElement;
    if (!parent) return;
    let badge = target.nextElementSibling;
    if (badge && badge.classList && badge.classList.contains(BADGE_CLASS) && badge.dataset.sorsaLensFor !== handle.toLowerCase()) {
      badge.remove();
      badge = null;
    }
    if (!badge || !badge.classList || !badge.classList.contains(BADGE_CLASS)) {
      badge = document.createElement("a");
      badge.className = BADGE_CLASS;
      badge.target = "_blank";
      badge.rel = "noopener noreferrer";
      target.insertAdjacentElement("afterend", badge);
    }

    const key = handle.toLowerCase();
    badge.dataset.sorsaLensFor = key;
    badge.dataset.status = result.status || "";
    badge.dataset.scoreValue = result.score_value === null || result.score_value === undefined ? "" : String(result.score_value);
    badge.dataset.scoreDelta = result.score_delta === null || result.score_delta === undefined ? "" : String(result.score_delta);
    badge.dataset.tags = (result.tags || []).join("|");
    badge.dataset.tier = result.tier || "";
    badge.dataset.fetchedAt = String(Date.now());
    badge.href = core.PROFILE_BASE + encodeURIComponent(handle);
    badge.title = badgeTitle(result);
    badge.setAttribute("aria-label", badge.title);

    const tier = core.tierForScore(result.score_value);
    badge.style.setProperty("--sorsa-lens-color", result.status === "ok" ? tier.color : "#9ca3af");
    badge.replaceChildren();

    if (result.status === "no_profile") {
      badge.classList.add("sorsa-lens-empty");
      badge.textContent = "no Sorsa";
      return;
    }
    badge.classList.remove("sorsa-lens-empty");
    if (result.status === "error") {
      badge.classList.add("sorsa-lens-empty");
      badge.textContent = "Sorsa ?";
      return;
    }

    const score = document.createElement("span");
    score.className = "sorsa-lens-score";
    score.textContent = core.formatScore(result.score_value) || "—";
    badge.appendChild(score);

    if (settings.showDelta && result.score_delta !== null && result.score_delta !== undefined) {
      const delta = document.createElement("span");
      const value = Number(result.score_delta);
      delta.className = "sorsa-lens-delta " + (value > 0 ? "up" : value < 0 ? "down" : "flat");
      delta.textContent = core.formatDelta(result.score_delta);
      badge.appendChild(delta);
    }

    if (settings.showTags && result.tags && result.tags.length) {
      const tags = document.createElement("span");
      tags.className = "sorsa-lens-tags";
      tags.textContent = result.tags.slice(0, 2).join(" · ");
      badge.appendChild(tags);
    }
  }

  function existingBadge(target) {
    const badge = target && target.nextElementSibling;
    if (badge && badge.classList && badge.classList.contains(BADGE_CLASS)) return badge;
    return null;
  }

  function shouldSkip(target, key) {
    if (target.getAttribute(MARK_ATTR) !== key) return false;
    const badge = existingBadge(target);
    if (!badge || badge.dataset.sorsaLensFor !== key) return false;
    if (badge.dataset.status === "error") {
      const fetchedAt = Number(badge.dataset.fetchedAt || 0);
      return Date.now() < fetchedAt + ERROR_RETRY_MS;
    }
    const fetchedAt = Number(badge.dataset.fetchedAt || 0);
    return core.isCacheFresh({ fetchedAt }, Date.now());
  }

  async function decorate(target, handle) {
    const normalized = core.normalizeHandle(handle);
    if (!normalized || !target) return;
    const key = normalized.toLowerCase();
    if (shouldSkip(target, key)) return;
    target.setAttribute(MARK_ATTR, key);
    const result = await lookup(normalized);
    if (!target.isConnected) return;
    if (target.getAttribute(MARK_ATTR) !== key) return;
    renderBadge(target, normalized, result || { status: "error" });
  }

  function scanScope(scope) {
    const regions = selectors.identityRegions(scope);
    for (const region of regions) {
      const targets = selectors.findHandleTargets(region);
      for (const item of targets) {
        decorate(item.element, item.handle);
      }
    }
    if (typeof selectors.findFallbackHandleTargets === "function") {
      for (const item of selectors.findFallbackHandleTargets(scope)) {
        decorate(item.element, item.handle);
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
  }

  function isOwnBadgeNode(node) {
    return Boolean(node && node.classList && node.classList.contains(BADGE_CLASS));
  }

  function clearBadges() {
    resolved.clear();
    document.querySelectorAll("[" + MARK_ATTR + "]").forEach((node) => node.removeAttribute(MARK_ATTR));
    document.querySelectorAll("." + BADGE_CLASS).forEach((node) => node.remove());
    queueScan(document);
  }

  function scheduleDailyRefresh() {
    if (dailyTimer) clearTimeout(dailyTimer);
    const wait = Math.max(1000, core.nextUtcMidnightMs(Date.now()) - Date.now() + 1000);
    dailyTimer = setTimeout(() => {
      clearBadges();
      scheduleDailyRefresh();
    }, wait);
  }

  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      if (!mutation.addedNodes || !mutation.addedNodes.length) continue;
      for (const node of mutation.addedNodes) {
        if (node.nodeType !== 1 || isOwnBadgeNode(node)) continue;
        queueScan(node);
      }
    }
  });

  observer.observe(document.documentElement, { childList: true, subtree: true });

  send({ type: "GET_SETTINGS" }).then((response) => {
    if (response && response.ok && response.settings) settings = response.settings;
    scanScope(document);
    scheduleDailyRefresh();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local") return;
    if (changes["sorsa-lens:settings"]) {
      settings = { showTags: true, showDelta: true, ...(changes["sorsa-lens:settings"].newValue || {}) };
      clearBadges();
    }
    const metaChange = changes["sorsa-lens:meta"];
    if (metaChange) {
      const prevCleared = metaChange.oldValue && metaChange.oldValue.clearedAt;
      const nextCleared = metaChange.newValue && metaChange.newValue.clearedAt;
      if (nextCleared && nextCleared !== prevCleared) {
        clearBadges();
      }
    }
  });
})();
