/**
 * Live standalone UI checks. No model files or provider login needed.
 * node tests/native/rust-web-i18n.cjs <pdf2zh binary>
 */
"use strict";

const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { createInterface } = require("node:readline");
const { chromium } = (() => {
  try { return require("playwright"); } catch { return require("playwright-core"); }
})();
const binary = path.resolve(process.argv[2]);
const languages = ["zh", "en", "zh-TW", "ja", "ko", "fr", "de", "es", "ru", "it", "pt"];

async function runSite(browser, args, callback) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "pdfmath-lang-"));
  const env = Object.fromEntries(Object.entries(process.env)
    .filter(([k]) => !k.toUpperCase().replaceAll("-", "_").startsWith("PDF2ZH_")));
  Object.assign(env, { HOME: home, USERPROFILE: home, PDF2ZH_HOME: home });
  const child = spawn(binary, ["--gui", "--server-port", "0", "--disable-config-auto-save", ...args], {
    cwd: home, env, windowsHide: true, stdio: ["ignore", "pipe", "inherit"],
  });
  try {
    const origin = await new Promise((resolve, reject) => {
      const startup = createInterface({ input: child.stdout });
      const timeout = setTimeout(() => reject(new Error("Local UI failed to start")), 60000);
      const failed = () => { clearTimeout(timeout); reject(new Error("Local UI exited early")); };
      child.once("error", failed);
      child.once("exit", failed);
      startup.on("line", line => {
        const url = line.match(/^WebUI ready: (http:\/\/127\.0\.0\.1:\d+\/)/)?.[1];
        if (!url) return;
        clearTimeout(timeout);
        child.off("exit", failed);
        resolve(url);
      });
    });
    const page = await browser.newPage({ locale: "zh-CN", viewport: { width: 1440, height: 900 } });
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.setDefaultTimeout(60000);
    try {
      await page.goto(origin);
      await page.waitForSelector("#svc option", { state: "attached" });
      await callback(page);
      assert.deepEqual(errors, []);
    } finally { await page.close(); }
  } finally {
    if (child.exitCode === null && !child.signalCode) {
      child.kill("SIGTERM");
      const guard = setTimeout(() => child.kill("SIGKILL"), 8000);
      await once(child, "close");
      clearTimeout(guard);
    }
    fs.rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  }
}

