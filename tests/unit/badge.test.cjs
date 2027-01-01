const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const core = require("../../extension/lib/core.js");
const selectors = require("../../extension/lib/selectors.js");

function loadJsdom() {
  const roots = [
    path.join(__dirname, ".."),
    path.join(__dirname, "../.."),
  ];
  return require(require.resolve("jsdom", { paths: roots }));
}

function installDom(html) {
  const { JSDOM } = loadJsdom();
  const dom = new JSDOM(`<!doctype html><html><body>${html}</body></html>`, {
    url: "https://x.com/home",
    pretendToBeVisual: true,
  });
  const { window } = dom;
  globalThis.window = window;
  globalThis.document = window.document;
  globalThis.MutationObserver = window.MutationObserver;
  globalThis.Node = window.Node;
  globalThis.requestAnimationFrame = (cb) => setTimeout(cb, 0);
  globalThis.chrome = {
    runtime: {
      lastError: null,
      sendMessage(message, callback) {
        if (message.type === "GET_SETTINGS") {
          callback({ ok: true, settings: { showTags: true, showDelta: true } });
          return;
        }
        if (message.type === "LOOKUP") {
          const handle = message.handle;
          const tagged = handle === "alice";
          callback({
            ok: true,
            result: {
              handle,
              status: "ok",
              score_value: tagged ? 584 : 125,
              score_delta: tagged ? 7.9 : 2.8,
              tags: tagged ? ["Infrastructure"] : [],
              tier: "Credible",
            },
          });
          return;
        }
        callback({ ok: false });
      },
    },
    storage: { onChanged: { addListener() {} } },
  };
  return dom;
}

async function waitFor(predicate, timeoutMs) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error("timed out");
}

test("badge labels cover tagged and number-only variants", () => {
  assert.equal(
    core.badgeLabel(
      { status: "ok", score_value: 584, score_delta: 7.9, tags: ["Infrastructure"] },
      { showTags: true, showDelta: true },
    ),
    "584 +7.9 Infrastructure",
  );
  assert.equal(
    core.badgeLabel(
      { status: "ok", score_value: 125, score_delta: 2.8, tags: [] },
      { showTags: true, showDelta: true },
    ),
    "125 +2.8",
  );
  assert.equal(core.badgeLabel({ status: "no_profile" }, {}), "no Sorsa");
  assert.equal(core.badgeLabel({ status: "error" }, {}), "Sorsa ?");
});

test("inline selectors skip editors, and composer mentions are found separately", () => {
  const dom = installDom(`
    <div data-testid="tweetTextarea_0" role="textbox" contenteditable="true">
      <span>@alice</span>
    </div>
    <div class="DraftEditor-root"><span>@bob</span></div>
    <div data-testid="dmComposerTextInput" contenteditable="true"><a href="/carol">@carol</a></div>
    <textarea>@dave</textarea>
    <div data-testid="User-Name"><a href="/erin">@erin</a></div>
  `);
  const { document } = dom.window;
  assert.equal(selectors.isEditableContext(document.querySelector("[data-testid='tweetTextarea_0'] span")), true);
  assert.equal(selectors.isEditableContext(document.querySelector(".DraftEditor-root span")), true);
  assert.equal(selectors.isEditableContext(document.querySelector("[data-testid='dmComposerTextInput'] a")), true);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "alice"), false);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "bob"), false);
  assert.equal(selectors.findFallbackHandleTargets(document).some((item) => item.handle === "carol"), false);
  const profile = selectors.findHandleTargets(document.querySelector("[data-testid='User-Name']"));
  assert.equal(profile.length, 1);
  assert.equal(profile[0].handle, "erin");
  const mentions = selectors.findComposerMentions(document).map((item) => item.handle);
  assert.equal(mentions.includes("alice"), true);
  assert.equal(mentions.includes("bob"), true);
  assert.equal(mentions.includes("carol"), true);
});

