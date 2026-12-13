"""Cold translation benchmark for a staged preview, run with the payload interpreter.

Set PDFMATH_BENCH_ROOT to the legacy-mt fixture root with models/ and papers/.
Use a fresh output directory. Preload OPUS once, clear translations per paper.
The timed region includes worker startup and PDF I/O, but not model loading.
Requires psutil and the legacy-mt ONNX/SentencePiece dependencies.
"""
import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import psutil

from opus import ROOT, Opus


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = body["messages"][-1]["content"]

        def translate(text):
            parts = re.split(r"(\{v\d+\}|</?style[^>]*>|\{\{\d+\}\})", text)
            return "".join(s if i % 2 else self.server.model.part(s) for i, s in enumerate(parts))

        marker = "## Here is the input:\n\n"
        if marker in prompt:
            batch = json.loads(prompt.rsplit(marker, 1)[1])
            response = json.dumps([dict(id=x["id"], output=translate(x["input"])) for x in batch],
                                  ensure_ascii=False)
        else:
            response = translate(prompt.split("translation is unnecessary.\n\n")[-1]
                                 .split("Output the translation only.\n\n")[-1])
        msg = dict(role="assistant", content=response)
        data = json.dumps(dict(id="opus", model="opus", object="chat.completion",
                               choices=[dict(index=0, message=msg, finish_reason="stop")])).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def measure(server, source, out):
    from pdf2zh_next.desktop.engine import worker_command

    model = server.model
    model.cache.clear()
    before = model.calls, model.hits
    out.mkdir()
    service = dict(translate_engine_type="OpenAICompatible", openai_compatible_api_key="local-only",
                   openai_compatible_base_url=f"http://127.0.0.1:{server.server_port}/v1",
                   openai_compatible_model="opus")
    settings = dict(basic=dict(input_files=[]), translate_engine_settings=service,
                    term_extraction_engine_settings=service,
                    translation=dict(output=str(out), lang_in="en", lang_out="zh-CN", qps=4,
                                     min_text_length=5, no_auto_extract_glossary=True, ignore_cache=True),
                    pdf=dict(no_mono=True, no_dual=False, translate_table_text=True,
                             watermark_output_mode="no_watermark"))
    command = worker_command(settings)
    if len(command) != 1 or Path(command[0]).name != "pdfmath-brayer.exe":
        raise RuntimeError("The staged preview worker is required")
    nonce = secrets.token_hex(24)
    boot = dict(settings=settings, file=str(source), event_nonce=nonce,
                policy=dict(local_compute_threads=2, api_qps_cap=2, api_inflight_limit=4))
    peak = [0, 0]
    stop = threading.Event()
    env = dict(os.environ, RAYON_NUM_THREADS="2", PDF2ZH_NO_BRIEF="1", PDF2ZH_TERMS="0")
    start = time.perf_counter()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          encoding="utf8", env=env) as proc:
        def sample():
            try:
                parent, child = psutil.Process(), psutil.Process(proc.pid)
                while not stop.wait(.1):
                    rss = child.memory_info().rss
                    peak[0] = max(peak[0], rss)
                    peak[1] = max(peak[1], rss + parent.memory_info().rss)
            except psutil.NoSuchProcess:
                return

        thread = threading.Thread(target=sample, daemon=True)
        thread.start()
        calls = 0
        finished = False
        try:
            proc.stdin.write(json.dumps(boot) + "\n")
            proc.stdin.flush()
            for line in proc.stdout:
                prefix = f"PDF2ZH_EVENT {nonce} "
                if not line.startswith(prefix):
                    continue
                event = json.loads(line[len(prefix):])
                if event is None:
                    break
                calls += event["type"] == "model_call"
                if event["type"] == "finish":
                    finished = Path(event["outputs"]["dual"]).is_file()
            if proc.wait(timeout=30) or not finished:
                raise RuntimeError(f"Worker rejected {source.name}")
        finally:
            stop.set()
            if proc.poll() is None:
                proc.kill()
            thread.join()
    return dict(seconds=round(time.perf_counter()-start, 2), peak_rss_bytes=peak,
                inferences=model.calls-before[0], hits=model.hits-before[1], requests=calls)


def main():
    cases = runpy.run_path(str(Path(__file__).resolve().parents[1] / "legacy-pdf-audit.py"))["CASES"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--home", type=Path, required=True, help="Isolated test home with .cache/babeldoc resources")
    parser.add_argument("--papers", nargs="+", choices=cases, default=["0209272", "0302270", "9902004"])
    args = parser.parse_args()
    out = args.output.resolve()
    home = str(args.home.resolve(strict=True))
    if not (args.home / ".cache/babeldoc").is_dir():
        parser.error("missing offline assets")
    out.mkdir(parents=True)
    os.environ.update(HOME=home, USERPROFILE=home, LOCALAPPDATA=home, APPDATA=home,
                      NO_PROXY="localhost,127.0.0.1", PDF2ZH_HOME=home)
    with ThreadingHTTPServer(("127.0.0.1", 0), Adapter) as server:
        server.model = Opus()
        server.model.log = out / "inference.jsonl"
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for key in args.papers:
                source = ROOT / "papers" / (key + ".pdf")
                if hashlib.sha256(source.read_bytes()).hexdigest() != cases[key][0]:
                    raise ValueError(source)
                row = measure(server, source, out / key)
                (out / f"{key}.json").write_text(json.dumps(row, indent=2), encoding="utf8")
                print(key, row, flush=True)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