async function main() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_PATH || undefined });
  try {
    await runSite(browser, ["--rpc-doclayout", "https://layout.invalid/api",
      "--lang-in", "en-US", "--lang-out", "es-419", "--pages", "1-"], async page => {
      assert.equal(await page.inputValue("#topbar-lang"), "zh");
      assert.ok(await page.isVisible("#layout-remote"));
      assert.equal(await page.inputValue("#rpc-doclayout"), "https://layout.invalid/api");
      assert.equal(await page.locator("#topbar-lang option").count(), languages.length);
      await page.click("#swap-languages");
      assert.equal(await page.inputValue("#langfrom"), "es");
      assert.equal(await page.inputValue("#langto"), "en-US");
      await page.click("#swap-languages");
      assert.equal(await page.inputValue("#langfrom"), "en-US");
      await page.selectOption("#langto", "pt-BR");
      await page.selectOption("#pagerange", { label: "自定义页码" });
      await page.fill("#customrange", "1,3-8");
      await page.click("#layout-options summary");
      await page.check('[data-pdf-option="ignore_cache"]');
      await page.click('[data-page="settings"]');
      await page.selectOption("#svc", "OpenAICompatible");
      await page.fill("#model", "test model");
      await page.fill("#apikey", "unsaved local value");
      await page.click("#term-options summary");
      await page.click('[data-page="home"]');
      const titles = new Set();
      const layoutWarnings = new Set();
      for (const code of languages) {
        if (code !== "zh") {
          const prefs = page.waitForResponse(r => r.url().endsWith("api/prefs") && r.request().method() === "PUT");
          await page.selectOption("#topbar-lang", code);
          assert.equal((await prefs).status(), 200);
        }
        assert.equal(await page.inputValue("#uilang"), code);
        const labels = await page.locator('label[for="langfrom"],label[for="langto"]').allTextContents();
        assert.equal(new Set(labels).size, 2, code + " must distinguish the two language selectors");
        for (const label of await page.locator("#page-home .card-title").allTextContents()) {
          assert.doesNotMatch(label, /[\r\n]/, code + " heading contains unrelated text");
        }
        const title = await page.textContent("#page-home h1");
        assert.ok(title);
        titles.add(title.trim());
        layoutWarnings.add(await page.textContent("#layout-remote"));
        for (const width of [320, 390, 768, 1440]) {
          await page.setViewportSize({ width, height: 900 });
          const overflows = await page.evaluate(() => {
            const wide = [];
            const nav = document.querySelector(".sidebar");
            if (nav.scrollWidth > nav.clientWidth + 2) wide.push("navigation");
            for (const section of ["home", "settings", "queue", "outputs", "glossary"]) {
              document.querySelector('[data-page="' + section + '"]').click();
              const main = document.querySelector(".main");
              if (main.scrollWidth > main.clientWidth + 2) wide.push(section);
            }
            return wide;
          });
          assert.deepEqual(overflows, [], code + " at " + width + "px");
        }
        assert.equal(await page.inputValue("#langto"), "pt-BR");
        assert.equal(await page.inputValue("#customrange"), "1,3-8");
        assert.ok(await page.isChecked('[data-pdf-option="ignore_cache"]'));
        assert.equal(await page.inputValue("#model"), "test model");
        assert.equal(await page.inputValue("#apikey"), "unsaved local value");
      }
      assert.equal(titles.size, languages.length, "Expected distinct localized home titles");
      assert.equal(layoutWarnings.size, languages.length, "Expected localized page transfer warnings");
      await page.reload();
      assert.equal(await page.inputValue("#topbar-lang"), "pt");
      assert.equal(await page.inputValue("#apikey"), "");
      await page.waitForSelector("#svc option", { state: "attached" });
      // The viewport checks end on the glossary. Reload preserves its URL hash.
      await page.click('[data-page="home"]');
      await page.selectOption("#pagerange", { value: "仅第一页" });
      await page.click('[data-page="settings"]');
      await page.click("#term-options summary");
      const saveRates = async expected => {
        const saved = page.waitForResponse(r => r.url().endsWith("/api/settings") && r.request().method() === "PUT");
        await page.click("#save-settings");
        const reply = await saved;
        assert.equal(reply.status(), 200, await reply.text());
        const cfg = await reply.json();
        assert.deepEqual([cfg.qps, cfg.pool_max_workers, cfg.term_qps, cfg.term_pool_max_workers], expected);
        await page.waitForFunction(() => document.querySelector("#rate").value === "custom");
        assert.equal(await page.inputValue("#pagerange"), "仅第一页");
      };
      // The main and term channels use Gradio's floor-based RPM conversion
      // and its independent concurrent-thread calculation.
      await page.selectOption("#rate", "rpm");
      await page.fill("#qps", "119");
      await page.selectOption("#term-rate", "threads");
      await page.fill("#term-workers", "40");
      await saveRates([1, 10, 20, 20]);
      await page.selectOption("#rate", "threads");
      await page.fill("#workers", "45");
      await page.selectOption("#term-rate", "rpm");
      await page.fill("#term-qps", "191");
      await saveRates([25, 25, 3, 30]);
      await page.fill("#workers", "17");
      await page.fill("#qps", "9");
      await page.fill("#term-workers", "12");
      await page.fill("#term-qps", "5");
      await page.click("#clear-layout");
      await saveRates([9, 17, 5, 12]);
      await page.waitForFunction(() => document.querySelector("#layout-remote").style.display === "none");
      assert.equal(await page.inputValue("#rpc-doclayout"), "");
    });
    await runSite(browser, ["--ui-lang", "en"], async page => {
      assert.equal(await page.inputValue("#topbar-lang"), "en");
      assert.equal(await page.textContent("#page-home h1"), "Translate PDF");
      const prefs = page.waitForResponse(r => r.url().endsWith("api/prefs") && r.request().method() === "PUT");
      await page.selectOption("#topbar-lang", "zh-TW");
      assert.equal((await prefs).status(), 200);
      assert.equal(await page.inputValue("#uilang"), "zh-TW");
      await page.reload();
      assert.equal(await page.inputValue("#topbar-lang"), "en");
    });
    console.log("11 locales, responsive views, rate conversion, language preference and --ui-lang priority passed");
  } finally { await browser.close(); }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
