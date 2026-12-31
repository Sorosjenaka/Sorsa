import { chromium } from "playwright";
import { createServer } from "node:http";
import { readFileSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const root = join(__dirname, "../..");
const extensionPath = join(root, "extension");
const fixturePath = join(root, "tests/fixtures/x-profile.html");
const artifactDir = process.env.SORSA_ARTIFACT_DIR || join(tmpdir(), "sorsa-lens-artifacts");
mkdirSync(artifactDir, { recursive: true });

const HANDLES = [
  "VitalikButerin",
  "lookonchain",
  "garyvee",
  "roham",
  "nic_carter",
  "KaiaChain",
];

async function rawAccount(handle) {
  const suggest = await fetch(
    `https://api.sorsa.io/v1/accounts/suggest?query=${encodeURIComponent(handle)}`,
  ).then((r) => r.json());
  const match = (suggest.accounts || []).find(
    (account) =>
      String(account.screen_name || "").toLowerCase() === handle.toLowerCase() &&
      account.twitter_account !== true,
  );
  if (!match) return null;
  return fetch(`https://api.sorsa.io/v1/accounts/${match.id}`).then((r) => r.json());
}

function startFixtureServer() {
  const html = readFileSync(fixturePath);
  const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(html);
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolve({ server, port });
    });
  });
}

async function launchWithExtension() {
  const userDataDir = join(tmpdir(), `sorsa-lens-pw-${Date.now()}`);
  const context = await chromium.launchPersistentContext(userDataDir, {
    headless: false,
    args: [
      `--disable-extensions-except=${extensionPath}`,
      `--load-extension=${extensionPath}`,
      "--no-sandbox",
    ],
  });
  let [worker] = context.serviceWorkers();
  if (!worker) {
    worker = await context.waitForEvent("serviceworker", { timeout: 15000 });
  }
  return { context, worker };
}

async function main() {
  const consoleErrors = [];
  const { server, port } = await startFixtureServer();
  const { context, worker } = await launchWithExtension();
  context.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  worker.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });

  const page = await context.newPage();
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(String(err)));

  let live = { attempted: false };
  try {
    const livePage = await context.newPage();
    livePage.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push("live: " + msg.text());
    });
    const response = await livePage.goto("https://x.com/VitalikButerin", {
      waitUntil: "domcontentloaded",
      timeout: 30000,
    });
    live = {
      attempted: true,
      status: response ? response.status() : null,
      url: livePage.url(),
      title: await livePage.title(),
    };
    try {
      await livePage.waitForSelector(".sorsa-lens-badge", { timeout: 20000 });
      live.badges = await livePage.$$eval(".sorsa-lens-badge", (nodes) =>
        nodes.map((node) => ({
          handle: node.dataset.sorsaLensFor,
          score: node.dataset.scoreValue,
          tags: node.dataset.tags,
          text: node.dataset.label || node.textContent,
        })),
      );
      live.badge = live.badges.find((item) => item.handle === "vitalikbuterin") || null;
      live.badgeCount = live.badges.length;
    } catch (error) {
      live.badgeError = String(error);
      live.bodySnippet = (await livePage.locator("body").innerText()).slice(0, 400);
    }
    await livePage.screenshot({ path: join(artifactDir, "extension-live-x-profile.png"), fullPage: true });
    await livePage.close();
  } catch (error) {
    live = { attempted: true, error: String(error) };
  }

  await page.route("https://x.com/**", async (route) => {
    const html = readFileSync(fixturePath);
    await route.fulfill({ status: 200, contentType: "text/html; charset=utf-8", body: html });
  });
  await page.route("https://twitter.com/**", async (route) => {
    const html = readFileSync(fixturePath);
    await route.fulfill({ status: 200, contentType: "text/html; charset=utf-8", body: html });
  });

  await page.goto("https://x.com/VitalikButerin", { waitUntil: "domcontentloaded" });
  await page.waitForSelector(".sorsa-lens-badge", { timeout: 30000 });
  await page.waitForTimeout(4000);

  const badges = await page.$$eval(".sorsa-lens-badge", (nodes) =>
    nodes.map((node) => ({
      handle: node.dataset.sorsaLensFor,
      status: node.dataset.status,
      score: node.dataset.scoreValue,
      tags: node.dataset.tags,
      text: node.dataset.label || node.textContent,
    })),
  );

  const comparison = [];
  for (const handle of HANDLES) {
    const raw = await rawAccount(handle);
    const badge = badges.find((item) => item.handle === handle.toLowerCase());
    comparison.push({
      handle,
      api_score: raw ? raw.score_value : null,
      api_tags: raw ? raw.tags : null,
      badge_score: badge ? badge.score : null,
      badge_tags: badge ? badge.tags : null,
      badge_status: badge ? badge.status : null,
      match:
        Boolean(badge) &&
        raw &&
        String(badge.score) === String(raw.score_value) &&
        badge.tags === (raw.tags || []).join("|"),
    });
  }

  const empty = badges.find((item) => item.handle === "elonmusk");
  await page.screenshot({ path: join(artifactDir, "extension-fixture-badges.png"), fullPage: true });

  const popup = await context.newPage();
  const extensionId = new URL(worker.url()).host;
  await popup.goto(`chrome-extension://${extensionId}/popup.html`);
  await popup.screenshot({ path: join(artifactDir, "extension-popup.png") });

  const report = {
    extensionId,
    badges,
    comparison,
    emptyState: empty || null,
    consoleErrors,
    live,
    fixturePort: port,
  };
  writeFileSync(join(artifactDir, "extension-test-report.json"), JSON.stringify(report, null, 2));
  writeFileSync(join(root, "tests/artifacts-report.json"), JSON.stringify(report, null, 2));

  await context.close();
  server.close();

  const failed = comparison.filter((row) => !row.match);
  if (failed.length) {
    console.error(JSON.stringify({ failed, badges, consoleErrors }, null, 2));
    process.exit(1);
  }
  if (!empty || empty.status !== "no_profile") {
    console.error("missing no Sorsa state", empty);
    process.exit(1);
  }
  if (live && live.attempted && !live.badge) {
    console.error("live X profile rendered without a Vitalik badge", live);
    process.exit(1);
  }
  if (live && live.badge) {
    const apiScore = comparison.find((row) => row.handle === "VitalikButerin")?.api_score;
    if (String(live.badge.score) !== String(apiScore)) {
      console.error("live badge score mismatch", live.badge, apiScore);
      process.exit(1);
    }
  }
  const serious = consoleErrors.filter(
    (text) =>
      !/Download the React DevTools|net::ERR_|Failed to load resource|Not signed in with the identity provider|GSI_LOGGER|FedCM/i.test(
        text,
      ),
  );
  if (serious.length) {
    console.error("console errors", serious);
    process.exit(1);
  }
  console.log(JSON.stringify(report, null, 2));
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
