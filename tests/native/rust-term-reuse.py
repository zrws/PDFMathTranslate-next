"""Exercise cross-channel terminology reuse with a real local Rust worker.

Use --bin PATH and, for a thin package, --assets PATH to a prepared BabelDOC
cache containing fonts/ and models/. The Linux test driver uses PyMuPDF only
to author and read a synthetic page. All model traffic stays on loopback.
"""

import argparse
import codecs
import http.client
import json
import os
import runpy
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pymupdf

HANDSHAKE = runpy.run_path(str(Path(__file__).with_name("rust-web-history.py")))[
    "handshake"
]
TERMS = {"terms-a": "光谱成像", "terms-b": "光谱影像", "terms-partial": "波谱成像"}
BODY = {"local-body": "模型翻译", "qwen-mt-plus": "机器翻译"}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        if self.headers.get("Authorization") != "Bearer local-only":
            self.send_error(401)
            return
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        model = payload["model"]
        self.server.calls.append(model)
        if model in {"terms-a", "local-body"} and self.server.calls.count(model) == 1:
            # These are failed attempts, not incomplete extraction batches.
            self.send_response(429 if model == "terms-a" else 503)
            self.send_header("Retry-After", "0.01")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        prompt = payload["messages"][-1]["content"]
        if model in TERMS:
            entries = [{"src": "spectral imaging", "tgt": TERMS[model]}]
            if model == "terms-partial":
                entries += [
                    {"src": "results", "tgt": None},
                    {"src": "bad\0source", "tgt": "术语"},
                    {"src": "bad target", "tgt": "术\0语"},
                    {"src": "detection", "tgt": "错" * 3000},
                ]
            result = json.dumps(entries, ensure_ascii=False)
        else:
            result = BODY[model] + "记录了光谱成像检测的实验结果。"
            if model == "qwen-mt-plus":
                assert "translation_options" in payload
                assert "spectral imaging" in prompt.lower()
                assert not any(value in prompt for value in TERMS.values())
            elif "## Here is the input:" in prompt:
                rows = json.loads(prompt.rsplit("## Here is the input:", 1)[1])
                result = json.dumps(
                    [{"id": row["id"], "output": result} for row in rows]
                )
        reply = json.dumps({"choices": [{"message": {"content": result}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def wait_until(read):
    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        if result := read():
            return result
        time.sleep(0.2)
    raise TimeoutError("Local worker did not finish")


def run(port, token, server, downloads):
    def request(resource, method="GET", data=None, mime="application/json"):
        headers = {"Authorization": "Bearer " + token, "Content-Type": mime}
        if resource == "tasks":
            headers["Idempotency-Key"] = str(uuid.uuid4())
        if isinstance(data, dict):
            data = json.dumps(data).encode()
        with closing(
            http.client.HTTPConnection("127.0.0.1", port, timeout=60)
        ) as client:
            client.request(method, "/api/" + resource, body=data, headers=headers)
            response = client.getresponse()
            raw = response.read()
            assert response.status == 200, (resource, response.status)
            return raw if "/download?" in resource else json.loads(raw)

    with pymupdf.open() as doc:
        doc.new_page().insert_text(
            (48, 100),
            "Spectral imaging improves detection in experimental results.",
            fontsize=12,
        )
        page = doc.tobytes()
    boundary = secrets.token_hex(16)
    body = (
        (
            f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="paper.pdf"\r\n'
            "Content-Type: application/pdf\r\n\r\n"
        ).encode()
        + page
        + f"\r\n--{boundary}--\r\n".encode()
    )
    file_id = request(
        "files", "POST", body, "multipart/form-data; boundary=" + boundary
    )["file_id"]

    def ready():
        status = request("assets/status")
        assert status["state"] != "missing", "Provide the verified cache via --assets"
        return status["state"] == "ready"

    wait_until(ready)
    base = f"http://127.0.0.1:{server.server_port}/v1"

    def task(model, terms, reuse):
        service = "QwenMt" if model == "qwen-mt-plus" else "OpenAICompatible"
        saved = request(
            "settings",
            "PUT",
            {
                "service": service,
                "base_url": base,
                "model": model,
                "api_key": "local-only",
                "term_service": "OpenAICompatible",
                "term_base_url": base,
                "term_model": terms,
                "term_api_key": "local-only",
                "resource_tier": "eco",
            },
        )
        assert saved["service"] == service and saved["term_model"] == terms
        assert saved["base_url"] == saved["term_base_url"] == base
        before = server.calls.count(terms)
        accepted = request(
            "tasks",
            "POST",
            {
                "file_id": file_id,
                "lang_in": "en",
                "lang_out": "zh-CN",
                "no_dual": True,
                "no_mono": False,
                "ignore_cache": False,
                "auto_term_extraction": True,
                "export_dir": str(downloads),
            },
        )
        route = "tasks/" + accepted["id"]

        def final():
            row = request(route)
            return row if row["status"] in {"done", "failed", "cancelled"} else None

        row = wait_until(final)
        assert row["status"] == "done", (model, terms, row.get("error"))
        assert row["extraction_complete"] is (terms != "terms-partial")
        if model == "local-body" and terms == "terms-a":
            calls = request("model-calls?task_id=" + accepted["id"])["rows"]
            outcomes = {(r["kind"], r["status"], r["code"]) for r in calls}
            assert {
                ("terminology", "error", "http_429"),
                ("terminology", "ok", ""),
                ("translation", "error", "http_503"),
                ("translation", "ok", ""),
            } <= outcomes, calls
        assert bool(row.get("glossary_reused")) == reuse, (model, terms)
        if reuse:
            assert row["glossary_scope"] == "document"
            assert server.calls.count(terms) == before
        else:
            assert server.calls.count(terms) > before
        csv = request(route + "/download?kind=glossary")
        assert csv.startswith(codecs.BOM_UTF8 + b"source,target,tgt_lng")
        assert ("spectral imaging," + TERMS[terms]).encode() in csv
        assert b"detection" not in csv and b"results" not in csv
        assert b"\0" not in csv
        pdf = request(route + "/download?kind=mono")
        with pymupdf.open(stream=pdf, filetype="pdf") as out:
            assert BODY[model] in "".join(out[0].get_text().split()), (model, terms)
        return csv

    original = task("local-body", "terms-a", False)
    assert task("qwen-mt-plus", "terms-a", True) == original
    changed = task("qwen-mt-plus", "terms-b", False)
    assert changed != original
    assert task("qwen-mt-plus", "terms-b", True) == changed
    # A malformed entry may not poison either the provider or paper cache.
    partial = task("qwen-mt-plus", "terms-partial", False)
    assert task("qwen-mt-plus", "terms-partial", False) == partial
    assert all(model in server.calls for model in BODY)
    print(json.dumps({"jobs": 6, "requests": server.calls}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--assets", type=Path)
    args = parser.parse_args()
    binary = args.bin.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="pdfmath-reuse-") as tmp:
        root = Path(tmp)
        downloads = root / "downloads"
        downloads.mkdir()
        if args.assets:
            for part in ("fonts", "models"):
                shutil.copytree(args.assets / part, root / ".cache/babeldoc" / part)
        env = {
            k: v
            for k, v in os.environ.items()
            if k.upper() == "PDF2ZH_ORT_DYLIB"
            or not k.upper().startswith(("PDF2ZH_", "PYTHON"))
        }
        env.update(
            PDF2ZH_HOME=tmp,
            PDF2ZH_LEGACY_ROOT=str(root / "legacy"),
            HOME=tmp,
            USERPROFILE=tmp,
            XDG_CACHE_HOME=str(root / ".cache"),
            XDG_CONFIG_HOME=str(root / ".config"),
            NO_PROXY="127.0.0.1,localhost",
            HTTP_PROXY="http://127.0.0.1:9",
            HTTPS_PROXY="http://127.0.0.1:9",
            ALL_PROXY="http://127.0.0.1:9",
        )
        with (
            ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server,
            subprocess.Popen(
                [binary, "serve"],
                cwd=tmp,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                text=True,
                encoding="utf-8",
            ) as process,
        ):
            server.calls = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                token = secrets.token_hex(32)
                port = HANDSHAKE(process, {"token": token, "downloads": str(downloads)})
                run(port, token, server, downloads)
            finally:
                process.stdin.close()
                try:
                    process.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
                finally:
                    server.shutdown()
            assert process.returncode == 0


if __name__ == "__main__":
    main()
