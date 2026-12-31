/* global SorsaLensCore, SorsaLensSelectors */
(function () {
  const core = globalThis.SorsaLensCore;
  const selectors = globalThis.SorsaLensSelectors;
  if (!core || !selectors) return;

  const BADGE_CLASS = "sorsa-lens-badge";
  const MARK_ATTR = "data-sorsa-lens";
  const pending = new Map();
  let settings = { showTags: true, showDelta: true };
  let scanTimer = null;
  let scanQueued = false;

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

  function lookup(handle) {
    const key = core.handleKey(handle);
    if (!key) return Promise.resolve({ status: "invalid_handle" });
    if (pending.has(key)) return pending.get(key);
    const promise = send({ type: "LOOKUP", handle: key }).then((response) => {
      pending.delete(key);
      if (!response || !response.ok) {
        return { handle: key, status: "error", error: response && response.error };
      }
      return response.result;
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

  async function decorate(target, handle) {
    const normalized = core.normalizeHandle(handle);
    if (!normalized || !target) return;
    if (target.getAttribute(MARK_ATTR) === normalized.toLowerCase() && target.nextElementSibling && target.nextElementSibling.classList.contains(BADGE_CLASS)) {
      return;
    }
    target.setAttribute(MARK_ATTR, normalized.toLowerCase());
    const result = await lookup(normalized);
    if (!target.isConnected) return;
    if (target.getAttribute(MARK_ATTR) !== normalized.toLowerCase()) return;
    renderBadge(target, normalized, result || { status: "error" });
  }

  function scan() {
    scanQueued = false;
    const regions = selectors.identityRegions(document);
    for (const region of regions) {
      const targets = selectors.findHandleTargets(region);
      for (const item of targets) {
        decorate(item.element, item.handle);
      }
    }
    if (typeof selectors.findFallbackHandleTargets === "function") {
      for (const item of selectors.findFallbackHandleTargets(document)) {
        decorate(item.element, item.handle);
      }
    }
  }

  function queueScan() {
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

  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      if (mutation.addedNodes && mutation.addedNodes.length) {
        queueScan();
        return;
      }
    }
  });

  observer.observe(document.documentElement, { childList: true, subtree: true });

  send({ type: "GET_SETTINGS" }).then((response) => {
    if (response && response.ok && response.settings) settings = response.settings;
    scan();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local") return;
    if (changes["sorsa-lens:settings"]) {
      settings = { showTags: true, showDelta: true, ...(changes["sorsa-lens:settings"].newValue || {}) };
      document.querySelectorAll("[" + MARK_ATTR + "]").forEach((node) => node.removeAttribute(MARK_ATTR));
      document.querySelectorAll("." + BADGE_CLASS).forEach((node) => node.remove());
      queueScan();
    }
    if (changes["sorsa-lens:meta"] && changes["sorsa-lens:meta"].newValue && changes["sorsa-lens:meta"].newValue.clearedAt) {
      document.querySelectorAll("[" + MARK_ATTR + "]").forEach((node) => node.removeAttribute(MARK_ATTR));
      document.querySelectorAll("." + BADGE_CLASS).forEach((node) => node.remove());
      queueScan();
    }
  });
})();
