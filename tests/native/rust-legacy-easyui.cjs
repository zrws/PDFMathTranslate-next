/**
 * Exercise the built EasyUI with WebView2 messages confined to this process.
 * node tests/native/rust-legacy-easyui.cjs [desktop/EasyUi.Web/dist]
 */
"use strict";
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const root = path.resolve(process.argv[2] || path.join(__dirname, "../../desktop/EasyUi.Web/dist"));
const origin = "https://pdfmathtranslate.local";

async function main() {
  const browser = await chromium.launch({
    executablePath: process.env.CHROME_PATH || process.env.CHROMIUM_PATH || undefined,
    args: ["--disable-background-networking"],
  });
  try {
    const p = await browser.newPage({ viewport: { width: 1280, height: 800 }, reducedMotion: "reduce" });
    p.setDefaultTimeout(45000);
    const errors = [];
    p.on("pageerror", error => errors.push(error.message));
    await p.route("**/*", route => {
      const url = new URL(route.request().url());
      const file = path.resolve(root, "." + url.pathname);
      if (url.origin !== origin || !file.startsWith(root + path.sep) || !fs.existsSync(file)) {
        return route.abort();
      }
      return route.fulfill({ path: file });
    });
    await p.addInitScript(() => {
      const mode = new URL(location.href).searchParams.get("fixture");
      const output = mode === "output" || mode === "translated";
      const task = {
        id: "abc123", filename: "旧文献.pdf", legacyWeb: true, hasSource: mode === "valid",
        status: output ? "done" : "failed", terminal: true, phase: "finalizing",
        stage: "已迁移的历史", error: "", statusLabel: output ? "已完成" : "失败",
        progress: output ? 100 : 0, kinds: output ? ["dual"] : [], savedFiles: [],
        articleKey: "old", articleTitle: "旧文献", channelName: "历史配置", languages: "en → zh",
      };
      const state = {
        host: "rust", ready: true, assetsReady: true, syncState: "进度实时同步", reduceMotion: true,
        files: [], tasks: [task], channels: [], batchSummary: "", canSubmit: false,
        submitLabel: "开始翻译", source: "en", target: "zh-CN",
        languages: [{code:"en", label:"英语"}], targets: [{code:"zh-CN", label:"简体中文"}],
        allPages: true, mono: true, dual: true, useSourceDirectory: false, saveDirectory: "D:\\测试"
      };
      if (mode === "translated") {
        task.hasSource = true;
        task.legacyWeb = false;
        state.selectedTask = task.id;
      }
      const listeners = [];
      window.calls = [];
      const emit = data => listeners.forEach(fn => fn({ data: structuredClone(data) }));
      const preview = window.previewHarness = {
        requests: [], cancelled: [], hold: false,
        minimize: minimized => emit({ type: "windowState", maximized: false, minimized }),
      };
      window.chrome ||= {};
      window.chrome.webview = {
        addEventListener: (_, fn) => listeners.push(fn),
        postMessage({ id, action, data }) {
          if (action === "ready") return emit({ type: "state", data: state });
          if (action === "window" && data?.op === "query") {
            emit({ type: "windowState", maximized: false });
            return emit({ type: "reply", id, ok: true });
          }
          if (action === "cancelPreview") {
            preview.cancelled.push(id);
            return;
          }
          window.calls.push({ action, data });
          let value = null;
          if (action === "loadTaskSource") {
            state.files.push({ id: "prior", filename: task.filename, legacyWeb: true, pages: 1, bytes: 900 });
            state.selectedFile = "prior";
            state.canSubmit = true;
          }
          if (action === "previewTask") {
            state.selectedFile = null;
            state.selectedTask = task.id;
          }
          if (action === "preview") {
            preview.requests.push({ id, ...data });
            value = { page: data.page, pages: 3, image: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC" };
            if (preview.hold) {
              preview.late = () => emit({ type: "reply", id, ok: true, data: { ...value, page: 1 } });
              return;
            }
          } else emit({ type: "state", data: state });
          emit({ type: "reply", id, ok: true, data: value });
        },
      };
    });
    const button = name => p.getByRole("button", { name, exact: true });
    for (const mode of ["missing", "output", "valid"]) {
      await p.goto(origin + "/index.html?fixture=" + mode);
      await p.getByRole("link", { name: "任务队列", exact: true }).click();
      await button("展开详情").click();
      await p.locator('[data-task-id="abc123"]').waitFor();
      assert.equal(await button("按原配置重试").count(), 0);
      assert.equal(await button("按当前设置载入原文").count(), Number(mode === "valid"));
      assert.equal(await button("预览文档").count(), Number(mode !== "missing"));
      if (mode === "missing") {
        await p.getByText("原文不可用，请重新导入 PDF。", {exact:true}).waitFor();
        assert.deepEqual(await p.evaluate(() => window.calls), []);
        continue;
      }
      const upload = mode === "valid";
      await button(upload ? "按当前设置载入原文" : "预览文档").click();
      await p.getByRole("img", { name: "PDF 第 1 页" }).waitFor();
      assert.deepEqual(await p.evaluate(() => window.calls), [
        {action: upload ? "loadTaskSource" : "previewTask", data: {id:"abc123"}},
        {action: "preview", data: {identity:upload ? "prior" : "abc123", page:1, output:!upload}},
      ]);
      if (upload) {
        await button("预览 旧文献.pdf").waitFor();
        assert.ok(await button("开始翻译").isEnabled());
        await p.evaluate(() => { window.previewHarness.hold = true; });
        await button("下一页").click();
        await p.waitForFunction(() => window.previewHarness.requests.length === 2);
        await p.getByRole("link", { name: "任务队列", exact: true }).click();
        await p.waitForFunction(() => window.previewHarness.cancelled.length === 1);
        await p.evaluate(() => { window.previewHarness.hold = false; });
        await p.getByRole("link", { name: "翻译工作台", exact: true }).click();
        await p.getByRole("img", { name: "PDF 第 2 页" }).waitFor();
        await p.evaluate(() => window.previewHarness.late());
        await p.evaluate(() => { window.previewHarness.hold = true; });
        await button("下一页").click();
        await p.waitForFunction(() => window.previewHarness.requests.length === 4);
        await p.evaluate(() => window.previewHarness.minimize(true));
        await p.waitForFunction(() => window.previewHarness.cancelled.length === 2);
        await p.evaluate(() => {
          window.previewHarness.hold = false;
          window.previewHarness.minimize(false);
        });
        await p.getByRole("img", { name: "PDF 第 3 页" }).waitFor();
        await p.evaluate(() => {
          window.previewHarness.late();
          window.previewHarness.minimize(true);
        });
        await p.getByRole("img", { name: "PDF 第 3 页" }).waitFor({ state: "detached" });
        await p.evaluate(() => window.previewHarness.minimize(false));
        await p.getByRole("img", { name: "PDF 第 3 页" }).waitFor();
        const { requests, cancelled } = await p.evaluate(() => {
          const { requests, cancelled } = window.previewHarness;
          return { requests, cancelled };
        });
        assert.deepEqual(requests.map(r => r.page), [1, 2, 2, 3, 3, 3]);
        assert.ok(requests.every(r => r.identity === "prior" && !r.output));
        assert.deepEqual(cancelled, [requests[1].id, requests[3].id]);
        console.log("EasyUI preview cancellation is scoped to the original request across navigation and minimize.");
      } else {
        assert.equal(await p.getByRole("switch", {name:"译文"}).count(), 0);
      }
    }
    await p.goto(origin + "/index.html?fixture=translated");
    await p.getByRole("img", { name: "PDF 第 1 页" }).waitFor();
    await button("下一页").click();
    await p.getByRole("img", { name: "PDF 第 2 页" }).waitFor();
    const version = p.getByRole("switch", {name:"译文",exact:true});
    await version.click();
    await p.getByRole("img", { name: "PDF 第 1 页" }).waitFor();
    await p.getByLabel("预览页码").fill("3");
    await p.getByLabel("预览页码").press("Enter");
    await p.getByRole("img", { name: "PDF 第 3 页" }).waitFor();
    await p.getByRole("link", { name:"任务队列",exact:true }).click();
    await p.getByRole("link", { name:"翻译工作台",exact:true }).click();
    await p.getByRole("img", { name: "PDF 第 3 页" }).waitFor();
    assert.equal(await version.getAttribute("aria-checked"), "true");
    assert.deepEqual(await p.evaluate(() => window.previewHarness.requests.map(r => [r.output,r.page])),
      [[false,1],[false,2],[true,1],[true,3],[true,3]]);
    // The original and translated versions need separate page cursors.
    const requests = () => p.evaluate(() => window.previewHarness.requests.length);
    const before = await requests();
    await button("专注预览").click();
    await p.getByRole("dialog", { name:"专注预览" }).waitFor();
    await version.click();
    await p.getByRole("img", {name:"PDF 第 2 页"}).waitFor();
    await version.click();
    await p.getByRole("img", {name:"PDF 第 3 页"}).waitFor();
    await p.keyboard.press("Escape");
    await p.getByRole("dialog").waitFor({state:"hidden"});
    assert.equal(await requests(),before+2);
    assert.deepEqual(errors, []);
    console.log("EasyUI legacy migration: manual reload, missing source and output-only preview passed.");
  } finally { await browser.close(); }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
