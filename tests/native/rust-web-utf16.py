"""Loopback test for BOM-marked manual CSVs and downloaded extraction CSVs.

python tests/native/rust-web-utf16.py --bin /path/to/pdf2zh
Add --assets /path/to/babeldoc for a one-page PDF job using test-only model
responses. The optional PDF step requires PyMuPDF and a local ONNX runtime.
"""

import argparse
import codecs
import csv
import http.client
import io
import json
import os
import re
import secrets
import selectors
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.parse
import uuid
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def encode(text, endian):
    return ("\ufeff" + text).encode("utf-16-" + endian)


class Web:
    def __init__(self, process):
        with selectors.DefaultSelector() as events:
            events.register(process.stdout, selectors.EVENT_READ)
            if not events.select(timeout=120):
                raise TimeoutError("Local WebUI did not start")
        first = process.stdout.readline()
        match = re.search(r"http://127\.0\.0\.1:(\d+)/", first)
        assert match, "Expected the local WebUI address"
        self.port = int(match[1])
        self.origin = f"http://127.0.0.1:{self.port}"
        html = self.request("/", raw=True).decode("utf8")
        self.csrf = re.search(r'name="pdf2zh-csrf" content="([^"]+)"', html)[1]

    def request(
        self, path, method="GET", body=None, *, mime=None, status=200, raw=False
    ):
        headers = {}
        if method != "GET":
            headers = {
                "Origin": self.origin,
                "X-PDF2ZH-CSRF": self.csrf,
                "Content-Type": mime or "application/json",
            }
            if path == "tasks":
                headers["Idempotency-Key"] = str(uuid.uuid4())
        if isinstance(body, dict):
            body = json.dumps(body).encode()
        with closing(
            http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
        ) as client:
            url = path if path == "/" else "/api/" + path
            client.request(method, url, body=body, headers=headers)
            response = client.getresponse()
            data = response.read()
        assert response.status == status, (path, response.status, status)
        return data if raw else json.loads(data)

    def upload(self, name, data, status=200):
        pdf = name.endswith(".pdf")
        url = "files" if pdf else "glossary?offset=0&limit=2"
        media = "application/pdf" if pdf else "text/csv"
        boundary = secrets.token_hex(16)
        form = (
            (
                f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\n'
                f"Content-Type: {media}\r\n\r\n"
            ).encode()
            + data
            + f"\r\n--{boundary}--\r\n".encode()
        )
        return self.request(
            url,
            "POST",
            form,
            mime="multipart/form-data; boundary=" + boundary,
            status=status,
        )

    def search(self, term):
        return self.request(
            "glossary?" + urllib.parse.urlencode({"q": term, "limit": 2, "offset": 0})
        )


