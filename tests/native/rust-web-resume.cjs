/**
 * Deterministic browser race tests. Serve the exact assets from the checkout
 * through Playwright routing. No socket, account or model is needed.
 * node tests/native/rust-web-resume.cjs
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
const earlier = { id: "earlier", filename: "原文一.pdf", has_source: true, page_count: 1, status: "running", progress: 25 };
const next = { ...earlier, id: "next", filename: "原文二.pdf", status: "queued" };
const aborted = { ...earlier, id: "aborted", filename: "原文三.pdf", status: "failed" };
const retried = { ...aborted, id: "retry", status: "queued" };
const errors = [];
const cancellations = [];
const keys = [];
let attempts = 0;
let shared = false;
let layoutUrl = "https://layout.invalid/api";
let invalidLayout = false;
let locked = false;
const located = [];
let tasks = { active: [earlier, next], history: [aborted], next_cursor: null };
const longTerm = "A".repeat(3800) + "\r\n" + "B".repeat(3800);
let glossary = { rows: [{ source: longTerm, target: "多行", file: "测试.csv" }], total: 1 };

async function routeRequest(route) {
  const request = route.request();
  const tail = new URL(request.url()).pathname.slice(1);
  const send = json => route.fulfill({ json });
  if (!tail) return route.fulfill({ contentType: "text/html; charset=utf-8",
    body: shared ? index.replace("</head>", '<meta name="pdf2zh-shared" content="true"></head>') : index });
  if (["app.js", "i18n.js", "styles.css", "ui.css"].includes(tail)) {
    return route.fulfill({ path: path.join(ui, tail) });
  }
  if (tail === "api/history") {
    if (++attempts === 1) return route.abort("connectionreset");
    return send(tasks);
  }
  if (tail === "api/reveal") {
    if (shared || request.method() !== "POST" || request.headers()["x-pdf2zh-csrf"] !== "local-test") {
      errors.push("unexpected reveal request");
    }
    located.push(request.postDataJSON());
    return send({ revealed: "test.pdf" });
  }
  if (tail.endsWith("/cancel")) {
    cancellations.push(tail);
    return send(tasks.history.find(t => t.id === earlier.id));
  }
  if (tail === "api/tasks/aborted/retry") {
    keys.push(request.headers()["idempotency-key"]);
    if (request.headers()["x-pdf2zh-csrf"] !== "local-test") errors.push("missing CSRF");
    if (keys.length === 1) return route.abort("connectionreset");
    tasks.active.push(retried);
    return send(retried);
  }
  if (tail === "api/assets/status") return send({ state: "ready", ocr_ready: false, message: "ready" });
  if (tail === "api/glossary") {
    if (request.method() === "DELETE") {
      if (request.postDataJSON().source !== longTerm) errors.push("CRLF or source truncated");
      glossary = { rows: [], total: 0 };
    }
    return send(glossary);
  }
  if (tail === "api/prefs") return send({});
  if (tail === "api/settings") {
    if (request.method() === "PUT") {
      const payload = request.postDataJSON();
      if (shared || locked && "rpc_doclayout" in payload) errors.push("unauthorized remote layout setting");
      if ("rpc_doclayout" in payload) {
        layoutUrl = payload.rpc_doclayout;
        invalidLayout = false;
      }
    }
    return send({
      services: ["SiliconFlowFree"], service: "SiliconFlowFree", channel_guides: { SiliconFlowFree: {} },
      term_services: [], qps: 4, lang_in: "en", lang_out: "zh-CN", min_text_length: 5,
      rpc_doclayout: locked || shared ? undefined : layoutUrl,
      rpc_doclayout_enabled: !!layoutUrl, rpc_doclayout_invalid: invalidLayout,
      sensitive_input_disabled: locked || shared,
    });
  }
  errors.push("Unexpected endpoint " + tail);
  return route.fulfill({ status: 404 });
}

async function main() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH || undefined });
  try {
    const page = await browser.newPage({ locale: "zh-CN" });
    page.setDefaultTimeout(30000);
    page.on("pageerror", error => errors.push(error.message));
    await page.route("**/*", routeRequest);
    await page.goto("http://127.0.0.1:41352/");
    await page.waitForFunction(() => document.querySelector("#progress-desc").textContent.includes("原文一"));
    assert.ok(attempts >= 2, "Should reconnect after the first queue read fails");
    await page.click("#cancel-btn");
    await page.waitForSelector('[data-role="confirm"]');
    const migrated = { ...aborted, id: "old", legacy_web: true };
    tasks = { active: [{ ...next, status: "running" }], history: [
      { ...earlier, status: "failed" }, aborted, migrated,
      { ...migrated, id: "missing", has_source: false },
    ], next_cursor: null };
    await page.waitForFunction(() => document.querySelector("#progress-desc").textContent.includes("原文二"));
    await page.click('[data-role="confirm"]');
    await page.waitForResponse(r => r.url().includes("/api/history?"));
    assert.deepEqual(cancellations, ["api/tasks/earlier/cancel"]);
    assert.match(await page.textContent("#progress-desc"), /原文二/);
    console.log("Reconnect and cancellation of the originally confirmed task passed");

    await page.click('[data-page="queue"]');
    await page.waitForSelector('[data-source-task="old"]');
    assert.equal(await page.locator('[data-retry="old"],[data-retry="missing"],[data-source-task="missing"]').count(), 0);
    assert.equal(await page.locator('[data-task-id="missing"]').count(), 1);
    console.log("Historical uploads without snapshots only offer manual source reload");
    const lost = page.waitForEvent("requestfailed", r => r.url().endsWith("/aborted/retry"));
    await page.click('[data-retry="aborted"]');
    await lost;
    const pending = await page.evaluate(() => JSON.stringify(sessionStorage));
    assert.ok(keys[0]);
    assert.ok(pending.includes(keys[0]));
    assert.doesNotMatch(pending, /原文|aborted|local-test|pdf2zh-csrf/);
    await page.reload();
    await page.click('[data-retry="aborted"]');
    await page.waitForSelector('[data-task-id="retry"]');
    assert.deepEqual(keys, [keys[0], keys[0]]);
    assert.equal(await page.evaluate(() => sessionStorage.length), 0);
    console.log("Lost-response retry uses the same opaque key across a reload");
    await page.setViewportSize({ width: 390, height: 740 });
    await page.click('[data-page="glossary"]');
    await page.fill("#glossary-search", "多行");
    await page.click("#glossary-body button[data-term]");
    const bounds = await page.locator(".dialog").boundingBox();
    assert.ok(bounds.x >= 0 && bounds.y >= 0 && bounds.x + bounds.width <= 390 && bounds.y + bounds.height <= 740);
    await page.click('[data-role="confirm"]');
    await page.waitForSelector("#glossary-body button[data-term]", { state: "hidden" });
    assert.equal(await page.locator("#terms-list .chip").count(), 0);
    console.log("Long quoted terms retain CRLF and fit a mobile confirmation dialog");

    tasks = { active: [], history: [{ ...next, status: "done", outputs: { mono_no_watermark: "test.pdf" } }], next_cursor: null };
    // Start a new session with a completed task and no active poller.
    await page.reload();
    await page.click('[data-page="outputs"]');
    await Promise.all([
      page.waitForResponse(r => r.url().endsWith("/api/reveal")),
      page.getByRole("button", { name: "打开文件位置" }).click(),
    ]);
    assert.deepEqual(located, [{ task_id: next.id, kind: "mono_no_watermark" }]);
    assert.ok(await page.locator("[data-reveal-output]").isVisible());
    await page.click('[data-page="home"]');
    assert.ok(await page.isVisible("#layout-remote"));
    await page.click('[data-page="settings"]');
    assert.equal(await page.inputValue("#rpc-doclayout"), layoutUrl);
    assert.match(await page.textContent("#rpc-layout-hint"), /填写后会向该地址发送页面图片/);
    const save = async () => {
      const reread = page.waitForResponse(r => r.url().endsWith("/api/settings") && r.request().method() === "GET");
      await page.click("#save-settings");
      await reread;
    };
    await page.click("#clear-layout");
    await save();
    assert.equal(layoutUrl, "");
    await page.click('[data-page="home"]');
    await page.waitForSelector("#layout-remote", { state: "hidden" });
    invalidLayout = true;
    await page.reload();
    await page.click('[data-page="settings"]');
    await page.waitForSelector("#layout-invalid-hint");
    assert.equal(await page.inputValue("#rpc-doclayout"), "");
    await page.fill("#rpc-doclayout", "https://new.invalid/");
    await save();
    assert.equal(layoutUrl, "https://new.invalid/");
    assert.doesNotMatch(await page.evaluate(() => JSON.stringify(sessionStorage)), /new\.invalid/);
    locked = true;
    await page.reload();
    await page.click('[data-page="settings"]');
    await page.waitForSelector("#svc option", { state: "attached" });
    assert.equal(await page.inputValue("#rpc-doclayout"), "");
    assert.equal(await page.isVisible("#layout-address"), false);
    await save();
    assert.equal(layoutUrl, "https://new.invalid/");
    locked = false;
    console.log("Remote layout warning, explicit changes, legacy recovery and settings lock passed");
    shared = true;
    await page.reload();
    await page.click('[data-page="home"]');
    await page.waitForSelector("#layout-remote");
    assert.equal(await page.inputValue("#rpc-doclayout"), "");
    assert.equal(await page.isDisabled("#rpc-doclayout"), true);
    await page.click('[data-page="outputs"]');
    await page.waitForSelector("[data-reveal-output]");
    assert.equal(await page.locator("[data-locate-task]").count(), 0);
    assert.deepEqual(errors, []);
    console.log("Local file location uses only task and kind, shared pages offer preview alone");
  } finally { await browser.close(); }
}
main().catch(error => { console.error(error); console.error(errors); process.exitCode = 1; });
