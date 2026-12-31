(function (root) {
  function cookieHeader(cookies) {
    return (cookies || [])
      .filter((cookie) => cookie && cookie.name)
      .map((cookie) => `${cookie.name}=${cookie.value || ""}`)
      .join("; ");
  }

  function accountLabel(profile) {
    if (!profile || typeof profile !== "object") return "unknown";
    return (
      profile.email ||
      profile.name ||
      profile.username ||
      profile.screen_name ||
      profile.id ||
      "unknown"
    );
  }

  function firstPresent(object, keys) {
    for (const key of keys) {
      if (object && object[key] !== undefined && object[key] !== null && object[key] !== "") {
        return object[key];
      }
    }
    return undefined;
  }

  function quotaFromProfile(profile) {
    if (!profile || typeof profile !== "object") {
      return { state: "unknown", used: "unknown", remaining: "unknown", reset: "unknown" };
    }
    const used = firstPresent(profile, [
      "searches_used",
      "search_used",
      "requests_used",
      "used",
    ]);
    const remaining = firstPresent(profile, [
      "searches_remaining",
      "search_remaining",
      "requests_remaining",
      "remaining",
    ]);
    const reset = firstPresent(profile, [
      "quota_reset",
      "reset_at",
      "searches_reset",
      "reset",
    ]);
    if (used === undefined && remaining === undefined && reset === undefined) {
      return { state: "unknown", used: "unknown", remaining: "unknown", reset: "unknown" };
    }
    return {
      state: "reported",
      used: used === undefined ? "unknown" : used,
      remaining: remaining === undefined ? "unknown" : remaining,
      reset: reset === undefined ? "unknown" : reset,
    };
  }

  function quotaFromStatus(status) {
    if (!status || typeof status !== "object") {
      return { state: "unknown", used: "unknown", remaining: "unknown", reset: "unknown" };
    }
    const used = status.auth_requests_today;
    if (used === undefined || used === null) {
      return { state: "unknown", used: "unknown", remaining: "unknown", reset: "unknown" };
    }
    return {
      state: status.quota_state || "tracked",
      used,
      remaining: "unknown",
      reset: "unknown",
    };
  }

  function countdownSecs(nextProbeAt, nowMs) {
    if (!nextProbeAt) return null;
    const when = Date.parse(nextProbeAt);
    if (Number.isNaN(when)) return null;
    return Math.max(0, Math.ceil((when - nowMs) / 1000));
  }

  function pathTimers(status, nowMs) {
    const recovery = (status && status.recovery) || status || {};
    return {
      path: recovery.path_in_use || status.path_in_use || "unknown",
      keyless: countdownSecs(recovery.keyless_next_probe_at || status.keyless_next_probe_at, nowMs),
      account: countdownSecs(recovery.account_next_probe_at || status.account_next_probe_at, nowMs),
    };
  }

  const api = { cookieHeader, accountLabel, quotaFromProfile, quotaFromStatus, countdownSecs, pathTimers };
  root.SorsaLensSession = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
