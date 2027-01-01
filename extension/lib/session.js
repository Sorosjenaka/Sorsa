(function (root) {
  function cookieHeader(cookies) {
    return (cookies || [])
      .filter((cookie) => cookie && cookie.name)
      .map((cookie) => `${cookie.name}=${cookie.value || ""}`)
      .join("; ");
  }

  function normalizeCredential(value) {
    const trimmed = String(value == null ? "" : value).trim();
    if (trimmed.slice(0, 7).toLowerCase() === "cookie:") {
      return trimmed.slice(7).trim();
    }
    return trimmed;
  }

  function looksLikeCookieHeader(value) {
    const cookie = normalizeCredential(value);
    if (!cookie || cookie.includes("\n") || cookie.includes("\r")) return false;
    if (cookie.toLowerCase().startsWith("bearer ")) return false;
    let pairs = 0;
    for (const part of cookie.split(";")) {
      const piece = part.trim();
      if (!piece) continue;
      const eq = piece.indexOf("=");
      if (eq < 0) return false;
      const name = piece.slice(0, eq).trim();
      const val = piece.slice(eq + 1);
      if (!name || /\s/.test(name) || !val.trim()) return false;
      pairs += 1;
    }
    return pairs > 0;
  }

  function utf8Bytes(str) {
    const out = [];
    for (let i = 0; i < str.length; i += 1) {
      const code = str.codePointAt(i);
      if (code > 0xffff) i += 1;
      if (code < 0x80) {
        out.push(code);
      } else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code < 0x10000) {
        out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
      } else {
        out.push(
          0xf0 | (code >> 18),
          0x80 | ((code >> 12) & 0x3f),
          0x80 | ((code >> 6) & 0x3f),
          0x80 | (code & 0x3f),
        );
      }
    }
    return out;
  }

  function slotId(value) {
    const cookie = normalizeCredential(value);
    const bytes = utf8Bytes(cookie);
    let hash = 0xcbf29ce484222325n;
    const prime = 0x100000001b3n;
    const mask = 0xffffffffffffffffn;
    for (const byte of bytes) {
      hash ^= BigInt(byte);
      hash = (hash * prime) & mask;
    }
    const folded = (hash ^ (hash >> 32n)) & 0xffffffffn;
    return "c-" + folded.toString(16).padStart(8, "0");
  }

  function maskToken(value) {
    const text = String(value == null ? "" : value);
    return `******** (${Array.from(text).length} chars)`;
  }

  function unescapeDotenv(value) {
    let out = "";
    for (let i = 0; i < value.length; i += 1) {
      const ch = value[i];
      if (ch !== "\\") {
        out += ch;
        continue;
      }
      if (i + 1 >= value.length) {
        out += "\\";
        break;
      }
      const next = value[i + 1];
      i += 1;
      if (next === "n") out += "\n";
      else if (next === "r") out += "\r";
      else if (next === "\\") out += "\\";
      else out += "\\" + next;
    }
    return out;
  }

  function parseDotenv(text) {
    const env = {};
    const seen = new Set();
    for (let raw of String(text == null ? "" : text).split("\n")) {
      if (raw.endsWith("\r")) raw = raw.slice(0, -1);
      const line = raw.trim();
      if (!line || line.startsWith("#")) continue;
      const eq = line.indexOf("=");
      if (eq < 0) continue;
      const key = line.slice(0, eq).trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      let value = line.slice(eq + 1).trim();
      if (value.length >= 2 && value.startsWith('"') && value.endsWith('"')) {
        value = unescapeDotenv(value.slice(1, -1));
      } else if (value.length >= 2 && value.startsWith("'") && value.endsWith("'")) {
        value = value.slice(1, -1);
      }
      env[key] = value;
    }
    return env;
  }

  function splitCookieList(value) {
    return String(value == null ? "" : value)
      .split("\n")
      .map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line))
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith("#"));
  }

  function parseEnvPool(text) {
    const env = parseDotenv(text);
    const entries = [];
    const seen = new Set();
    let invalidCount = 0;
    const hasTokens = Object.prototype.hasOwnProperty.call(env, "SORSA_TOKENS");
    const hasToken = Object.prototype.hasOwnProperty.call(env, "SORSA_TOKEN");
    function push(raw, source, countEmpty) {
      const cookie = normalizeCredential(raw);
      if (!cookie) {
        if (countEmpty) invalidCount += 1;
        return;
      }
      if (!looksLikeCookieHeader(cookie)) {
        invalidCount += 1;
        return;
      }
      if (seen.has(cookie)) return;
      seen.add(cookie);
      entries.push({ cookie, source, slot: slotId(cookie) });
    }
    if (hasTokens) {
      for (const line of splitCookieList(env.SORSA_TOKENS)) push(line, "SORSA_TOKENS", true);
    }
    if (hasToken) push(env.SORSA_TOKEN, "SORSA_TOKEN", false);
    return { found: hasTokens || hasToken, entries, invalidCount };
  }

  function countdownFromMs(nextProbeAt, nowMs) {
    if (!Number.isFinite(nextProbeAt)) return null;
    return Math.max(0, Math.ceil((nextProbeAt - nowMs) / 1000));
  }

  function summarizePool(pool, nowMs) {
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    const slots = Array.isArray(pool && pool.slots) ? pool.slots : [];
    const keyless = (pool && pool.keyless) || {};
    const entries = slots.map((slot, index) => ({
      index: index + 1,
      slot: slot.slot,
      source: slot.source || "unknown",
      state: slot.limitedSince ? "limited" : "available",
      limitedSince: slot.limitedSince || null,
      nextProbeAt: slot.nextProbeAt || null,
      countdownSecs: countdownFromMs(slot.nextProbeAt, now),
      probeWaitSecs: (slot.probeWaitMs || 0) / 1000,
      limitsHit: slot.limitsHit || 0,
      lastReason: slot.lastReason || null,
      requestsToday: slot.requestsToday || 0,
      masked: maskToken(slot.cookie || ""),
    }));
    const keylessLimited = Boolean(keyless.limitedSince);
    return {
      count: entries.length,
      importedAt: Number.isFinite(pool && pool.importedAt) ? pool.importedAt : null,
      sourceName: (pool && pool.sourceName) || null,
      pathInUse: (pool && pool.pathInUse) || "keyless",
      activeCookie: (pool && pool.activeCookie) || null,
      keyless: {
        state: keylessLimited ? "limited" : "available",
        limitedSince: Number.isFinite(keyless.limitedSince) ? keyless.limitedSince : null,
        nextProbeAt: Number.isFinite(keyless.nextProbeAt) ? keyless.nextProbeAt : null,
        countdownSecs: keylessLimited ? countdownFromMs(keyless.nextProbeAt, now) : null,
        probeWaitSecs: (keyless.probeWaitMs || 0) / 1000,
        lastReason: keyless.lastReason || null,
        requestsToday: keyless.requestsToday || 0,
      },
      entries,
    };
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

  const api = {
    cookieHeader,
    normalizeCredential,
    looksLikeCookieHeader,
    slotId,
    maskToken,
    parseDotenv,
    splitCookieList,
    parseEnvPool,
    countdownFromMs,
    summarizePool,
    accountLabel,
    quotaFromProfile,
    quotaFromStatus,
    countdownSecs,
    pathTimers,
  };
  root.SorsaLensSession = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
