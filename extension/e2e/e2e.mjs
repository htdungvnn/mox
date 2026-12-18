/**
 * End-to-end: real Chrome extension client -> real Rust loopback bridge.
 *
 * Run by the Rust integration test `extension_e2e` in `crates/ui` (which
 * starts the bridge and passes its address + pairing code), or manually:
 *
 *   node e2e.mjs ws://127.0.0.1:9420 MOX-ABCD ./extension/dist
 */
import http from "node:http";
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [bridgeUrl, pairingCode, extensionDir, nodeModules] = process.argv.slice(2);
if (!bridgeUrl || !pairingCode || !extensionDir) {
  console.error("usage: e2e.mjs <ws-url> <pairing-code> <extension-dist-dir> [node-modules-dir]");
  process.exit(2);
}

// Resolve playwright-core from an explicitly provided module directory so the
// project's own dependencies stay untouched.
const requireFrom = createRequire(
  nodeModules ? path.join(nodeModules, "noop.js") : import.meta.url,
);
const playwright = await import(pathToFileURL(requireFrom.resolve("playwright-core")).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) {
  console.error("playwright-core did not export chromium");
  process.exit(2);
}

const PAGE_HTML = `<!doctype html><html><head><title>mox e2e</title></head>
<body><h1>Video page</h1><video width="640" height="360" controls></video></body></html>`;

const server = http.createServer((_req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end(PAGE_HTML);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const pageUrl = `http://127.0.0.1:${server.address().port}/`;

// Use an explicitly provided Chromium when the cached browser does not match
// the installed playwright-core version.
const executablePath = process.env.MOX_CHROMIUM_PATH;
const context = await chromium.launchPersistentContext("", {
  headless: true,
  ...(executablePath ? { executablePath } : {}),
  args: [
    `--disable-extensions-except=${extensionDir}`,
    `--load-extension=${extensionDir}`,
  ],
});

function fail(message) {
  console.error(`E2E FAIL: ${message}`);
  process.exitCode = 1;
}

try {
  context.on("serviceworker", (worker) => {
    worker.on("console", (msg) => console.log(`[sw] ${msg.text()}`));
  });
  for (const worker of context.serviceWorkers()) {
    worker.on("console", (msg) => console.log(`[sw] ${msg.text()}`));
  }
  const page = await context.newPage();
  page.on("console", (msg) => console.log(`[page] ${msg.text()}`));
  await page.goto(pageUrl);

  const extensionId = await (async () => {
    for (let i = 0; i < 100; i += 1) {
      const [worker] = context.serviceWorkers();
      if (worker) return new URL(worker.url()).host;
      await new Promise((r) => setTimeout(r, 100));
    }
    return null;
  })();
  if (!extensionId) throw new Error("extension service worker did not start");

  // Point the extension at the bridge and pair.
  const popup = await context.newPage();
  popup.on("console", (msg) => console.log(`[popup] ${msg.text()}`));
  popup.on("pageerror", (error) => console.log(`[popup error] ${error.message}`));
  await popup.goto(`chrome-extension://${extensionId}/popup.html`);
  await popup.fill("#bridge-url", bridgeUrl);
  await popup.fill("#pairing-code", pairingCode);
  await popup.click("#connect");
  // Only an authenticated session may show Connected (not a bare WS handshake).
  await popup
    .locator("#status", { hasText: "Connected to Mox Desktop" })
    .waitFor({ timeout: 10_000 });
  console.log("popup status:", await popup.textContent("#status"));

  // Closing and reopening the popup must recover the same state from the worker.
  await popup.close();
  const reopened = await context.newPage();
  await reopened.goto(`chrome-extension://${extensionId}/popup.html`);
  await reopened
    .locator("#status", { hasText: "Connected to Mox Desktop" })
    .waitFor({ timeout: 10_000 });
  // The pairing input is hidden once authenticated.
  if (await reopened.locator("#pairing-field").isVisible()) {
    throw new Error("pairing input must be hidden after authentication");
  }
  console.log("popup restored after reopen");
  // The page is the active subtitle tab.
  await page.bringToFront();

  const overlay = page.locator("#mox-subtitle-overlay-host");
  await overlay.waitFor({ state: "attached", timeout: 10_000 });

  // The overlay never auto-enables: regions stay hidden until the user turns
  // subtitles on from the popup.
  const instantRegion = page.locator("#mox-subtitle-overlay-host >> .mox-instant");
  if (await instantRegion.isVisible()) {
    throw new Error("overlay must stay off before the user enables it");
  }
  await reopened.bringToFront();
  await reopened.click("#toggle-enabled");
  await reopened.close();
  await page.bringToFront();

  const shadow = (selector) => page.locator(`#mox-subtitle-overlay-host >> ${selector}`);
  const finalEntry = shadow(".mox-final-entry").last();

  // Instant captions are ephemeral (a Final supersedes them within
  // milliseconds), so record every value the Instant region ever showed
  // instead of racing to observe it while visible.
  await page.evaluate(() => {
    const host = document.getElementById("mox-subtitle-overlay-host");
    const root = host?.shadowRoot;
    const text = root?.querySelector(".mox-instant-text");
    if (!text) throw new Error("instant text element missing");
    const seen = [];
    seen.push(text.textContent ?? "");
    // Test-only hand-off to the assertion below.
    // @ts-expect-error augmented window property
    window.__moxInstantSeen = seen;
    new MutationObserver(() => seen.push(text.textContent ?? "")).observe(text, {
      childList: true,
      characterData: true,
      subtree: true,
    });
    window.__moxInstantSeen = seen;
  });

  await finalEntry.filter({ hasText: "hello from rust (final)" }).waitFor({ timeout: 15_000 });
  console.log("final rendered");

  // Geometry: the Final region must be a real vertical panel (Stitch: 288px
  // wide, tall enough for history), not a pill, and Instant must stay a
  // usable bar. This is the regression the layout fix targets.
  const finalBox = await shadow(".mox-final").boundingBox();
  if (!finalBox || finalBox.width < 200 || finalBox.height < 120) {
    throw new Error(`final panel collapsed: ${JSON.stringify(finalBox)}`);
  }
  if (!(await shadow(".mox-final-list").isVisible())) {
    throw new Error("final history list is not visible");
  }
  const instantBox = await shadow(".mox-instant").boundingBox();
  if (!instantBox || instantBox.width < 200) {
    throw new Error(`instant bar too small: ${JSON.stringify(instantBox)}`);
  }
  console.log("layout verified", JSON.stringify({ finalBox, instantBox }));

  const seen = await page.evaluate(() => window.__moxInstantSeen ?? []);
  if (!seen.some((entry) => entry.includes("hello from rust (instant)"))) {
    throw new Error(`instant never rendered; saw ${JSON.stringify(seen)}`);
  }
  console.log("instant rendered");
  console.log("E2E PASS");
} catch (error) {
  fail(error?.message ?? String(error));
} finally {
  await context.close();
  server.close();
}