def manual(web):
    # A two-column file without headers and a reordered, language-tagged table.
    small = 'experimental results,实验结果\r\n"Quote, test","图📖\n第二行"\r\n'
    assert web.upload("two.csv", encode(small, "le"))["total"] == 2
    original = [
        {"source": "experimental results", "target": "实验结果", "file": "two.csv"},
        {"source": "Quote, test", "target": "图📖\n第二行", "file": "two.csv"},
    ]
    assert web.request("glossary") == original
    assert web.search("图📖") == {"rows": original[1:], "total": 1}
    for endian in ["le", "be"]:
        valid = encode("source,target\r\n" + "valid,replace\r\n" * 1000, endian)
        opposite = "le" if endian == "be" else "be"
        order = "little" if endian == "le" else "big"
        for malformed in (
            valid[:-1],
            valid + (0xD800).to_bytes(2, order),
            valid + (0xDC00).to_bytes(2, order),
            valid[:2] + encode(small, opposite)[2:],
            valid[:2] + b"plain,bytes\n",
            encode("source,wrong\n", endian),
            encode("src,target\n", endian),
            encode("source,target,source\n", endian),
            encode("first,value\nsecond,\0bad\n", endian),
        ):
            web.upload("two.csv", malformed, status=400)
            assert web.request("glossary") == original
        exact = "中" * 2730 + "ab"
        err = web.upload("two.csv", encode(f"large,{exact}x\n", endian), status=400)
        assert "8192" in err["detail"]
        assert web.request("glossary") == original
    after = web.request(
        "glossary?offset=0&limit=2",
        "DELETE",
        {"source": "Quote, test", "file": "two.csv"},
    )
    assert after == {"rows": original[:1], "total": 1}
    # The same Source/Target rows as the large comparison benchmark. Both the
    # submitted UTF-16BE file and the generated UTF-8 copy exceed 1 MiB.
    rows = 42_000
    data = (
        "target,tgt_lng,source\n"
        + "".join(f"Target {n:06},,Source {n:06}\n" for n in range(rows))
        + "UnwantedAlias,zh,detection\n"
        + "UnwantedFrench,fr,detection\n"
        + "检测精度,ZH_cn,detection\n"
    )
    assert web.upload("three.csv", encode(data, "be"))["total"] == rows + 4
    assert web.search("Source 041999")["rows"] == [
        {"source": "Source 041999", "target": "Target 041999", "file": "three.csv"}
    ]
    page = web.request(f"glossary?offset={rows + 3}&limit=1")
    assert page["rows"] == [
        {"source": "detection", "target": "检测精度", "file": "three.csv"}
    ]
    print(
        "UTF-16LE/BE upload, rejected replacements, paging, search and deletion passed"
    )


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        if self.headers.get("Authorization") != "Bearer local-only":
            self.send_error(401)
            return
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = "\n".join(m["content"] for m in data["messages"])
        if data["model"] == "fixture-terms":
            answer = json.dumps(
                [{"src": "spectral imaging", "tgt": "光谱成像"}], ensure_ascii=False
            )
        elif data["model"] == "fixture-body":
            self.server.prompts.append(prompt)
            answer = "光谱成像提高了实验结果中的检测精度。"
            if "## Here is the input:" in prompt:
                rows = json.loads(prompt.rsplit("## Here is the input:", 1)[1])
                answer = json.dumps(
                    [{"id": row["id"], "output": answer} for row in rows]
                )
        else:
            self.send_error(400)
            return
        body = json.dumps({"choices": [{"message": {"content": answer}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def document(web, server):
    import pymupdf

    base = f"http://127.0.0.1:{server.server_port}/v1"
    settings = web.request(
        "settings",
        "PUT",
        {
            "service": "OpenAICompatible",
            "base_url": base,
            "model": "fixture-body",
            "api_key": "local-only",
            "term_service": "OpenAICompatible",
            "term_base_url": base,
            "term_model": "fixture-terms",
            "term_api_key": "local-only",
            "resource_tier": "eco",
        },
    )
    assert settings["base_url"] == settings["term_base_url"] == base
    with pymupdf.open() as doc:
        doc.new_page().insert_text(
            (48, 100),
            "Spectral imaging improves detection in experimental results.",
            fontsize=12,
        )
        upload = web.upload("one.pdf", doc.tobytes())
    deadline = time.monotonic() + 180
    while (state := web.request("assets/status")["state"]) != "ready":
        assert state != "missing" and time.monotonic() < deadline, state
        time.sleep(0.2)
    task = web.request(
        "tasks",
        "POST",
        {
            "file_id": upload["file_id"],
            "lang_in": "en",
            "lang_out": "zh-CN",
            "no_dual": True,
            "no_mono": False,
            "auto_term_extraction": True,
            "save_auto_extracted_glossary": True,
        },
    )
    route = "tasks/" + task["id"]
    deadline = time.monotonic() + 240
    while (row := web.request(route))["status"] not in {"done", "cancelled", "failed"}:
        assert time.monotonic() < deadline, "Local PDF worker timed out"
        time.sleep(0.2)
    assert row["status"] == "done", row.get("error")
    assert server.prompts
    for prompt in server.prompts:
        assert all(term in prompt for term in ("实验结果", "检测精度", "光谱成像"))
        assert "Unwanted" not in prompt and "Target 000000" not in prompt
    pdf = web.request(route + "/download?kind=mono", raw=True)
    with pymupdf.open(stream=pdf, filetype="pdf") as doc:
        assert "检测精度" in "".join(doc[0].get_text().split())
    # Only extracted terms belong to this download. The two manual CSVs are
    # inputs to translation and must not be exported as newly inferred terms.
    data = web.request(route + "/download?kind=glossary", raw=True)
    assert data.startswith(codecs.BOM_UTF8 + b"source,target,tgt_lng")
    entries = list(csv.DictReader(io.StringIO(data.decode("utf-8-sig"))))
    assert [(e["source"], e["target"]) for e in entries] == [
        ("spectral imaging", "光谱成像")
    ]
    web.upload("export.csv", data)
    assert web.search("光谱成像")["rows"] == [
        {"source": "spectral imaging", "target": "光谱成像", "file": "export.csv"}
    ]
    print(
        "Local PDF translation, glossary prompt, extraction download and reimport passed"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--assets", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pdfmath-web-utf16-") as tmp:
        root = Path(tmp)
        if args.assets:
            for name in ("models", "fonts"):
                shutil.copytree(args.assets / name, root / ".cache/babeldoc" / name)
        env = {
            k: os.environ[k]
            for k in ("PATH", "LANG", "LD_LIBRARY_PATH", "PDF2ZH_ORT_DYLIB")
            if k in os.environ
        }
        env.update(
            HOME=tmp,
            PDF2ZH_HOME=tmp,
            PDF2ZH_LEGACY_ROOT=str(root / "legacy"),
            USERPROFILE=tmp,
            XDG_CACHE_HOME=str(root / ".cache"),
            XDG_CONFIG_HOME=str(root / ".config"),
            NO_PROXY="127.0.0.1,localhost",
            HTTP_PROXY="http://127.0.0.1:9",
            HTTPS_PROXY="http://127.0.0.1:9",
            ALL_PROXY="http://127.0.0.1:9",
        )
        cmd = [
            args.bin.resolve(strict=True),
            "--gui",
            "--share=false",
            "--server-port",
            "0",
            "--disable-config-auto-save",
        ]
        with subprocess.Popen(
            cmd, cwd=root, env=env, stdout=subprocess.PIPE, text=True, encoding="utf-8"
        ) as process:
            try:
                web = Web(process)
                manual(web)
                if args.assets:
                    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
                        server.prompts = []
                        threading.Thread(
                            target=server.serve_forever, daemon=True
                        ).start()
                        try:
                            document(web, server)
                        finally:
                            server.shutdown()
            finally:
                process.terminate()
                try:
                    process.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise


if __name__ == "__main__":
    main()
