(function (root, factory) {
  const api = factory();
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else {
    root.SorsaLensSelectors = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : self, function () {
  const PRIMARY_IDENTITY_REGION =
    '[data-testid="User-Name"], [data-testid="UserName"], [data-testid="UserCell"], [data-testid="HoverCard"], [data-testid="TypeaheadUser"]';

  const IDENTITY_REGION =
    PRIMARY_IDENTITY_REGION + ', [data-testid="UserDescription"], [data-testid="socialContext"]';

  const EDITABLE_SELECTOR = [
    "textarea",
    "input",
    "[contenteditable]:not([contenteditable='false'])",
    "[data-testid^='tweetTextarea']",
    ".DraftEditor-root",
    "[role='textbox']",
    "[data-testid='dmComposerTextInput']",
    "[data-testid='dm-composer-textarea']",
  ].join(", ");

  function isEditableContext(element) {
    if (!element || typeof element.closest !== "function") return false;
    if (element.closest(EDITABLE_SELECTOR)) return true;
    const editable = element.closest("[contenteditable]");
    return Boolean(editable && editable.getAttribute("contenteditable") !== "false");
  }

  function badgeHost(element) {
    if (!element || typeof element.closest !== "function") return element;
    const link = element.closest("a[href]");
    if (!link) return element;
    if (link === element) return link;
    const handle = exactAtText(element);
    if (!handle) return link;
    const wanted = handle.toLowerCase();
    const linkHref = handleFromHref(link.getAttribute("href") || link.href);
    if (linkHref && linkHref.toLowerCase() !== wanted) return element;
    if (linkHref && linkHref.toLowerCase() === wanted) return link;
    const linkText = exactAtText(link);
    if (linkText && linkText.toLowerCase() === wanted) return link;
    return element;
  }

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
    const text = (element.textContent || "").replace(/[\s\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g, "");
    const match = text.match(/^@([A-Za-z0-9_]{1,15})$/);
    return match ? match[1] : null;
  }

  function containsMention(text, handle) {
    if (!/^[A-Za-z0-9_]{1,15}$/.test(String(handle || ""))) return false;
    const cleaned = String(text || "").replace(/[\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g, "");
    const pattern = new RegExp(`(^|[^A-Za-z0-9_])@${handle}(?![A-Za-z0-9_])`, "i");
    return pattern.test(cleaned);
  }

  function joinedTextChunks(element) {
    if (!element || !element.childNodes || !element.childNodes.length) {
      return (element && element.textContent) || "";
    }
    const parts = [];
    const stack = [element];
    while (stack.length) {
      const node = stack.pop();
      if (!node) continue;
      if (node.nodeType === 3) {
        if (node.textContent) parts.push(node.textContent);
      } else if (node.childNodes && node.childNodes.length) {
        for (let i = node.childNodes.length - 1; i >= 0; i -= 1) {
          stack.push(node.childNodes[i]);
        }
      }
    }
    return parts.join(" ");
  }

  function anchorContainsHandle(anchor, handle) {
    if (!anchor || !/^[A-Za-z0-9_]{1,15}$/.test(String(handle || ""))) return false;
    const wanted = String(handle).toLowerCase();
    const direct = exactAtText(anchor);
    if (direct && direct.toLowerCase() === wanted) return true;
    if (anchor.querySelectorAll) {
      for (const child of anchor.querySelectorAll("span, div, bdi, strong, em")) {
        const childHandle = exactAtText(child);
        if (childHandle && childHandle.toLowerCase() === wanted) return true;
      }
    }
    return containsMention(joinedTextChunks(anchor), handle);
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
    const seenHandles = new Set();

    for (const anchor of region.querySelectorAll("a[href]")) {
      const fromHref = handleFromHref(anchor.getAttribute("href") || anchor.href);
      const fromText = exactAtText(anchor);
      const handle = fromText || fromHref;
      if (!handle) continue;
      if (fromText && fromHref && fromText.toLowerCase() !== fromHref.toLowerCase()) continue;
      if (!fromText && fromHref && !anchorContainsHandle(anchor, fromHref)) continue;
      if (seen.has(anchor) || isEditableContext(anchor)) continue;
      seen.add(anchor);
      seenHandles.add(handle.toLowerCase());
      targets.push({ element: anchor, handle });
    }

    for (const node of region.querySelectorAll("span, div, a")) {
      const handle = isLeafHandleNode(node);
      if (!handle || isEditableContext(node)) continue;
      const host = badgeHost(node);
      const element = host !== node && exactAtText(host) === handle ? host : node;
      if (seen.has(element)) continue;
      if (seenHandles.has(handle.toLowerCase())) continue;
      seen.add(element);
      seenHandles.add(handle.toLowerCase());
      targets.push({ element, handle });
    }
    return targets;
  }

  function composerRoots(root) {
    const scope = root && root.querySelectorAll ? root : document;
    const found = [];
    if (scope.matches && scope.matches(EDITABLE_SELECTOR)) found.push(scope);
    found.push(...scope.querySelectorAll(EDITABLE_SELECTOR));
    return found.filter((node, index) => found.indexOf(node) === index && !found.some((other) => other !== node && other.contains(node)));
  }

  function mentionsInText(text) {
    const handles = [];
    const seen = new Set();
    const pattern = /(^|[^A-Za-z0-9_])@([A-Za-z0-9_]{1,15})\b/g;
    let match;
    while ((match = pattern.exec(String(text || "")))) {
      const handle = match[2];
      const key = handle.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      handles.push(handle);
    }
    return handles;
  }

  function findComposerMentions(root) {
    const mentions = [];
    for (const composer of composerRoots(root)) {
      for (const handle of mentionsInText(composer.textContent || "")) {
        mentions.push({ composer, handle });
      }
    }
    return mentions;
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
      if (isEditableContext(node)) continue;
      const handle = isLeafHandleNode(node);
      if (!handle) continue;
      const host = badgeHost(node);
      const element = host !== node && exactAtText(host) === handle ? host : node;
      if (seen.has(element)) continue;
      if (element.closest(IDENTITY_REGION)) continue;
      seen.add(element);
      targets.push({ element, handle });
    }
    return targets;
  }

  return {
    PRIMARY_IDENTITY_REGION,
    IDENTITY_REGION,
    identityRegions,
    handleFromHref,
    exactAtText,
    anchorContainsHandle,
    findHandleTargets,
    findFallbackHandleTargets,
    findComposerMentions,
    mentionsInText,
    isEditableContext,
    badgeHost,
    EDITABLE_SELECTOR,
  };
});
