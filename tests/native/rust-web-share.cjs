/**
 * Exercise --share entirely on loopback. The Host name is only a request
 * header. This test does not launch a tunnel or contact a public endpoint.
 * node tests/native/rust-web-share.cjs <pdf2zh executable>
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
const { setTimeout: wait } = require("node:timers/promises");

const executable = path.resolve(process.argv[2]);
const host = "share.example:8443";
const origin = "https://" + host;
const secret = randomUUID();

async function run() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "pdfmath-isolation-"));
  let service;
  try {
    const auth = path.join(home, "accounts.csv");
    fs.writeFileSync(auth, "member," + secret, { mode: 0o600 });
    const env = Object.fromEntries(Object.entries(process.env)
      .filter(([name]) => !name.toUpperCase().replaceAll("-", "_").startsWith("PDF2ZH_")));
    Object.assign(env, { HOME: home, PDF2ZH_HOME: home, USERPROFILE: home, PDF2ZH_SHARE_ORIGIN: origin });
    // No phase of this test should expose any local PDF, custom prompt or key.
    const local = path.join(home, "work", "uploads", "private.pdf");
    fs.mkdirSync(path.dirname(local), { recursive: true });
    fs.writeFileSync(local, secret, { mode: 0o600 });
    service = spawn(executable, ["--webui", "--share", "--server-port", "0", "--auth-file", auth,
      "--custom-system-prompt", secret], { cwd: home, env, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    let lines = "";
    for (const stream of [service.stdout, service.stderr]) stream.on("data", chunk => { lines += chunk; });
    const deadline = Date.now() + 30000;
    while (!lines.includes("WebUI ready: " + origin + "/")) {
      if (service.exitCode !== null || Date.now() > deadline) {
        throw new Error("WebUI did not start. " + lines.replaceAll(secret, "[redacted]"));
      }
      await wait(100);
    }
    assert.ok(!lines.includes(secret));
    const port = Number(lines.match(/WebUI upstream: http:\/\/127\.0\.0\.1:(\d+)\//)?.[1]);
    assert.ok(port > 0);
    const login = "Basic " + Buffer.from("member:" + secret).toString("base64");
    const call = async (route, method = "GET", override = {}) => {
      const headers = { host, origin, authorization: login, "x-forwarded-proto": "https",
        "Content-Type": "application/json", ...override };
      // Node's http.request doesn't infer a length for DELETE bodies. Avoid
      // leaving an unframed "{}" before the next request on a reused socket.
      if (method !== "GET") headers["Content-Length"] = "2";
      for (const name in headers) if (headers[name] === null) delete headers[name];
      const request = http.request({ hostname: "127.0.0.1", port, path: route, method, headers });
      request.end(method === "GET" ? undefined : "{}");
      const [result] = await once(request, "response");
      let body = "";
      for await (const chunk of result) body += chunk;
      assert.ok(!body.includes(secret) && !body.includes(home));
      return { status: result.statusCode, body };
    };
    assert.equal((await call("/", "GET", { authorization: null })).status, 401);
    assert.equal((await call("/", "GET", { host: "other.example" })).status, 403);
    assert.equal((await call("/", "GET", { "x-forwarded-proto": "http" })).status, 403);
    assert.equal((await call("/", "GET", { origin: "https://other.example" })).status, 403);
    const page = await call("/", "GET", { origin: null });
    assert.equal(page.status, 200);
    assert.ok(page.body.includes('name="pdf2zh-shared"'));
    const csrf = page.body.match(/name="pdf2zh-csrf" content="([^"]+)"/)?.[1];
    assert.ok(csrf);
    const headers = { "x-pdf2zh-csrf": csrf };
    const settings = JSON.parse((await call("/api/settings")).body);
    assert.ok(settings.shared_session && settings.sensitive_input_disabled && !settings.config_auto_save);
    for (const key of ["custom_system_prompt", "base_url", "glossaries", "api_key", "api_key_set", "model"]) {
      assert.ok(!(key in settings));
    }
    assert.deepEqual(JSON.parse((await call("/api/tasks")).body), []);
    assert.equal((await call("/api/tasks", "DELETE", headers)).status, 200);
    assert.equal((await call("/api/tasks", "DELETE")).status, 403);
    assert.equal((await call("/api/tasks", "DELETE", { ...headers, origin: null })).status, 403);
    for (const [method, route] of [["PUT", "/api/settings"], ["POST", "/api/glossary"], ["POST", "/api/assets/prepare"]]) {
      assert.equal((await call(route, method, headers)).status, 403);
    }
    assert.equal((await call("/work/uploads/private.pdf")).status, 404);
    assert.equal((await call("/api/reveal", "POST", headers)).status, 404);
    assert.equal((await call("/api/files/from-url", "POST", headers)).status, 404);
    assert.equal(fs.readFileSync(local, "utf8"), secret);
    console.log("Shared origin, login, CSRF, privacy and locked settings passed");
  } finally {
    if (service && service.exitCode === null) {
      service.kill("SIGTERM");
      const guard = setTimeout(() => service.kill("SIGKILL"), 8000);
      await once(service, "exit");
      clearTimeout(guard);
    }
    const tmp = path.join(home, "tmp");
    const remaining = fs.existsSync(tmp) ? fs.readdirSync(tmp).filter(name => name.startsWith("web-share-")) : [];
    fs.rmSync(home, { recursive: true, force: true, maxRetries: 3 });
    // On Windows Node's kill() invokes TerminateProcess, skipping Rust Drop.
    if (process.platform !== "win32") assert.deepEqual(remaining, []);
  }
}

run().catch(error => { console.error(error); process.exitCode = 1; });
