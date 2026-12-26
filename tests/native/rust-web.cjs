/**
 * node tests/native/rust-web.cjs <pdf2zh binary> <prepared home> <sample.pdf>
 * Requires Node 20+ and Playwright. Set CHROMIUM_PATH for a system Chromium.
 * All network traffic and credentials stay local. Only the asset cache is
 * copied from the fixture home. Never run a test against a user's live home.
 */
"use strict";

const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { randomUUID } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { createInterface } = require("node:readline");
const { setTimeout: wait } = require("node:timers/promises");
const { chromium } = (() => {
  try { return require("playwright"); } catch { return require("playwright-core"); }
})();

const [binary, fixture, paper] = process.argv.slice(2).map(p => path.resolve(p));
assert.ok(binary && fixture && paper, "Supply the executable, prepared home and sample PDF.");
const apiKey = randomUUID();
const credentials = { username: "local", password: randomUUID() };
const authorization = "Basic " + Buffer.from(credentials.username + ":" + credentials.password).toString("base64");
let calls = 0;
let termCalls = 0;
let stall = false;
let blocked = 0;
const inflight = new Set();

function translated(text) {
  return String(text).split(/(\{v\d+\}|<\/?(?:s\d+|style)[^>]*>|\{\{\d+\}\})/g)
    .map((value, index) => index % 2 || !value.trim() ? value : "本地译文").join("");
}

const provider = http.createServer(async (request, response) => {
  try {
    assert.equal(request.headers.authorization, "Bearer " + apiKey);
    let raw = "";
    for await (const chunk of request) raw += chunk;
    const payload = JSON.parse(raw);
    if (stall) {
      blocked++;
      inflight.add(response);
      response.once("close", () => inflight.delete(response));
      return;
    }
    const prompt = payload.messages.at(-1).content;
    const marker = "## Here is the input:";
    const terms = payload.model === "local-terminology";
    const content = terms ? JSON.stringify([{ src: "analysis", tgt: "分析" }]) : prompt.includes(marker)
      ? JSON.stringify(JSON.parse(prompt.split(marker).at(-1))
          .map(row => ({ id: row.id, output: translated(row.input) })))
      : translated(prompt.split(/Output the translation only\.\n\n|Now translate the following text:\n\n|translation is unnecessary\.\n\n/).at(-1));
    if (terms) termCalls++;
    else calls++;
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ object: "chat.completion", id: "test", model: payload.model,
      choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }] }));
  } catch {
    response.writeHead(400).end();
  }
});

async function until(read, limit = 300000) {
  const deadline = Date.now() + limit;
  while (Date.now() < deadline) {
    const result = await read();
    if (result) return result;
    await wait(300);
  }
  throw new Error("Timed out waiting for the Rust service.");
}

async function stopWeb(child) {
  if (!child || child.exitCode !== null || child.signalCode) return;
  child.kill("SIGTERM");
  const guard = setTimeout(() => child.kill("SIGKILL"), 8000);
  await once(child, "close");
  clearTimeout(guard);
}

// Stop only the isolated service started by this test. An interrupted request
// must release its connection and a queued job must not start on its own.
async function interruptWeb(child, api, fileId) {
  const payload = { file_id: fileId, pages: "1", no_dual: true, no_mono: false, lang_in: "en",
    lang_out: "zh-CN", ignore_cache: true, auto_term_extraction: false };
  const interrupted = [];
  await until(async () => (await (await api("history")).json()).active.length === 0);
  stall = true;
  for (let i = 0; i < 2; ++i) {
    const key = randomUUID();
    const reply = await api("tasks", "POST", payload, key);
    assert.equal(reply.status, 200);
    const job = await reply.json();
    interrupted.push({ id: job.id, key, payload: { ...payload, save_mode: "custom" } });
  }
  await until(async () => {
    const row = await (await api("tasks/" + interrupted[0].id)).json();
    assert.ok(["queued", "running"].includes(row.status), "expected a live worker");
    return inflight.size > 0;
  }, 600000);
  assert.equal((await (await api("tasks/" + interrupted[1].id)).json()).status, "queued");
  const closed = once(child, "close");
  child.kill("SIGKILL");
  await closed;
  await until(() => inflight.size === 0, 30000);
  console.log("Interrupted worker released the blocked model connection");
  return interrupted;
}

