/**
 * Local HTTP lifecycle checks for paged and legacy glossary endpoints.
 * node tests/native/rust-web-glossary.cjs <pdf2zh executable>
 * No PDF, browser, external service or model cache is needed.
 */
"use strict";
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { createInterface } = require("node:readline");
const { setTimeout: wait } = require("node:timers/promises");

const executable = path.resolve(process.argv[2]);
const count = 60000;
const source = "词".repeat(2600) + "#?.%";
const csv = "source,target\n" + source + ",unique\n" + ("repeat," + "x".repeat(220) + "\n").repeat(count);

async function baseUrl(child) {
  const timeout = setTimeout(() => child.kill("SIGKILL"), 90000);
  try {
    for await (const line of createInterface({ input: child.stdout })) {
      const url = line.match(/^WebUI ready: (http:\/\/127\.0\.0\.1:\d+\/)/)?.[1];
      if (url) return url;
    }
    throw new Error("Local WebUI failed to start");
  } finally { clearTimeout(timeout); }
}

async function main() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "pdfmath-spool-"));
  const env = Object.fromEntries(Object.entries(process.env)
    .filter(([name]) => !name.toUpperCase().replaceAll("-", "_").startsWith("PDF2ZH_")));
  Object.assign(env, { HOME: home, PDF2ZH_HOME: home, USERPROFILE: home });
  const child = spawn(executable, ["--gui", "--server-port", "0", "--disable-config-auto-save"], {
    cwd: home, env, windowsHide: true, stdio: ["ignore", "pipe", "inherit"],
  });
  const readers = [];
  try {
    const base = await baseUrl(child);
    const url = base + "api/glossary";
    const html = await (await fetch(base)).text();
    const csrf = html.match(/name="pdf2zh-csrf" content="([^"]+)"/)?.[1];
    assert.ok(csrf);
    const submit = (method, body, paged) => {
      const headers = { "X-PDF2ZH-CSRF": csrf, Origin: new URL(base).origin };
      if (method === "DELETE") headers["Content-Type"] = "application/json";
      return fetch(url + (paged ? "?offset=0&limit=1" : ""), { method, body, headers });
    };
    const upload = bytes => {
      const form = new FormData();
      form.set("file", new Blob([bytes], { type: "text/csv" }), "roundtrip.csv");
      return submit("POST", form, true);
    };
    const paged = await upload(csv);
    assert.equal(paged.status, 200);
    assert.equal((await paged.json()).total, count + 1);
    const tooLong = await upload("source,target\n" + "a".repeat(8193) + ",bad\n");
    assert.equal(tooLong.status, 400);
    assert.match((await tooLong.json()).detail, /8192/);

    // Neither consumer drains the response. Each body is deliberately larger
    // than a loopback socket buffer. A third must not hold another large file.
    for (let i = 0; i < 2; ++i) {
      const request = http.get(url, { agent: false });
      const [reader] = await once(request, "response");
      reader.pause();
      readers.push(reader);
      assert.equal(reader.statusCode, 200);
      assert.ok(Number(reader.headers["content-length"]) > 12 * 1024 * 1024);
    }
    const busy = await fetch(url);
    assert.equal(busy.status, 409);
    assert.ok((await busy.json()).detail);
    const search = await (await fetch(url + "?q=unique")).json();
    assert.equal(search.total, 1);
    assert.equal(search.rows[0].source, source);
    console.log("Slow readers bounded while paged search remains available");
    for (const reader of readers) reader.destroy();
    const deadline = Date.now() + 30000;
    let removed;
    do {
      await wait(150);
      removed = await submit("DELETE", JSON.stringify({ source: "repeat", file: "roundtrip.csv" }), false);
      if (removed.status === 409) await removed.text();
    } while (removed.status === 409 && Date.now() < deadline);
    assert.equal(removed.status, 200);
    assert.deepEqual(await removed.json(), [{ source, target: "unique", file: "roundtrip.csv" }]);
    const empty = await submit("DELETE", JSON.stringify({ source, file: "roundtrip.csv" }), true);
    assert.equal(empty.status, 200);
    assert.deepEqual(await empty.json(), { rows: [], total: 0 });
    assert.deepEqual(fs.readdirSync(path.join(home, "tmp")), []);
    console.log("Aborted streams cleaned up, long Unicode term removed without URL truncation");
  } finally {
    for (const reader of readers) reader.destroy();
    if (child.exitCode === null && !child.signalCode) {
      child.kill("SIGTERM");
      const guard = setTimeout(() => child.kill("SIGKILL"), 10000);
      await once(child, "close");
      clearTimeout(guard);
    }
    fs.rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
