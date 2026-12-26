/**
 * Drive the compiled EasyUI resources and actual Windows dispatcher through
 * private test pipes. WebView2 itself, Win32 dialogs and DPI need Windows
 * coverage with rust-window.ps1. Chromium does not access a live web server.
 *
 * Set PDFTOTEXT to a local Poppler executable to check the actual text too.
 * node tests/native/rust-easyui.cjs HOST_TEST_EXE PREVIEW_APP FRESH_DIRECTORY [WINE]
 */
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const readline = require("node:readline");
const { spawn, execFileSync } = require("node:child_process");
const { once } = require("node:events");
const { chromium } = require("playwright-core");
const { serve, exercise } = require("./rust-easyui-scenario.cjs");
const entry = "https://pdfmathtranslate.local/index.html";
const [exe, payload, directory, wine] = process.argv.slice(2);
assert(exe && payload && directory, "Need test executable, preview payload and a fresh directory");
const root = path.resolve(directory);
const app = path.resolve(payload);
const native = file => wine ? "Z:" + file.replaceAll("/", "\\") : file;
const name = "讲义.pdf";

function sourcePdf() {
  const paragraph = "This study provides a numerical experiment for spectral imaging.";
  const body = "BT /F1 12 Tf 54 700 Td (" + paragraph + ") Tj ET\n";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    "<< /Type /Page /MediaBox [0 0 612 792] /Parent 2 0 R /Contents 4 0 R " +
      "/Resources << /Font << /F1 5 0 R >> >> >>",
    "<< /Length " + body.length + " >>\nstream\n" + body + "endstream",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  const offsets = [];
  let pdf = "%PDF-1.7\n";
  for (const object of objects) {
    offsets.push(pdf.length);
    pdf += offsets.length + " 0 obj\n" + object + "\nendobj\n";
  }
  const xref = pdf.length;
  pdf += "xref\n0 6\n0000000000 65535 f \n";
  for (const n of offsets) pdf += String(n).padStart(10, "0") + " 00000 n \n";
  return Buffer.from(pdf + "trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n" + xref + "\n%%EOF\n");
}

function verifyOutput() {
  const home = path.join(root, "home");
  function files(folder, suffix, count) {
    const dir = path.join(home, folder);
    const names = fs.readdirSync(dir, { recursive: true }).filter(name => name.endsWith(suffix));
    assert.equal(names.length, count, folder);
    return names.map(name => fs.readFileSync(path.join(dir, name)));
  }
  const outputs = files("work/outputs", ".pdf", 2);
  const downloads = files("Downloads", ".pdf", 2);
  const [glossary] = files("work/outputs", ".csv", 1);
  assert.deepEqual(files("Downloads", ".csv", 1), [glossary]);
  assert.deepEqual(glossary.toString().trim().split(/\r?\n/), [
    "source,target,tgt_lng", "spectral imaging,光谱成像,",
  ]);
  let hasSource = 0;
  for (const pdf of outputs) {
    assert.equal(pdf.subarray(0, 5).toString(), "%PDF-");
    assert.equal(downloads.filter(saved => pdf.equals(saved)).length, 1);
    if (process.env.PDFTOTEXT) {
      const text = execFileSync(process.env.PDFTOTEXT, ["-enc", "UTF-8", "-", "-"], {
        input: pdf, encoding: "utf8", windowsHide: true,
      }).replace(/\s/g, "");
      assert.equal(text.split("本研究给出了光谱成像的数值实验。").length, 2);
      hasSource += text.split("Thisstudyprovidesanumericalexperimentforspectralimaging.").length - 1;
    }
  }
  if (process.env.PDFTOTEXT) assert.equal(hasSource, 1);
  return { identicalCopies: 3, glossaryTerm: true, extractedText: !!process.env.PDFTOTEXT };
}