test("copied tweet text excludes tagged and number-only badges", async () => {
  const dom = installDom(`
    <article id="tagged">
      <div data-testid="User-Name"><a href="/alice">@alice</a></div>
      <div data-testid="tweetText">hello from alice</div>
    </article>
    <article id="plain">
      <div data-testid="User-Name"><a href="/bob">@bob</a></div>
      <div data-testid="tweetText">hello from bob</div>
    </article>
    <div data-testid="tweetTextarea_0" role="textbox" contenteditable="true">
      <span>@alice</span> draft mention
    </div>
  `);
  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");
  const { document, window } = dom.window;
  await waitFor(() => document.querySelectorAll(".sorsa-lens-badge").length >= 2, 2000);

  const badges = [...document.querySelectorAll(".sorsa-lens-badge")].filter(
    (badge) => !badge.closest(".sorsa-lens-composer-scores"),
  );
  assert.equal(badges.length, 2);
  for (const badge of badges) {
    assert.equal(badge.textContent, "");
    assert.equal(badge.getAttribute("contenteditable"), "false");
    assert.equal(badge.previousElementSibling.matches("a[href]"), true);
  }
  const tagged = badges.find((badge) => badge.dataset.sorsaLensFor === "alice");
  const plain = badges.find((badge) => badge.dataset.sorsaLensFor === "bob");
  assert.equal(tagged.dataset.label, "584 +7.9 Infrastructure");
  assert.equal(plain.dataset.label, "125 +2.8");

  for (const id of ["tagged", "plain"]) {
    const article = document.getElementById(id);
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(article);
    selection.removeAllRanges();
    selection.addRange(range);
    const copied = selection.toString();
    assert.equal(copied.includes("584"), false, copied);
    assert.equal(copied.includes("+7.9"), false, copied);
    assert.equal(copied.includes("Infrastructure"), false, copied);
    assert.equal(copied.includes("125"), false, copied);
    assert.equal(copied.includes("+2.8"), false, copied);
    assert.match(copied, /hello from/);
  }

  const composer = document.querySelector("[data-testid='tweetTextarea_0']");
  const composerText = composer.textContent;
  await waitFor(() => document.querySelector(".sorsa-lens-composer-scores .sorsa-lens-badge"), 2000);
  assert.equal(composer.textContent, composerText);
  assert.equal(composer.querySelector(".sorsa-lens-badge"), null);
  assert.equal(composer.querySelector(".sorsa-lens-composer-scores"), null);
  const overlay = document.querySelector(".sorsa-lens-composer-scores");
  assert.equal(composer.contains(overlay), false);
  const overlayBadge = overlay.querySelector(".sorsa-lens-badge");
  assert.equal(overlayBadge.dataset.sorsaLensFor, "alice");
  assert.equal(overlayBadge.dataset.label, "584 +7.9 Infrastructure");
  assert.equal(overlayBadge.textContent, "");

  const composerSelection = window.getSelection();
  const composerRange = document.createRange();
  composerRange.selectNodeContents(composer);
  composerSelection.removeAllRanges();
  composerSelection.addRange(composerRange);
  const composerCopy = composerSelection.toString();
  assert.equal(composerCopy.includes("@alice"), true);
  assert.equal(composerCopy.includes("584"), false, composerCopy);
  assert.equal(composerCopy.includes("Infrastructure"), false, composerCopy);
});

test("selectors handle BiDi marks, typeahead rows, bio mentions, and in-place DOM recycling", async () => {
  const dom = installDom(`
    <div data-testid="UserName"><span>\u200e@alice\u200f</span></div>
    <div data-testid="TypeaheadUser"><span>\u2066@bob\u2069</span></div>
    <div data-testid="UserDescription">Founder of <a href="/carol">@carol</a></div>
    <div data-testid="UserCell" id="recycled">
      <a href="/alice" id="display">Alice (@other)</a>
      <a href="/alice" id="handleLink">@alice</a>
    </div>
  `);
  const { document } = dom.window;
  assert.equal(selectors.exactAtText(document.querySelector("[data-testid='UserName'] span")), "alice");
  assert.equal(selectors.exactAtText(document.querySelector("[data-testid='TypeaheadUser'] span")), "bob");

  const cellTargets = selectors.findHandleTargets(document.getElementById("recycled"));
  assert.deepEqual(
    cellTargets.map((t) => ({ id: t.element.id, handle: t.handle })),
    [{ id: "handleLink", handle: "alice" }],
  );

  globalThis.SorsaLensCore = core;
  globalThis.SorsaLensSelectors = selectors;
  delete require.cache[require.resolve("../../extension/content.js")];
  require("../../extension/content.js");

  await waitFor(() => document.querySelectorAll(".sorsa-lens-badge").length >= 4, 2000);
  const link = document.getElementById("handleLink");
  assert.equal(link.nextElementSibling.dataset.sorsaLensFor, "alice");

  // Simulate X virtualized list recycling: update href and text in-place without adding DOM nodes
  link.setAttribute("href", "/bob");
  link.textContent = "@bob";
  await waitFor(
    () => link.nextElementSibling && link.nextElementSibling.dataset.sorsaLensFor === "bob",
    2000,
  );
  assert.equal(link.nextElementSibling.dataset.label, "125 +2.8");
});