// The desktop host must reopen the moved data root after the browser service
// exits, without inheriting transient Web credentials or replaying paid calls.
async function reopenDesktop(home, env, taskId, interrupted) {
  const before = blocked;
  const token = randomUUID();
  const proc = spawn(binary, ["serve"], { cwd: home, env, windowsHide: true,
    stdio: ["pipe", "pipe", "inherit"] });
  try {
    const startup = createInterface({ input: proc.stdout });
    let boot;
    startup.on("line", line => { boot = JSON.parse(line); });
    proc.stdin.write(JSON.stringify({ token, downloads: path.join(home, "downloads") }) + "\n");
    await until(() => { assert.equal(proc.exitCode, null); return boot; }, 30000);
    assert.equal(boot.pid, proc.pid);
    assert.deepEqual(Object.keys(boot).sort(), ["pid", "port"]);
    const base = "http://127.0.0.1:" + boot.port + "/api/";
    async function get(route, payload, key) {
      const headers = { Authorization: "Bearer " + token, "Content-Type": "application/json" };
      if (key) headers["Idempotency-Key"] = key;
      const response = await fetch(base + route, {
        method: payload ? "POST" : "GET", headers,
        body: payload ? JSON.stringify(payload) : undefined });
      const body = await response.text();
      assert.ok(!body.includes(apiKey) && !body.includes(token));
      assert.equal(response.status, 200, body);
      return JSON.parse(body);
    }
    assert.equal((await fetch(base + "health")).status, 401);
    const health = await get("health");
    assert.equal(health.control_ready, true);
    assert.equal((await get("prefs")).download_dir, path.join(home, "downloads"));
    const ticket = (await get("auth/ticket", {})).ticket;
    const events = base + "events?ticket=" + ticket;
    const stream = await fetch(events, { signal: AbortSignal.timeout(15000) });
    const reader = stream.body.getReader();
    let text = "";
    while (!text.includes("\n\n")) {
      const next = await reader.read();
      assert.ok(!next.done);
      text += Buffer.from(next.value).toString();
    }
    await reader.cancel();
    assert.ok(text.includes("event: snapshot") && text.includes(health.instance_id));
    assert.ok(!text.includes(apiKey) && !text.includes(token));
    assert.equal((await fetch(events)).status, 401);
    const task = await get("tasks/" + taskId);
    assert.equal(task.status, "done");
    assert.ok(task.output_identities.dual.sha256);
    for (const output of Object.values(task.outputs)) {
      assert.equal(path.dirname(output), path.join(home, "work", "outputs", task.id));
      assert.ok(fs.statSync(output).isFile());
    }
    const preview = await fetch(base + "tasks/" + taskId + "/source-preview?page=1&width=320",
      { headers: { Authorization: "Bearer " + token } });
    assert.equal(preview.status, 200);
    assert.equal(Buffer.from(await preview.arrayBuffer()).readUInt32BE(0), 0x89504e47);
    assert.ok(task.peak_rss_bytes > 0 && task.total_seconds > 0);
    const cfg = await get("tasks/" + taskId + "/configuration");
    assert.equal(cfg.settings_snapshot.pdf.figure_table_protection_threshold, 0.8);
    assert.equal(cfg.settings_snapshot.translation.min_text_length, 4);
    const history = await get("history?limit=1");
    assert.deepEqual(history.active, []);
    for (const job of interrupted) {
      const row = await get("tasks/" + job.id);
      assert.equal(row.status, "failed");
      assert.ok(row.finished_at);
      const options = await get("tasks/" + job.id + "/configuration");
      assert.ok(options.glossary_fingerprints.length > 0);
      for (const frozen of options.glossary_fingerprints) {
        assert.equal(frozen.path, path.join(home, "work", "glossary-snapshots", frozen.sha256 + ".csv"));
        assert.ok(options.settings_snapshot.translation.glossaries.includes(frozen.path));
      }
      const replayed = await get("tasks", job.payload, job.key);
      assert.equal(replayed.id, job.id);
      assert.equal(replayed.revision, row.revision);
      assert.equal(replayed.status, row.status);
    }
    assert.equal(blocked, before);
    console.log("Moved home retained source, outputs, glossary snapshots and replay without extra calls");
    assert.equal(history.history.length, 1);
    assert.ok(history.next_cursor);
    const older = await get("history?limit=1&cursor=" + encodeURIComponent(history.next_cursor));
    assert.notEqual(older.history[0].id, history.history[0].id);
    assert.equal((await get("settings")).api_key_set, false);
    const log = await get("model-calls?task_id=" + taskId);
    assert.ok(log.rows.length > 0 && log.rows.every(row => row.task_id === taskId));
    const groups = await get("model-calls?grouped=true");
    assert.ok(groups.groups.some(group => group.id === task.file_sha256));
    const out = path.join(home, "manual export");
    const body = { export_id: randomUUID(), directory: out, kinds: ["mono", "dual"] };
    await get("tasks/" + taskId + "/export", body);
    await get("tasks/" + taskId + "/export", body);
    assert.equal(fs.readdirSync(out, { recursive: true }).filter(name => name.endsWith(".pdf")).length, 2);
    console.log("Desktop reopen, one-time SSE, history, credentials, call log and idempotent export passed");
  } finally {
    if (proc.exitCode === null && !proc.signalCode) {
      proc.stdin.end();
      const guard = setTimeout(() => proc.kill("SIGKILL"), 8000);
      await once(proc, "close");
      clearTimeout(guard);
      assert.equal(proc.exitCode, 0, "desktop service did not exit after private input closed");
    }
  }
}

