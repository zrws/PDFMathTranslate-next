"""Measure real provider matching for a large manual glossary on Linux.

Complements rust-cli-glossary.py, which measures UI paging and CSV search.
Only a temporary loopback adapter receives the generated text.
Use --rows 42000 --encoding utf-16-le --no-header to check a legacy file.
The default 700,000-row UTF-8 benchmark remains byte-for-byte unchanged.
"""

import argparse
import json
import os
import re
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        return

    def do_POST(self):
        if self.headers.get("Authorization") != "Bearer local-test":
            self.send_error(401)
            return
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.prompts.append(data["messages"][-1]["content"])
        reply = json.dumps(
            {
                "choices": [
                    {"message": {"role": "assistant", "content": "术语测试完成。"}}
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def usage(process):
    status = Path(f"/proc/{process.pid}/status").read_text()
    return {
        name: int(size) * 1024
        for name, size in re.findall(
            r"^(VmHWM|VmRSS):\s+(\d+) kB", status, re.MULTILINE
        )
    }


def send(proc, msg):
    print(json.dumps(msg), file=proc.stdin, flush=True)
    value = json.loads(proc.stdout.readline())
    assert "error" not in value, value
    return value


def run(bin_path, server, size, encoding="utf-8", no_header=False):
    with tempfile.TemporaryDirectory() as td:
        path = Path(td) / "user.csv"
        with path.open("w", encoding=encoding, newline="") as out:
            if encoding != "utf-8":
                out.write("\ufeff")
            if not no_header:
                out.write("source,target,tgt_lng\n")
            for n in range(size):
                out.write(f"Source {n:06},Target {n:06},\n")
            out.write("SOURCE 000000,Duplicate,\n")
            out.write("layer,Wrong Language,en\n")
            out.write("layer,Layer Term,zh-CN\n")
            out.write("top layer,Top Layer,zh\n")
            out.write('"alpha, beta","Gamma, Delta",zh-CN\n')
        config = {
            "translate_engine_settings": {
                "translate_engine_type": "OpenAICompatible",
                "openai_compatible_base_url": f"http://127.0.0.1:{server.server_port}/v1",
                "openai_compatible_api_key": "local-test",
                "openai_compatible_model": "local",
            },
            "translation": {
                "lang_in": "en",
                "lang_out": "zh-CN",
                "ignore_cache": True,
                "glossaries": str(path),
            },
        }
        with subprocess.Popen(
            [bin_path, "provider-json"],
            cwd=td,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf8",
            env={**os.environ, "PDF2ZH_HOME": td, "NO_PROXY": "127.0.0.1"},
        ) as proc:
            try:
                assert send(proc, {"settings": config})["type"] == "ready"
                before = usage(proc)
                begin = time.monotonic()
                for i in range(3):
                    source = (
                        f"Compare source {size - 1:06}, SOURCE 000000 and Source 000000. "
                        "Check top    layer and alpha, beta."
                    )
                    result = send(proc, {"id": i, "kind": "text", "text": source})
                    assert result["output"] == "术语测试完成。", result
                elapsed = time.monotonic() - begin
                after = usage(proc)
            finally:
                proc.stdin.close()
                proc.wait(timeout=60)
        assert not proc.returncode
        assert len(server.prompts) == 3
        for prompt in server.prompts:
            for term in (
                "Target 000000",
                f"Target {size - 1:06}",
                "Layer Term",
                "Top Layer",
                "Gamma, Delta",
            ):
                assert prompt.count(term) == 1, term
            assert not any(
                bad in prompt
                for bad in ("Duplicate", "Wrong Language", "Target 000001")
            )
        print(
            json.dumps(
                {
                    "rows": size + 5,
                    "bytes": path.stat().st_size,
                    "requests": len(server.prompts),
                    "seconds": round(elapsed, 3),
                    "ready_bytes": before["VmRSS"],
                    "final_bytes": after["VmRSS"],
                    "peak_bytes": after["VmHWM"],
                }
            )
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    parser.add_argument("--rows", default=700_000, type=int)
    parser.add_argument(
        "--encoding", choices=("utf-8", "utf-16-le", "utf-16-be"), default="utf-8"
    )
    parser.add_argument("--no-header", action="store_true")
    args = parser.parse_args()
    if args.rows < 3:
        parser.error("--rows must be at least three")
    with ThreadingHTTPServer(("127.0.0.1", 0), Adapter) as server:
        server.prompts = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(
                args.bin.resolve(strict=True),
                server,
                args.rows,
                args.encoding,
                args.no_header,
            )
        finally:
            server.shutdown()
