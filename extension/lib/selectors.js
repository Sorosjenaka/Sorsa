(function (root, factory) {
  const api = factory();
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else {
    root.SorsaLensSelectors = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : self, function () {
  const IDENTITY_REGION =
    '[data-testid="User-Name"], [data-testid="UserName"], [data-testid="UserCell"], [data-testid="HoverCard"]';

  function identityRegions(root) {
    const scope = root && root.querySelectorAll ? root : document;
    const found = [...scope.querySelectorAll(IDENTITY_REGION)];
    if (scope !== document && typeof scope.matches === "function" && scope.matches(IDENTITY_REGION)) {
      found.unshift(scope);
    }
    return found;
  }

  function handleFromHref(href) {
    if (!href) return null;
    try {
      const url = new URL(href, "https://x.com");
      const host = url.hostname.toLowerCase().replace(/^www\./, "");
      if (host && host !== "x.com" && host !== "twitter.com") return null;
      const first = url.pathname.split("/").filter(Boolean)[0] || "";
      return first || null;
    } catch {
      const match = String(href).match(/^\/([A-Za-z0-9_]{1,15})(?:[/?#]|$)/);
      return match ? match[1] : null;
    }
  }

  function exactAtText(element) {
    const text = (element.textContent || "").replace(/[\s\u200b]/g, "");
    const match = text.match(/^@([A-Za-z0-9_]{1,15})$/);
    return match ? match[1] : null;
  }

  function isLeafHandleNode(element) {
    const handle = exactAtText(element);
    if (!handle) return null;
    if ([...element.children].some((child) => exactAtText(child) === handle)) return null;
    return handle;
  }

  function findHandleTargets(region) {
    const targets = [];
    if (!region || !region.querySelectorAll) return targets;
    const seen = new Set();

    for (const anchor of region.querySelectorAll("a[href]")) {
      const fromHref = handleFromHref(anchor.getAttribute("href") || anchor.href);
      const fromText = exactAtText(anchor);
      const handle = fromText || fromHref;
      if (!handle) continue;
      if (fromText && fromHref && fromText.toLowerCase() !== fromHref.toLowerCase()) continue;
      if (!fromText && fromHref && !(anchor.textContent || "").includes("@")) continue;
      if (seen.has(anchor)) continue;
      seen.add(anchor);
      targets.push({ element: anchor, handle });
    }

    if (!targets.length) {
      for (const node of region.querySelectorAll("span, div, a")) {
        const handle = isLeafHandleNode(node);
        if (!handle) continue;
        targets.push({ element: node, handle });
        break;
      }
    }
    return targets;
  }

  function findFallbackHandleTargets(root) {
    const scope = root && root.querySelectorAll ? root : document;
    const targets = [];
    const seen = new Set();
    const nodes = [];
    if (scope.matches && (scope.matches("a[href]") || scope.matches("span"))) nodes.push(scope);
    nodes.push(...scope.querySelectorAll("a[href], span"));
    for (const node of nodes) {
      if (node.closest(".sorsa-lens-badge")) continue;
      const handle = isLeafHandleNode(node);
      if (!handle) continue;
      const anchor = node.closest("a[href]");
      const element = anchor && exactAtText(anchor) === handle ? anchor : node;
      if (seen.has(element)) continue;
      if (element.closest(IDENTITY_REGION)) continue;
      seen.add(element);
      targets.push({ element, handle });
    }
    return targets;
  }

  return {
    IDENTITY_REGION,
    identityRegions,
    handleFromHref,
    exactAtText,
    findHandleTargets,
    findFallbackHandleTargets,
  };
});