async function main() {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "pdfmath-web-"));
  const home = path.join(workspace, "initial");
  fs.mkdirSync(home);
  const auth = path.join(home, "accounts.csv");
  fs.writeFileSync(auth, credentials.username + "," + credentials.password, { mode: 0o600 });
  let child, browser;
  try {
    fs.cpSync(path.join(fixture, ".cache", "babeldoc"), path.join(home, ".cache", "babeldoc"),
      { recursive: true, mode: fs.constants.COPYFILE_FICLONE });
    provider.listen(0, "127.0.0.1");
    await once(provider, "listening");
    const env = Object.fromEntries(Object.entries(process.env)
      .filter(([name]) => !name.toUpperCase().replaceAll("-", "_").startsWith("PDF2ZH_")
        || name === "PDF2ZH_ORT_DYLIB"));
    Object.assign(env, { PDF2ZH_HOME: home, HOME: home, USERPROFILE: home, NO_PROXY: "127.0.0.1,localhost" });
    child = spawn(binary, ["--webui", "--server-port", "0", "--auth-file", auth,
      "--enabled-services", "SiliconFlowFree,OpenAICompatible", "--disable-config-auto-save"],
      { cwd: home, env, windowsHide: true, stdio: ["ignore", "pipe", "inherit"] });
    const startup = createInterface({ input: child.stdout });
    let base;
    startup.on("line", line => { base = line.match(/^WebUI ready: (http:\/\/127\.0\.0\.1:\d+\/)/)?.[1] || base; });
    await until(() => { assert.equal(child.exitCode, null, "Rust Web UI exited before startup"); return base; }, 30000);
    assert.equal((await fetch(base)).status, 401);
    assert.equal((await fetch(base, { headers: { authorization, Origin: "https://other.invalid" } })).status, 403);
    assert.equal((await fetch(base + "api/tasks", { method: "DELETE", headers: { authorization } })).status, 403);
    console.log("Authenticated loopback and CSRF checks passed");

    browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH || undefined });
    const context = await browser.newContext({ locale: "zh-CN", httpCredentials: credentials, acceptDownloads: true,
      viewport: { width: 1460, height: 940 } });
    const errors = [];
    const page = await context.newPage();
    page.setDefaultTimeout(60000);
    page.on("pageerror", error => errors.push(error.message));
    await page.goto(base);
    const csrf = await page.locator('meta[name="pdf2zh-csrf"]').getAttribute("content");
    async function api(route, method = "GET", payload, key, settingsTag) {
      const headers = { authorization, "X-PDF2ZH-CSRF": csrf, Origin: new URL(base).origin };
      if (key) headers["Idempotency-Key"] = key;
      if (settingsTag) headers["If-Match"] = settingsTag;
      if (payload) headers["Content-Type"] = "application/json";
      return fetch(base + "api/" + route, { method, headers, body: payload ? JSON.stringify(payload) : undefined });
    }
    // Rejected locally, before DNS or any network request. Even a signed
    // URL must never appear in an error or in a controller history item.
    for (const url of ["https://127.0.0.1/denied", "http://public.example.org",
      "https://user:pass@example.org", "https://local.lan"]) {
      const bad = await api("files/from-url", "POST", { url: url + "?sig=DO_NOT_ECHO" });
      assert.equal(bad.status, 400);
      assert.doesNotMatch(await bad.text(), /DO_NOT_ECHO/);
    }
    // This tab has not seen the subsequent change of provider.
    const stale = await context.newPage();
    stale.setDefaultTimeout(60000);
    await stale.goto(base);
    await stale.waitForSelector("#svc option", { state: "attached" });
    const oldTag = (await (await api("settings")).json()).settings_etag;
    assert.match(oldTag, /^"[0-9a-f]{32}"$/);
    await page.click('[data-page="settings"]');
    await page.locator("#svc").selectOption("OpenAICompatible");
    await page.fill("#baseurl", "http://127.0.0.1:" + provider.address().port + "/v1");
    await page.fill("#model", "local-test");
    await page.fill("#apikey", apiKey);
    await page.click("#provider-extra summary");
    await page.fill('#provider-options [data-provider-key="openai_compatible_timeout"]', "40");
    await page.click("#term-options summary");
    await page.selectOption("#term-svc", "OpenAICompatible");
    await page.fill("#term-baseurl", "http://127.0.0.1:" + provider.address().port + "/v1");
    await page.fill("#term-model", "local-terminology");
    await page.fill("#term-apikey", apiKey);
    await page.fill("#term-qps", "2");
    await page.fill("#term-workers", "3");
    const save = page.waitForResponse(r => r.url().endsWith("/api/settings") && r.request().method() === "PUT");
    await page.click("#save-settings");
    const settings = await save;
    assert.equal(settings.status(), 200, await settings.text());
    assert.ok(!JSON.stringify(await settings.json()).includes(apiKey));
    const saved = await settings.json();
    assert.equal(settings.request().headers()["if-match"], oldTag);
    assert.notEqual(saved.settings_etag, oldTag);
    assert.equal(saved.service, "OpenAICompatible");
    assert.equal(saved.term_service, "OpenAICompatible");
    assert.equal(saved.term_model, "local-terminology");
    assert.equal(saved.term_qps, 2);
    assert.equal(saved.term_pool_max_workers, 3);
    assert.equal(Number(saved.provider_options.openai_compatible_timeout), 40);
    await page.waitForFunction(() => document.querySelector("#term-apikey").placeholder.includes("不修改"));
    assert.equal((await api("glossary?limit=201")).status, 400);
    assert.deepEqual(await (await api("glossary?offset=0&limit=5")).json(), { rows: [], total: 0 });
    assert.equal((await api("tasks", "POST", { export_dir: home, auto_export: true })).status, 400);
    assert.equal((await api("reveal", "POST", { path: home })).status, 404);
    await page.click('[data-page="home"]');
    assert.ok(await page.locator("#langto option").count() >= 150);
    await page.selectOption("#langfrom", "en");
    await page.selectOption("#langto", "zh-CN");
    await page.click("#swap-languages");
    assert.equal(await page.inputValue("#langfrom"), "zh-CN");
    assert.equal(await page.inputValue("#langto"), "en");
    await page.click("#swap-languages");
    await page.locator('input[type="file"][accept*="pdf"]').setInputFiles({
      name: "论文 sample.pdf", mimeType: "application/pdf", buffer: fs.readFileSync(paper),
    });
    await page.locator("#file-row").waitFor();
    await page.waitForFunction(() => document.querySelector("#preview-area img")?.naturalWidth > 0);
    assert.equal(await page.textContent("#file-row .file-name"), "论文 sample.pdf");
    await page.selectOption("#pagerange", { label: "自定义页码" });
    await page.fill("#customrange", "1");
    await page.selectOption("#watermark-mode", "both");
    await page.click("#layout-options summary");
    await page.check('[data-pdf-option="only_include_translated_page"]');
    await page.uncheck('[data-pdf-option="ignore_cache"]');
    await page.check('[data-pdf-option="save_auto_extracted_glossary"]');
    await page.fill('[data-pdf-value="min_text_length"]', "4");
    await page.fill('[data-pdf-value="max_pages_per_part"]', "2");
    await page.fill('[data-pdf-value="figure_table_protection_threshold"]', "0.8");
    const terms = page.locator(".switch-row").filter({ hasText: "自动术语提取" });
    if (!await terms.locator("input").isChecked()) await terms.click();
    console.log("Settings, Unicode upload and source preview passed");
    await until(async () => {
      const status = await (await api("assets/status")).json();
      if (status.state === "missing") throw new Error(status.message);
      return status.state === "ready";
    }, 1200000);
    console.log("Native asset verification passed");
    await stale.locator('input[type="file"][accept*="pdf"]').setInputFiles({
      name: "old-tab.pdf", mimeType: "application/pdf", buffer: fs.readFileSync(paper),
    });
    const outdated = stale.waitForResponse(r => r.url().endsWith("/api/tasks") && r.request().method() === "POST");
    await stale.click("#translate-btn");
    assert.equal((await outdated).status(), 412);
    assert.equal((await outdated).request().headers()["if-match"], oldTag);
    await stale.click('[data-page="settings"]');
    const overwrite = stale.waitForResponse(r => r.url().endsWith("/api/settings") && r.request().method() === "PUT");
    await stale.click("#save-settings");
    assert.equal((await overwrite).status(), 412);
    assert.equal((await (await api("settings")).json()).settings_etag, saved.settings_etag);
    assert.deepEqual(await (await api("tasks")).json(), []);
    assert.equal(calls + termCalls, 0);
    await stale.close();
    const submitted = page.waitForResponse(r => r.url().endsWith("/api/tasks") && r.request().method() === "POST");
    await page.click("#translate-btn");
    const accepted = await submitted;
    assert.equal(accepted.status(), 200, await accepted.text());
    const task = await accepted.json();
    const payload = accepted.request().postDataJSON();
    const key = accepted.request().headers()["idempotency-key"];
    assert.ok(key);
    assert.equal(accepted.request().headers()["if-match"], saved.settings_etag);
    // A lost response must still be recoverable after another tab's save.
    assert.equal((await (await api("tasks", "POST", payload, key, oldTag)).json()).id, task.id);
    assert.equal(payload.min_text_length, 4);
    assert.equal(payload.max_pages_per_part, 2);
    assert.equal(payload.figure_table_protection_threshold, 0.8);
    assert.equal(payload.term_qps, 2);
    assert.equal(payload.auto_term_extraction, true);
    assert.equal(payload.ignore_cache, false);
    assert.equal((await (await api("tasks", "POST", payload, key)).json()).id, task.id);
    assert.equal((await api("tasks", "POST", { ...payload, ignore_cache: true }, key)).status, 409);
    const queued = await (await api("tasks", "POST", payload)).json();
    const cancelled = await (await api("tasks/" + queued.id + "/cancel", "POST", {})).json();
    assert.equal(cancelled.status, "cancelled");
    console.log("Task started and duplicate suppressed, waiting for output");
    const final = await until(async () => {
      const row = await (await api("tasks/" + task.id)).json();
      return ["done", "failed", "cancelled"].includes(row.status) && row;
    }, 600000);
    assert.equal(final.status, "done", final.error);
    assert.ok(final.peak_rss_bytes > 0 && final.total_seconds > 0);
    assert.ok(Number.isSafeInteger(final.layout_cache_hits));
    assert.ok(Number.isSafeInteger(final.skipped_scans));
    assert.ok(final.token_usage && typeof final.token_usage === "object");
    assert.ok(!JSON.stringify(final).includes(home));
    assert.ok(calls > 0, "expected requests at local OpenAI adapter");
    assert.ok(termCalls > 0, "expected requests at the separate terminology model");
    const kinds = ["dual", "mono", "dual_no_watermark", "mono_no_watermark"];
    for (const kind of kinds) {
      const pdf = await api("tasks/" + task.id + "/download?kind=" + kind);
      assert.match(pdf.headers.get("content-disposition"), /^attachment;/);
      assert.equal(Buffer.from(await pdf.arrayBuffer()).subarray(0, 5).toString(), "%PDF-");
    }
    console.log("Translation, duplicate suppression, queued cancellation and four PDF versions passed");
    await page.waitForSelector("#dl-dual:visible");
    assert.match(await page.textContent("#progress-metrics"), /MiB/);
    await page.click('[data-page="outputs"]');
    assert.equal(await page.locator("[data-output-download]").count(), 4);
    assert.equal(await page.locator("[data-locate-task]").count(), 4);
    const received = page.waitForEvent("download");
    await page.locator('[data-output-download][data-download-kind="mono_no_watermark"]').click();
    const file = await received;
    assert.equal(await file.failure(), null);
    assert.match(file.suggestedFilename(), /mono_no_watermark\.pdf$/);
    const rendered = page.waitForResponse(r => r.url().includes(task.id + "/preview?kind=dual_no_watermark"));
    await page.click('[data-output-kind="dual_no_watermark"]');
    assert.equal((await rendered).status(), 200);
    await page.waitForFunction(() => document.querySelector("#preview-area img")?.naturalWidth > 0);
    assert.equal(await page.locator("#preview-kind option").count(), 5);
    const source = page.waitForResponse(r => r.url().includes(task.id + "/source-preview"));
    await page.selectOption("#preview-kind", "source");
    assert.equal((await source).status(), 200);
    await page.click('[data-page="queue"]');
    const glossaryDownload = page.waitForEvent("download");
    await page.click('[data-download-task="' + task.id + '"][data-download-kind="glossary"]');
    const glossary = await glossaryDownload;
    assert.equal(await glossary.failure(), null);
    assert.match(glossary.suggestedFilename(), /glossary\.csv$/);
    assert.ok(fs.readFileSync(await glossary.path(), "utf8").includes("analysis,分析"));
    const prior = termCalls;
    // Change only the output format. Extraction should reuse the selected
    // pages, and opting out of CSV download should not expose the staging CSV.
    const next = await (await api("tasks", "POST", {
      ...payload, no_dual: true, watermark_output_mode: "no_watermark", save_auto_extracted_glossary: false,
    })).json();
    assert.ok(next.id, "expected a second task");
    const reused = await until(async () => {
      const row = await (await api("tasks/" + next.id)).json();
      return ["done", "failed", "cancelled"].includes(row.status) && row;
    }, 600000);
    assert.equal(reused.status, "done", reused.error);
    assert.equal(reused.glossary_reused, true);
    assert.equal(reused.glossary_scope, "selection");
    assert.equal(termCalls, prior);
    assert.deepEqual(Object.keys(reused.outputs), ["mono"]);
    assert.equal((await api("tasks/" + next.id + "/download?kind=glossary")).status, 404);
    console.log("Separate terminology, CSV download, per-paper reuse and CSV opt-out passed");
    await page.click('[data-page="home"]');

    // Intercept this fictitious site locally. HTTPS import goes through the
    // browser's CORS stack, without any server-side fetch or forwarded login.
    await page.route("https://papers.example/sample.pdf", async route => {
      const headers = route.request().headers();
      assert.ok(!headers.authorization && !headers.cookie && !headers.referer);
      await route.fulfill({ status: 200, headers: { "access-control-allow-origin": "*" },
        contentType: "application/pdf", body: fs.readFileSync(paper) });
    });
    await page.click("#url-options summary");
    await page.fill("#url-pdf", "https://papers.example/sample.pdf");
    await page.click("#url-add");
    await page.waitForSelector("#file-select option:nth-child(2)", { state: "attached" });
    await page.locator('input[type="file"][accept*="pdf"]').setInputFiles({
      name: "另一篇论文.pdf", mimeType: "application/pdf", buffer: fs.readFileSync(paper),
    });
    await page.waitForSelector("#file-select option:nth-child(3)", { state: "attached" });
    const pending = [];
    page.on("response", async response => {
      if (response.url().endsWith("/api/tasks") && response.request().method() === "POST") {
        pending.push(await response.json());
      }
    });
    await page.click("#translate-all");
    await until(() => pending.length === 2, 30000);
    assert.notEqual(pending[0].id, pending[1].id);
    for (const row of pending.reverse()) {
      assert.ok(row.id && row.filename);
      await api("tasks/" + row.id + "/cancel", "POST", {});
    }
    console.log("Preview switching, browser-side URL import and batch submission passed");
    await page.click('[data-page="glossary"]');
    await page.locator('input[type="file"][accept*="csv"]').setInputFiles({
      name: "terms.csv", mimeType: "text/csv", buffer: Buffer.from(
        'source,target\n..,特殊路径\n"first\r\nsecond",多行术语\n' +
        Array.from({ length: 101 }, (_, i) => "word" + i + ",术语" + i).join("\n")),
    });
    await page.waitForSelector("#glossary-pager:visible");
    assert.equal(await page.locator("#glossary-body button[data-term]").count(), 100);
    await page.fill("#glossary-search", "特殊路径");
    await page.waitForSelector("#glossary-pager", { state: "hidden" });
    assert.equal(await page.locator("#glossary-body button[data-term]").count(), 1);
    await page.click('#glossary-body button[data-term=".."]');
    await page.click('[data-role="confirm"]');
    await page.waitForSelector("#glossary-body button[data-term]", { state: "hidden" });
    assert.equal((await (await api("glossary?q=特殊路径")).json()).total, 0);
    await page.fill("#glossary-search", "多行术语");
    await page.waitForSelector("#glossary-body button[data-term]");
    const multiline = page.waitForRequest(r => r.method() === "DELETE" && r.url().includes("/api/glossary"));
    await page.click("#glossary-body button[data-term]");
    await page.click('[data-role="confirm"]');
    assert.equal((await multiline).postDataJSON().source, "first\r\nsecond");
    await page.waitForSelector("#glossary-body button[data-term]", { state: "hidden" });
    assert.equal((await (await api("glossary?q=多行术语")).json()).total, 0);
    await page.fill("#glossary-search", "WoRD100");
    await page.waitForSelector('#glossary-body button[data-term="word100"]');
    assert.equal(await page.locator("#glossary-body button[data-term]").count(), 1);
    await page.fill("#glossary-search", "");
    await page.waitForSelector("#glossary-pager:visible");
    assert.equal(await page.locator("#glossary-body button[data-term]").count(), 100);
    await page.click("#glossary-next");
    await page.waitForSelector('#glossary-body button[data-term="word100"]');
    await page.click('#glossary-body button[data-term="word100"]');
    await page.click('[data-role="confirm"]');
    await page.waitForSelector("#glossary-pager", { state: "hidden" });
    assert.equal((await (await api("glossary")).json()).length, 100);
    console.log("Paged glossary, search, dot and multiline deletion, legacy array API passed");
    for (const width of [390, 768, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      for (const name of ["home", "settings", "outputs", "queue", "glossary"]) {
        await page.click('[data-page="' + name + '"]');
        if (process.env.PDFMATH_WEB_SCREENSHOTS) {
          await page.screenshot({ path: path.join(process.env.PDFMATH_WEB_SCREENSHOTS, name + width + ".png") });
        }
        const dimensions = await page.evaluate(() => [document.documentElement, document.querySelector(".main")]
          .map(el => [el.clientWidth, el.scrollWidth]));
        for (const [visible, scroll] of dimensions) {
          assert.ok(scroll <= visible + 2, name + " has horizontal overflow at " + width + " (" + visible + "/" + scroll + ")");
        }
      }
    }
    // Reload drops the page's in-memory upload list. A verified source
    // can still be reopened with different settings, without a new job.
    await page.reload();
    await page.click('[data-page="queue"]');
    const previous = (await (await api("tasks")).json()).length;
    const open = page.waitForResponse(r => r.url().endsWith("/tasks/" + task.id + "/source"));
    await page.click('[data-source-task="' + task.id + '"]');
    const info = await (await open).json();
    assert.deepEqual(Object.keys(info).sort(), ["file_id", "filename", "pages", "size"]);
    assert.equal(info.file_id, payload.file_id);
    await page.waitForSelector("#file-row:visible");
    assert.equal(await page.textContent("#file-row .file-name"), "论文 sample.pdf");
    assert.equal((await (await api("tasks")).json()).length, previous);
    console.log("Reopen verified source after reload without an extra translation passed");
    assert.deepEqual(errors, []);
    assert.ok(!fs.readFileSync(path.join(home, "config", "desktop-state.json"), "utf8").includes(apiKey));
    await browser.close();
    browser = null;
    console.log("Browser download, result preview and secret screening passed");
    const interrupted = await interruptWeb(child, api, payload.file_id);
    child = null;
    const moved = path.join(workspace, "便携目录");
    fs.renameSync(home, moved);
    Object.assign(env, { PDF2ZH_HOME: moved, HOME: moved, USERPROFILE: moved });
    await reopenDesktop(moved, env, task.id, interrupted);
    assert.ok(!fs.existsSync(home), "a stale path recreated the old home");
  } finally {
    if (browser) await browser.close();
    await stopWeb(child);
    provider.close();
    provider.closeAllConnections();
    fs.rmSync(workspace, { force: true, recursive: true, maxRetries: 3 });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
