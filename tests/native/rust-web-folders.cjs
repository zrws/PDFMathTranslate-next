/**
 * Test opt-in local output navigation. Fulfill every request in Playwright,
 * including /api/reveal. Never contact a service or run a file manager.
 * node tests/native/rust-web-folders.cjs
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
  .replace("</head>", '<meta name="pdf2zh-csrf" content="folder-test"></head>')
  .replace("<!-- web-language -->", '<script src="i18n.js"></script>');
const origin = "http://127.0.0.1:41352";
const errors = [], located = [], active = [], history = [];
const prefs = {}, accepted = new Map();
let settingsWrites = 0;
const engine = { service: "OpenAICompatible", model: "saved", resource_tier: "performance", rpc_doclayout: "https://layout.invalid/" };
let shared = false, loseResponse = false, unsupported = false, files = 0;
const running = id => ({ id, filename: id + ".pdf", status: "running", has_source: true, page_count: 2, progress: 25 });
const complete = (task, status = "done") => ({
  ...task, status, progress: 100, outputs: status === "done" ? { dual: "both.pdf", mono: "one.pdf" } : {},
});

async function routeRequest(route) {
  const req = route.request(), url = new URL(req.url());
  if (url.origin !== origin) return route.abort();
  const send = json => route.fulfill({ json });
  const file = url.pathname.slice(1);
  if (!file) return route.fulfill({ contentType: "text/html; charset=utf-8",
    body: shared ? index.replace("</head>", '<meta name="pdf2zh-shared" content="true"></head>') : index });
  if (["app.js", "i18n.js", "styles.css", "ui.css"].includes(file)) {
    return route.fulfill({ path: path.join(ui, file) });
  }
  if (req.method() !== "GET" && req.headers()["x-pdf2zh-csrf"] !== "folder-test") errors.push("Missing CSRF");
  if (file === "api/history") return send({ active, history });
  if (file === "api/prefs") {
    if (req.method() === "PUT") {
      if (shared) errors.push("Shared preference write");
      Object.assign(prefs, req.postDataJSON());
    }
    return send(prefs);
  }
  if (file === "api/glossary") return send({ rows: [], total: 0 });
  if (file === "api/assets/status") return send({ state: "ready", message: "ready" });
  if (file === "api/settings") {
    if (req.method() === "PUT") {
      settingsWrites++;
      const changes = req.postDataJSON();
      engine.model = changes.model;
      engine.resource_tier = changes.resource_tier;
      if ("rpc_doclayout" in changes) engine.rpc_doclayout = changes.rpc_doclayout;
    }
    return send({
      ...engine, settings_etag: '"v' + settingsWrites + '"',
      services: ["OpenAICompatible"], channel_guides: { OpenAICompatible: { model: true, key: true } },
      term_services: [], lang_in: "en", lang_out: "zh-CN", qps: 4, min_text_length: 5,
      sensitive_input_disabled: shared,
    });
  }
  if (file.endsWith("/preview")) return route.fulfill({
    contentType: "image/png", headers: { "X-Page-Count": "2", "X-Page-Index": "1" },
    body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC", "base64"),
  });
  if (file === "api/files") return send({ file_id: "u" + ++files, filename: files + ".pdf", pages: 2, size: 100 });
  if (file.endsWith("/source")) return send({ file_id: "u1", filename: "1.pdf", pages: 2, size: 100 });
  if (file === "api/tasks" || file.endsWith("/retry")) {
    if (file.endsWith("/retry")) {
      assert.deepEqual(req.postDataJSON(), {});
      assert.equal(req.headers()["if-match"], undefined);
    }
    const key = req.headers()["idempotency-key"];
    if (!key) errors.push("Missing idempotency key");
    if (!accepted.has(key)) {
      const task = running("t" + (accepted.size + 1));
      if (file.endsWith("/retry")) task.parent_task_id = file.split("/")[2];
      accepted.set(key, task);
      active.push(task);
    }
    if (loseResponse) { loseResponse = false; return route.abort("connectionreset"); }
    return send(accepted.get(key));
  }
  if (file === "api/reveal") {
    if (shared || req.method() !== "POST") errors.push("Unauthorized reveal");
    located.push(req.postDataJSON());
    if (unsupported) return route.fulfill({ status: 503, json: { detail: "无法启动本机文件管理器，请使用下载按钮。" } });
    return send({ revealed: "result.pdf" });
  }
  errors.push("Unexpected " + file);
  return route.abort();
}

async function main() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH || undefined,
    args: ["--disable-background-networking"] });
  try {
    const page = await browser.newPage({ locale: "zh-CN" });
    page.setDefaultTimeout(30000);
    page.on("pageerror", err => errors.push(err.message));
    await page.route("**/*", routeRequest);
    const visit = id => page.click('[data-page="' + id + '"]');
    const toggle = async value => {
      await visit("settings");
      await page.locator("label.switch-row").filter({ has: page.locator("#open-output-dir") }).click();
      await page.waitForFunction(v => {
        const input = document.querySelector("#open-output-dir");
        return !input.disabled && input.checked === v;
      }, value);
      assert.equal(prefs.open_output_dir, value);
      await visit("home");
    };
    const progress = percent => page.waitForFunction(v =>
      document.querySelector("#progress-percent").textContent === v + "%", percent);
    const submit = async (count = 1) => {
      await page.setInputFiles('input[accept*="application/pdf"]', Array.from({ length: count }, (_, i) => ({
        name: "paper" + i + ".pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.7"),
      })));
      await page.click(count > 1 ? "#translate-all" : "#translate-btn");
      await progress(25);
      assert.equal(active.length, count);
    };
    const finish = async status => {
      const last = complete(active.shift(), status);
      history.unshift(last);
      await page.waitForFunction(id => document.querySelector('[data-task-id="' + id + '"] [data-cancel]') === null &&
        document.querySelector('[data-task-id="' + id + '"]'), last.id);
      return last.id;
    };
    const repeat = async (selector, proceed, count = 1) => {
      const prior = accepted.size;
      await page.click(selector);
      await page.waitForSelector(".dialog [data-role=cancel]:focus");
      assert.match(await page.textContent(".dialog-desc"), /1 份原文.*重复计费/);
      if (proceed) await page.click(".dialog [data-role=confirm]");
      else await page.keyboard.press("Enter");
      await page.waitForSelector("#translate-btn:enabled", { state: "attached" });
      assert.equal(accepted.size, prior + (proceed ? count : 0));
    };
    await page.goto(origin);
    await page.waitForSelector("#open-output-dir:enabled", { state: "attached" });
    assert.equal(await page.isChecked("#open-output-dir"), false);
    // A mobile user can leave Settings without seeing the Save button.
    await page.setViewportSize({ width: 360, height: 740 });
    await page.setInputFiles('input[accept*="application/pdf"]', {
      name: "paper0.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.7"),
    });
    await page.waitForSelector("#translate-btn:enabled");
    await visit("settings");
    await page.selectOption("#resource-tier", "eco");
    await visit("home");
    await page.click("#translate-btn");
    await page.waitForSelector(".dialog [data-role=cancel]:focus");
    assert.match(await page.textContent(".dialog-desc"), /资源占用/);
    await page.keyboard.press("Enter");
    await page.waitForSelector("#page-settings.active");
    assert.equal(await page.inputValue("#resource-tier"), "eco");
    assert.equal(settingsWrites + accepted.size, 0);
    await page.click("#clear-layout");
    await page.fill("#model", "draft");
    await visit("home");
    await page.press("#translate-btn", "Enter");
    await page.waitForSelector(".dialog [data-role=cancel]:focus");
    assert.match(await page.textContent(".dialog-desc"), /文件未提交/);
    await page.keyboard.press("Enter");
    await page.waitForSelector("#page-settings.active");
    assert.equal(await page.inputValue("#model"), "draft");
    assert.equal(await page.inputValue("#rpc-doclayout"), "");
    assert.equal(settingsWrites + accepted.size, 0);
    await page.click("#save-settings");
    await visit("home");
    await page.waitForSelector("#translate-btn:enabled");
    assert.equal(engine.resource_tier, "eco");
    await visit("settings");
    await page.selectOption("#rate", "custom");
    await page.fill("#qps", "2");
    await page.fill("#workers", "3");
    await page.selectOption("#font", "serif");
    await visit("home");
    await page.click("#translate-btn");
    await page.waitForSelector(".dialog [data-role=cancel]:focus");
    await page.click(".dialog [data-role=confirm]");
    await page.waitForFunction(() => document.getElementById("rate").value === "qps");
    assert.equal(await page.inputValue("#qps"), "4");
    assert.equal(await page.inputValue("#workers"), "");
    assert.equal(await page.inputValue("#font"), "");
    assert.equal(await page.inputValue("#resource-tier"), "eco");
    assert.equal(accepted.size, 0);
    await page.click("#translate-btn");
    await progress(25);
    assert.equal(settingsWrites, 1);
    assert.equal(engine.model, "draft");
    assert.equal(engine.rpc_doclayout, "");
    await page.setViewportSize({ width: 1280, height: 820 });
    await repeat("#translate-btn", false);
    assert.equal(active.length, 1);
    await repeat("#translate-btn", true);
    assert.equal(active.length, 2);
    await finish();
    await finish();
    // Completed work can be translated again without a charge warning.
    await page.click("#translate-btn");
    await progress(25);
    assert.equal(active.length, 1);
    await visit("queue");
    await page.click('[data-source-task="' + active[0].id + '"]');
    await page.waitForSelector("#dropzone");
    await page.setInputFiles('input[accept*="application/pdf"]', {
      name: "another.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.7"),
    });
    await visit("settings");
    await page.fill("#apikey", "unsaved-fixture");
    await visit("home");
    await page.click("#translate-all");
    await page.waitForSelector(".dialog [data-role=cancel]:focus");
    assert.match(await page.textContent(".dialog-desc"), /文件未提交/);
    await page.click(".dialog [data-role=confirm]");
    await page.waitForFunction(() => document.getElementById("apikey").value === "");
    assert.equal(settingsWrites, 1);
    assert.equal(active.length, 1, "Discarding edits must not submit the batch");
    await repeat("#translate-all", false);
    assert.equal(active.length, 1, "Declining must not submit part of a batch");
    await repeat("#translate-all", true, 2);
    await finish();
    await finish();
    await finish();
    console.log("Duplicate warning defaults to cancel. Confirmed versions, completed jobs and mixed batches passed.");
    assert.deepEqual(located, []);
    await toggle(true);
    await submit(2);
    const first = await finish();
    await finish();
    assert.deepEqual(located, [{ task_id: first, kind: "dual" }]);

    await submit();
    await toggle(false);
    await toggle(true);
    await finish();
    await submit();
    await page.reload();
    await progress(25);
    await finish();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    assert.equal(await page.isChecked("#open-output-dir"), true);
    assert.equal(located.length, 1, "Never reopen a revoked or restored job");

    await page.setInputFiles('input[accept*="application/pdf"]', {
      name: "recover.pdf", mimeType: "application/pdf", buffer: Buffer.from("%PDF-1.7"),
    });
    loseResponse = true;
    const lost = page.waitForEvent("requestfailed", r => r.url().endsWith("/api/tasks"));
    await page.click("#translate-btn");
    await lost;
    await page.click("#translate-btn");
    await progress(25);
    assert.equal(active.length, 1);
    await finish();
    assert.equal(located.length, 1, "Receipt recovery must not open a folder");

    await submit();
    const failed = await finish("failed");
    // Retrying reuses the failed job's snapshot, never the current draft.
    await visit("settings");
    await page.fill("#model", "uncommitted");
    await visit("queue");
    await page.click('[data-retry="' + failed + '"]');
    await progress(25);
    await repeat('[data-retry="' + failed + '"]', false);
    unsupported = true;
    const retried = await finish();
    await page.getByText("无法打开文件位置", { exact: true }).waitFor();
    assert.deepEqual(located.slice(1), [{ task_id: retried, kind: "dual" }]);
    await visit("outputs");
    await page.waitForSelector('[data-output-download="' + retried + '"]');
    shared = true;
    await page.reload();
    await visit("home");
    assert.equal(await page.isDisabled("#open-output-dir"), true);
    assert.equal(await page.isVisible('[data-page="settings"]'), false);
    await submit();
    await repeat("#translate-btn", false);
    await finish();
    assert.equal(located.length, 2);
    assert.deepEqual(errors, []);
    console.log("Local folder opt-in, batch, revocation, recovery, retry, download fallback and sharing passed.");
  } finally { await browser.close(); }
}
main().catch(err => { console.error(err, errors); process.exitCode = 1; });
