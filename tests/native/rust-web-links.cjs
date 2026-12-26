/**
 * Run with Node and Playwright. All URL handling, including the new tab,
 * uses intercepted responses only. No server, PDF model or external network.
 * node tests/native/rust-web-links.cjs
 */
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = (() => {
  try { return require("playwright"); } catch { return require("playwright-core"); }
})();

const ui = path.resolve(__dirname, "../../webui");
const index = fs.readFileSync(path.join(ui, "index.html"), "utf8")
  .replace("</head>", '<meta name="pdf2zh-csrf" content="local-test"></head>')
  .replace("<!-- web-language -->", '<script src="i18n.js"></script>');
const origin = "http://127.0.0.1:41352";
const site = "https://papers.example.invalid";
const secret = "unique-test-query";
const blocked = site + "/blocked.pdf?key=" + secret;
const requests = [], uploads = [], navigations = [], errors = [];
let shared = false;
let localChoice = false;
const local = [];

async function serve(route) {
  const req = route.request(), url = new URL(req.url());
  const send = json => route.fulfill({ json });
  if (url.origin === site) {
    if (req.headers().referer || req.headers()["x-pdf2zh-csrf"]) errors.push("Leaked local headers");
    if (req.isNavigationRequest()) {
      navigations.push(req.url());
      return route.fulfill({ contentType: "text/html", body: "<title>Original link</title>" });
    }
    requests.push(url.pathname);
    if (req.headers().cookie) errors.push("Sent cookies in direct import");
    if (url.pathname === "/blocked.pdf") return route.abort("blockedbyresponse");
    const headers = { "Access-Control-Allow-Origin": origin };
    if (url.pathname === "/redirect") return route.fulfill({ status: 302, headers: { ...headers, location: site + "/other" } });
    if (url.pathname === "/403") return route.fulfill({ status: 403, headers });
    if (url.pathname === "/allowed.pdf") return route.fulfill({ contentType: "application/pdf", headers, body: "%PDF-1.7" });
    errors.push("Unexpected URL or automatic redirect");
    return route.abort();
  }
  if (url.origin !== origin) { errors.push("Unexpected origin"); return route.abort(); }
  const file = url.pathname.slice(1);
  if (!file) return route.fulfill({ contentType: "text/html; charset=utf-8",
    headers: { "Content-Security-Policy": "default-src 'self'; connect-src 'self' https:; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'" },
    body: shared ? index.replace("</head>", '<meta name="pdf2zh-shared" content="true"></head>') : index });
  if (["app.js", "i18n.js", "styles.css", "ui.css"].includes(file)) return route.fulfill({ path: path.join(ui, file) });
  const data = req.postData() || "";
  if (file === "api/files/from-url" && localChoice) {
    assert.equal(req.method(), "POST");
    assert.equal(req.headers()["x-pdf2zh-csrf"], "local-test");
    local.push(JSON.parse(data));
    localChoice = false;
    return send({ file_id: "local", filename: "blocked.pdf", pages: 1, size: 10 });
  }
  if ([req.url(), data, JSON.stringify(req.headers())].some(s => s.includes(secret) || s.includes(site))) {
    errors.push("Sent original address to local API");
  }
  if (file === "api/history") return send({ active: [], history: [] });
  if (file === "api/prefs") return send({});
  if (file === "api/glossary") return send({ rows: [], total: 0 });
  if (file === "api/assets/status") return send({ state: "ready", message: "ready" });
  if (file === "api/settings") return send({
    services: ["SiliconFlowFree"], service: "SiliconFlowFree", channel_guides: { SiliconFlowFree: {} },
    term_services: [], lang_in: "en", lang_out: "zh-CN", qps: 4, min_text_length: 5, sensitive_input_disabled: shared,
  });
  if (file === "api/files") {
    uploads.push(data);
    return send({ file_id: "fresh", filename: "allowed.pdf", pages: 1, size: 8 });
  }
  if (file.endsWith("/preview")) return route.fulfill({
    contentType: "image/png", headers: { "X-Page-Count": "1", "X-Page-Index": "1" },
    body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC", "base64"),
  });
  errors.push("Unexpected local route " + file);
  return route.abort();
}

