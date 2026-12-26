/**
 * Run with Playwright Core and optionally CHROMIUM_PATH. Serve only local
 * checkout files and synthetic API responses. No model or PDF is required.
 * node tests/native/rust-web-preview.cjs
 */
"use strict";
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const ui = path.resolve(__dirname, "../../webui");
const index = fs.readFileSync(path.join(ui, "index.html"), "utf8")
  .replace("</head>", '<meta name="pdf2zh-csrf" content="preview-test"></head>')
  .replace("<!-- web-language -->", '<script src="i18n.js"></script>');
const origin = "http://127.0.0.1:41352";
const errors = [];
const running = id => ({ id, filename: id + ".pdf", has_source: true, page_count: 3, status: "running", progress: 25 });
const done = task => ({ ...task, status: "done", progress: 100, outputs: { mono: "mono.pdf", dual: "dual.pdf" } });
let active = [running("background")];
const history = [done(running("manual"))];

async function routeRequest(route) {
  const url = new URL(route.request().url());
  const send = json => route.fulfill({ json });
  if (url.origin !== origin) return route.abort();
  const file = url.pathname.slice(1);
  if (!file) return route.fulfill({ contentType: "text/html; charset=utf-8", body: index });
  if (["app.js", "i18n.js", "styles.css", "ui.css"].includes(file)) {
    return route.fulfill({ path: path.join(ui, file) });
  }
  if (file === "api/history") return send({ active, history, next_cursor: null });
  if (file === "api/assets/status") return send({ state: "ready", message: "ready" });
  if (file === "api/prefs") return send({});
  if (file === "api/glossary") return send({ rows: [], total: 0 });
  if (file === "api/settings") return send({
    services: ["SiliconFlowFree"], service: "SiliconFlowFree", channel_guides: { SiliconFlowFree: {} },
    term_services: [], lang_in: "en", lang_out: "zh-CN", qps: 4, min_text_length: 5,
  });
  if (file === "api/files") return send({ file_id: "upload", filename: "selected.pdf", pages: 3, size: 100 });
  if (file === "api/tasks") {
    active = [running("selected")];
    return send(active[0]);
  }
  errors.push("Unexpected request " + file);
  return route.abort();
}

// Keep one request deliberately alive after abort to verify that a stale
// response cannot change the URL, image, page index or bounds of a new one.
function fixture() {
  const f = window.previewTest = { requests: [], aborted: [], blobs: new Set(), peakUrls: 0 };
  const make = URL.createObjectURL, revoke = URL.revokeObjectURL;
  URL.createObjectURL = blob => {
    const value = make(blob);
    f.blobs.add(value);
    f.peakUrls = Math.max(f.peakUrls, f.blobs.size);
    return value;
  };
  URL.revokeObjectURL = value => { f.blobs.delete(value); revoke(value); };
  f.hide = hidden => {
    Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  };
  const fetch = window.fetch.bind(window);
  window.fetch = async (url, options) => {
    if (!String(url).includes("/preview?") && !String(url).includes("/source-preview?")) return fetch(url, options);
    const request = new URL(url, location.href);
    const page = request.searchParams.get("page");
    const kind = request.searchParams.get("kind") || "source";
    const id = request.pathname.split("/")[3];
    const index = f.requests.push([id, kind, page]);
    options.signal.addEventListener("abort", () => f.aborted.push(index));
    const stale = f.hold;
    if (stale) await new Promise(resolve => { f.late = resolve; });
    const data = atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC");
    return new Response(Uint8Array.from(data, c => c.charCodeAt(0)), {
      headers: { "Content-Type": "image/png", "X-Page-Count": stale ? "1" : "3", "X-Page-Index": stale ? "1" : page },
    });
  };
}

async function main() {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || undefined,
    args: ["--disable-background-networking"] });
  try {
    const page = await browser.newPage({ locale: "zh-CN" });
    page.setDefaultTimeout(30000);
    page.on("pageerror", err => errors.push(err.message));
    await page.addInitScript(fixture);
    await page.route("**/*", routeRequest);
    const visit = name => page.click('[data-page="' + name + '"]');
    const requests = () => page.evaluate(() => window.previewTest.requests);
    const empty = () => page.waitForFunction(() =>
      !document.querySelector("#preview-area img") && window.previewTest.blobs.size === 0);
    const ready = number => page.waitForFunction(n => window.previewTest.blobs.size === 1 &&
      document.querySelector("#preview-area img")?.naturalWidth > 0 &&
      document.querySelector("#preview-nav-status").textContent.includes(n + " / 3"), number);
    const finish = async () => {
      await page.waitForFunction(() => document.querySelector("#progress-percent").textContent === "25%");
      history.unshift(done(active.shift()));
      await page.waitForFunction(() => document.querySelector("#progress-percent").textContent === "100%");
    };
    await page.goto(origin + "/#queue");
    await finish();
    await visit("home");
    assert.deepEqual(await requests(), [], "Resumed jobs must not automatically preview unrelated files");
    await page.setInputFiles('input[accept*="application/pdf"]', {
      name: "selected.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.7"),
    });
    await ready(1);
    await page.click("#translate-btn");
    await visit("outputs");
    await empty();
    await finish();
    assert.deepEqual(await requests(), [["upload", "source", "1"]]);
    await page.click('[data-reveal-output="manual"][data-output-kind="mono"]');
    await ready(1);
    assert.deepEqual(await requests(), [["upload", "source", "1"], ["manual", "mono", "1"]],
      "Opening a selected result must not first render the hidden automatic result");
    await page.evaluate(() => { window.previewTest.hold = true; });
    await page.click("#preview-next");
    await visit("queue");
    await empty();
    assert.deepEqual(await page.evaluate(() => window.previewTest.aborted), [3]);
    await page.evaluate(() => { window.previewTest.hold = false; });
    await visit("home");
    await ready(2);
    await page.evaluate(() => { window.previewTest.late(); });
    await page.click("#preview-next");
    await ready(3);
    await page.evaluate(() => window.previewTest.hide(true));
    await empty();
    await visit("queue");
    await visit("home");
    assert.equal((await requests()).length, 5);
    await page.evaluate(() => window.previewTest.hide(false));
    await ready(3);
    assert.equal(await page.inputValue("#preview-kind"), "mono");
    assert.deepEqual((await requests()).slice(2), [["manual", "mono", "2"], ["manual", "mono", "2"],
      ["manual", "mono", "3"], ["manual", "mono", "3"]]);
    // The selected upload still exists. Finishing it while reading another
    // document must not override an explicit version and page selection.
    await page.click("#translate-btn");
    await finish();
    await visit("queue");
    await empty();
    await visit("home");
    await ready(3);
    assert.deepEqual((await requests()).slice(6), [["manual", "mono", "3"]]);
    assert.equal(await page.inputValue("#preview-kind"), "mono");
    for (let i = 0; i < 10; ++i) {
      await page.click("#preview-prev");
      await ready(2);
      await page.click("#preview-next");
      await ready(3);
    }
    await visit("queue");
    await empty();
    assert.equal(await page.evaluate(() => window.previewTest.peakUrls), 1);
    assert.deepEqual(errors, []);
    console.log("Hidden previews release pending requests and blobs, preserving the chosen document, version and page.");
  } finally { await browser.close(); }
}
main().catch(err => { console.error(err); process.exitCode = 1; });