async function run(model, browser, fixture) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 960 }, locale: "zh-CN" });
  const page = await context.newPage();
  page.setDefaultTimeout(120000);
  const args = [path.resolve(exe), "--ignored", "--exact", "window::ui_pipe::connected_ui",
    "--nocapture", "--test-threads=1"];
  const child = spawn(wine || args.shift(), args, {
    cwd: root,
    env: {
      ...process.env, RUST_TEST_PAYLOAD: native(app), RUST_TEST_DIR: native(root),
      RUST_TEST_PORT: String(model.port), HTTP_PROXY: "http://127.0.0.1:1",
      HTTPS_PROXY: "http://127.0.0.1:1", NO_PROXY: "127.0.0.1,localhost",
    },
    stdio: ["pipe", "pipe", "inherit"],
    windowsHide: true,
  });
  // The close event also waits for the last stdout line.
  const exit = once(child, "close");
  let fail, ready, closed = false, ending = false;
  const failed = new Promise((_, reject) => { fail = reject; });
  const listening = new Promise(resolve => { ready = resolve; });
  const send = v => child.stdin.write(JSON.stringify(v) + "\n");
  child.stdin.on("error", fail);
  exit.then(([code]) => {
    if (!ending || code !== 0) fail(new Error("Host test exited with " + code));
  }, fail);
  const fatal = setTimeout(() => fail(new Error("Desktop test timed out")), 1200_000);
  const stats = { assets: 0, state: 0, patch: 0, reply: 0, previews: 0, imports: 0 };
  let delivery = Promise.resolve();
  const assets = new Map();
  const lines = readline.createInterface({ input: child.stdout, crlfDelay: Infinity });
  lines.on("line", line => {
    if (!line.startsWith("@easyui ")) return;
    try {
      const frame = JSON.parse(line.slice(8));
      if (frame.type === "listening") return ready();
      if (frame.type === "closed") { closed = true; return; }
      if (frame.type === "asset") {
        const asset = assets.get(frame.url);
        stats.assets++;
        asset.resolve({ body: Buffer.from(frame.content, "base64"), contentType: frame.mime });
        return;
      }
      assert(!line.includes("fixture-local"), "credential reached renderer");
      assert(["state", "patch", "reply"].includes(frame.type), "unexpected frame");
      stats[frame.type]++;
      if (frame.type === "reply" && frame.data?.image) stats.previews++;
      delivery = delivery.then(() => page.evaluate(value => window.deliverFrame(value), frame)).catch(fail);
    } catch (err) { fail(err); }
  });

  async function drive() {
    await listening;
    page.on("pageerror", fail);
    await page.route("**/*", async route => {
      try {
        const url = route.request().url();
        assert(url === entry || url.startsWith(new URL(entry).origin + "/assets/"), "external request");
        if (!assets.has(url)) {
          let resolve;
          const value = new Promise(r => { resolve = r; });
          assets.set(url, { resolve, value });
          send({ kind: "asset", url });
        }
        await route.fulfill(await assets.get(url).value);
      } catch (e) { fail(e); await route.abort().catch(() => {}); }
    });
    await page.exposeFunction("postNative", (request, files) => {
      try {
        if (request.action === "import") {
          assert.deepEqual(files, [[name, fixture.data.length]]);
          stats.imports++;
        } else {
          assert.equal(files.length, 0);
        }
        send(request);
      } catch (e) { fail(e); }
    });
    await page.addInitScript(() => {
      const subscribers = [];
      window.deliverFrame = data => subscribers.forEach(cb => cb({ data }));
      window.chrome ??= {};
      Object.defineProperty(window.chrome, "webview", { value: {
        addEventListener(event, cb) { if (event === "message") subscribers.push(cb); },
        postMessage(v) { void window.postNative(v, []); },
        postMessageWithAdditionalObjects(v, files) {
          void window.postNative(v, files.map(f => [f.name, f.size]));
        },
      }});
    });
    await page.goto(entry, { waitUntil: "load" });
    const result = await exercise(page, model, {...fixture, guardDraft: true});
    await delivery;
    assert.equal(stats.imports, 1);
    for (const k of ["state", "patch", "reply", "assets", "previews"]) assert(stats[k] > 0, k);
    ending = true;
    child.stdin.end(JSON.stringify({ kind: "end" }) + "\n");
    await exit;
    assert(closed);
    result.saved = verifyOutput();
    fs.writeFileSync(path.join(root, "result.json"), JSON.stringify({ stats, result }, null, 2));
    console.log({ stats, result });
  }
  try {
    await Promise.race([drive(), failed]);
  } catch (error) {
    await fixture.shot(page, "failure").catch(() => {});
    throw error;
  } finally {
    clearTimeout(fatal);
    if (child.exitCode === null && !child.killed) child.kill();
    await context.close();
  }
}
async function main() {
  for (const file of ["pdf2zh.exe", "portable.marker", "rust-preview.marker", "resources/babeldoc"]) {
    assert(fs.existsSync(path.join(app, file)), "need bundled portable preview: " + file);
  }
  fs.mkdirSync(root);
  const data = sourcePdf();
  fs.writeFileSync(path.join(root, name), data);
  fs.writeFileSync(path.join(root, "ui-test.marker"), "");
  const shot = async (page, label) => {
    assert(/^[a-z0-9_-]+$/.test(label));
    await page.screenshot({ path: path.join(root, label + ".png"), timeout: 30000 });
  };
  const model = await serve();
  try {
    const browser = await chromium.launch({
      executablePath: process.env.CHROMIUM_PATH || undefined,
      headless: true, args: ["--disable-background-networking"],
    });
    try { await run(model, browser, { name, data, shot }); }
    finally { await browser.close(); }
  } finally {
    await model.close();
  }
}
main().catch(e => { console.error(e); process.exitCode = 1; });