async function main() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH || undefined,
    args: ["--disable-background-networking", "--host-resolver-rules=MAP * ~NOTFOUND"] });
  try {
    const context = await browser.newContext({ locale: "zh-CN" });
    await context.route("**/*", serve);
    await context.addCookies([{ url: site, name: "test", value: "login", sameSite: "None", secure: true }]);
    const page = await context.newPage();
    page.setDefaultTimeout(30000);
    page.on("pageerror", error => errors.push(error.message));
    await page.goto(origin);
    await page.click("#url-options summary");
    async function attempt(value) {
      await page.fill("#url-pdf", value);
      await page.click("#url-add");
      await page.waitForSelector("#url-add:enabled");
    }
    for (const value of ["http://papers.example.invalid/", "https://127.0.0.1/", "https://user:pass@papers.example.invalid/"]) {
      await attempt(value);
      assert.equal(await page.isVisible("#url-open"), false);
    }
    assert.deepEqual(requests, []);
    await attempt(blocked);
    await page.waitForSelector("#url-open");
    assert.equal(context.pages().length, 1);
    assert.equal(await page.evaluate(token => {
      const text = [document.body.innerText, JSON.stringify(sessionStorage), JSON.stringify(localStorage), location.href].join(" ");
      return text.includes(token) || !!document.querySelector('a[href*="' + token + '"]');
    }, secret), false);
    await page.selectOption("#topbar-lang", "en");
    assert.equal(await page.innerText("#url-open"), "Open original link in a new tab");
    assert.match(await page.innerText("#url-manual"), /drag it/);
    await page.evaluate(() => document.querySelector("#url-open").click());
    assert.deepEqual(navigations, [], "Scripted clicks must never launch a tab");
    const [opened] = await Promise.all([context.waitForEvent("page"), page.click("#url-open")]);
    await opened.waitForLoadState();
    assert.deepEqual(navigations, [blocked]);
    assert.equal(await opened.evaluate(() => !window.opener && !document.referrer), true);
    await opened.close();
    await page.fill("#url-pdf", site + "/new");
    assert.equal(await page.isVisible("#url-open"), false);
    await attempt(site + "/redirect");
    await page.waitForSelector("#url-open");
    await attempt(site + "/403");
    await page.waitForSelector("#url-open");
    assert.equal(uploads.length, 0);
    await attempt(site + "/allowed.pdf?key=" + secret);
    await page.waitForSelector("#file-row");
    assert.equal(await page.inputValue("#url-pdf"), "");
    assert.equal(await page.isVisible("#url-open"), false);
    assert.equal(uploads.length, 1);
    assert.match(uploads[0], /filename="allowed\.pdf"/);
    assert.deepEqual(requests, ["/blocked.pdf", "/redirect", "/403", "/allowed.pdf"]);
    await attempt(blocked + "#page=3");
    await page.waitForSelector("#url-native");
    assert.equal(await page.innerText("#url-native"), "Download with the local app");
    await page.evaluate(() => document.querySelector("#url-native").click());
    assert.deepEqual(local, []);
    assert.deepEqual(errors, []);
    localChoice = true;
    await page.click("#url-native");
    await page.waitForSelector("#url-add:enabled");
    assert.deepEqual(local, [{url:blocked}]);
    assert.equal(await page.inputValue("#url-pdf"), "");
    assert.equal(await page.isVisible("#url-open"), false);
    assert.equal(await page.inputValue("#file-select"), "local");
    assert.equal(uploads.length, 1);
    assert.equal(await page.evaluate(t => [document.body.innerText, JSON.stringify(sessionStorage),
      JSON.stringify(localStorage), location.href].some(s => s.includes(t)), secret), false);
    shared = true;
    await page.reload();
    assert.equal(await page.isVisible("#url-options"), false);
    assert.equal(await page.isVisible("#url-native"), false);
    assert.equal(await page.isVisible("#url-open"), false);
    assert.deepEqual(navigations, [blocked]);
    assert.deepEqual(errors, []);
    console.log("HTTPS import, blocked and redirected links, explicit private handoff and shared mode passed.");
  } finally { await browser.close(); }
}
main().catch(err => { console.error(err, errors); process.exitCode = 1; });
