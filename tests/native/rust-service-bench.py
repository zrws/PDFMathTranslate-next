"""Cold, isolated worker comparisons. Only the loopback test server sees the paper.

Run from the repository root with psutil and PyMuPDF installed. Supply a home
with the verified assets and no personal data. The OPUS option additionally
uses the models checked by rust-bench-data.py. Only --reuse-inference reads or
writes a sentence log. Use that flag on public samples only.
"""

import argparse
import csv
import hashlib
import json
import multiprocessing
import os
import re
import secrets
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import psutil
import pymupdf


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.headers.get("Authorization") != "Bearer local-benchmark":
            self.send_error(401)
            return
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = payload["messages"][-1]["content"]
        with self.server.tally:
            self.server.count += 1

        def translate(text):
            parts = re.split(r"(\{v\d+\}|</?(?:style|s\d+)[^>]*>|\{\{\d+\}\})", text)
            return "".join(
                s if i % 2 or not s.strip() else self.server.part(s)
                for i, s in enumerate(parts)
            )

        marker = "## Here is the input:"
        if marker in prompt:
            batch = json.loads(prompt.rsplit(marker, 1)[1])
            response = json.dumps(
                [{"id": x["id"], "output": translate(x["input"])} for x in batch],
                ensure_ascii=False,
            )
        else:
            for marker in (
                "translation is unnecessary.\n\n",
                "Output the translation only.\n\n",
                "Now translate the following text:\n\n",
            ):
                prompt = prompt.split(marker)[-1]
            response = translate(prompt)
        msg = {"role": "assistant", "content": response or "。"}
        data = json.dumps(
            {
                "id": "benchmark",
                "model": payload["model"],
                "object": "chat.completion",
                "choices": [{"index": 0, "message": msg, "finish_reason": "stop"}],
            }
        ).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            with self.server.tally:
                self.server.disconnected += 1


def worker_high_water(pid):
    # /proc reports this address space only. Direct wait4/getrusage can
    # include memory inherited before exec when the benchmark hosts OPUS.
    if sys.platform.startswith("linux"):
        try:
            with open(f"/proc/{pid}/status", "rb") as status:
                for line in status:
                    if line.startswith(b"VmHWM:"):
                        return int(line.split()[1]) * 1024
        except (OSError, ValueError, IndexError):
            pass
    elif sys.platform == "win32":
        try:
            return psutil.Process(pid).memory_info().peak_wset
        except psutil.Error:
            pass
    return 0


def tree_rss(pid):
    try:
        parent = psutil.Process(pid)
        processes = [parent, *parent.children(recursive=True)]
    except psutil.NoSuchProcess:
        return 0
    total = 0
    for process in processes:
        try:
            total += process.memory_info().rss
        except psutil.NoSuchProcess:
            pass
    return total


def sha256(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inspect(path, source, expected):
    with pymupdf.open(source) as original, pymupdf.open(path) as doc:
        assert doc.page_count == original.page_count == expected
        chinese = []
        placeholders = []
        for i, page in enumerate(doc):
            rect = page.rect
            # Only count new text on the translated half.
            right = pymupdf.Rect(rect.width / 2, 0, rect.width, rect.height)
            text = page.get_text(clip=right)
            chinese.append(len(re.findall(r"[\u3400-\u9fff]", text)))
            if re.search(r"\{v\d+\}|</?s\d+>|</?style[ >]", text):
                placeholders.append(i + 1)
        return {
            "pages": expected,
            "pages_with_chinese": sum(x > 0 for x in chinese),
            "chinese_characters": sum(chinese),
            "leaked_placeholder_pages": placeholders,
        }


def measure(server, pdf, target, exe, kind, args):
    target.mkdir()
    with pymupdf.open(pdf) as doc:
        expected = doc.page_count
    use_wine = kind == "rust" and args.wine

    def native(path):
        return "Z:" + str(path).replace("/", "\\") if use_wine else str(path)

    nonce = secrets.token_hex(24)
    service = {
        "translate_engine_type": "OpenAICompatible",
        "openai_compatible_base_url": f"http://127.0.0.1:{server.server_port}/v1",
        "openai_compatible_api_key": "local-benchmark",
        "openai_compatible_model": args.provider,
    }
    if args.api_timeout is not None:
        service["openai_compatible_timeout"] = str(args.api_timeout)
    settings = {
        "basic": {"input_files": []},
        "translate_engine_settings": service,
        "term_extraction_engine_settings": service,
        "translation": {
            "output": native(target),
            "lang_in": "en",
            "lang_out": "zh-CN",
            "qps": 4,
            "min_text_length": 5,
            "no_auto_extract_glossary": True,
            "ignore_cache": not args.use_engine_cache,
        },
        "pdf": {
            "no_mono": not args.also_mono,
            "no_dual": False,
            "translate_table_text": True,
            "watermark_output_mode": "no_watermark",
        },
    }
    if args.pages:
        settings["pdf"]["pages"] = args.pages
    policy = {
        "tier": args.tier,
        "document_concurrency": 1,
        "local_compute_threads": 2,
        "api_qps_cap": 2 if args.tier == "eco" else 4,
        "api_inflight_limit": {"eco": 4, "balanced": 8, "performance": 16}[args.tier],
        "preview_concurrency": 1,
        "gpu": False,
    }
    boot = {
        "settings": settings,
        "file": native(pdf),
        "policy": policy,
        "event_nonce": nonce,
    }
    cmd = (
        [exe, "worker"]
        if kind == "rust"
        else [exe, "-u", "-m", "pdf2zh_next.desktop.worker", "--translate"]
    )
    env = dict(
        os.environ,
        HOME=str(args.home),
        USERPROFILE=str(args.home),
        PDF2ZH_HOME=str(args.home),
        PYTHONUTF8="1",
        NO_PROXY="127.0.0.1,localhost",
        OPENBLAS_NUM_THREADS="2",
        OMP_NUM_THREADS="2",
    )
    if use_wine:
        cmd.insert(0, args.wine.absolute())
        env.pop("PDF2ZH_ORT_DYLIB", None)
        env.pop("USERPROFILE", None)
        env["PDF2ZH_HOME"] = native(args.home)
    if kind == "python":
        env["PYTHONPATH"] = args.pythonpath
    if server.model:
        initial_hits, initial_calls = server.model.hits, server.model.calls
    server.count = server.disconnected = 0
    final = {}
    started = time.perf_counter()
    peak = [0, 0, 0]
    samples = 0
    monitor_complete = threading.Event()
    phase = "start"
    stop = threading.Event()
    with (
        (target / "stderr.log").open("wb") as log,
        subprocess.Popen(
            cmd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=log,
            cwd=target,
            text=True,
            encoding="utf-8",
        ) as child,
    ):
        # Stream every observation, including the high-water mark. Keeping
        # only periodic snapshots used to omit short peaks seen by the sampler.
        def sample():
            nonlocal samples
            adapter = psutil.Process()
            with (target / "rss.csv").open("w", newline="", encoding="utf-8") as track:
                writer = csv.writer(track)
                writer.writerow(
                    (
                        "seconds",
                        "stage",
                        "cpu_seconds",
                        "worker",
                        "adapter",
                        "worker_hwm",
                    )
                )
                proc = psutil.Process(child.pid)
                while not stop.wait(0.025):
                    rss = tree_rss(child.pid)
                    external = adapter.memory_info().rss
                    hwm = worker_high_water(child.pid)
                    elapsed = time.perf_counter() - started
                    try:
                        cpu = proc.cpu_times()
                        seconds = round(cpu.user + cpu.system, 3)
                    except psutil.NoSuchProcess:
                        # The last observation can still contain a new peak.
                        seconds = None
                    writer.writerow(
                        (round(elapsed, 6), phase, seconds, rss, external, hwm)
                    )
                    samples += 1
                    peak[0] = max(peak[0], rss)
                    peak[1] = max(peak[1], rss + external)
                    peak[2] = max(peak[2], hwm)
                    if seconds is None:
                        break

            monitor_complete.set()

        monitor = threading.Thread(target=sample, daemon=True)
        monitor.start()
        child.stdin.write(json.dumps(boot) + "\n")
        child.stdin.flush()
        outputs = {}
        failure = None
        prefix = "PDF2ZH_EVENT " + nonce + " "
        for line in child.stdout:
            if not line.startswith(prefix):
                continue
            event = json.loads(line[len(prefix) :])
            if event is None:
                break
            if event.get("stage"):
                phase = event["stage"]
            if event["type"] == "finish":
                outputs = event["outputs"]
                final = event
            if event["type"] == "error":
                failure = event.get("error", "Translation failed")
        child.stdin.close()
        try:
            # Legacy Python can still be joining its callback threads and
            # releasing the layout model after its end-of-events sentinel.
            child.wait(timeout=360 if kind == "python" else 30)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
        finally:
            stop.set()
            monitor.join()
    seconds = time.perf_counter() - started
    if child.returncode or failure or "dual" not in outputs:
        raise RuntimeError(
            f"{kind} {pdf.name} {child.returncode} {failure}, see {target}/stderr.log"
        )
    if not monitor_complete.is_set() or not samples:
        raise RuntimeError("Worker memory sampler stopped before completion")
    if use_wine:
        outputs["dual"] = Path(
            outputs["dual"].removeprefix("\\\\?\\")[2:].replace("\\", "/")
        )
    result = dict(
        worker=kind,
        isolated_adapter=True,
        wine=bool(use_wine),
        policy=policy,
        engine_cache=args.use_engine_cache,
        input=pdf.name,
        sha256=sha256(pdf),
        executable_sha256=sha256(exe),
        output_sha256=sha256(outputs["dual"]),
        provider=args.provider,
        requests=server.count,
        timeout_override=args.api_timeout,
        elapsed_seconds=round(seconds, 3),
        sample_count=samples,
        sample_sha256=sha256(target / "rss.csv"),
        worker_peak_rss=peak[0],
        worker_high_water_rss=peak[2] or None,
        worker_plus_adapter_peak_rss=peak[1],
        **inspect(outputs["dual"], pdf, expected),
    )
    result.update(
        disconnected=server.disconnected,
        output_bytes=Path(outputs["dual"]).stat().st_size,
    )
    if args.pages:
        result["page_selection"] = args.pages
    if args.also_mono:
        mono = str(outputs["mono"])
        if use_wine:
            mono = mono.removeprefix("\\\\?\\")[2:].replace("\\", "/")
        with pymupdf.open(mono) as translated:
            assert translated.page_count == expected
        result["mono_sha256"] = sha256(mono)
    if server.model:
        result.update(
            replay_opus=args.reuse_inference,
            inference_calls=server.model.calls - initial_calls,
            in_memory_hits=server.model.hits - initial_hits,
        )
    for key in (
        "unplaced_lines",
        "skipped_scans",
        "layout_cache_hits",
        "peak_rss_bytes",
    ):
        if key in final:
            result[key] = final[key]
    (target / "measurement.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result), flush=True)
    return result


def run_one(source, path, exe, kind, args):
    with ThreadingHTTPServer(("127.0.0.1", 0), Adapter) as server:
        server.model = None
        server.tally = threading.Lock()
        if args.provider == "opus":
            sys.path.insert(0, str(Path(__file__).resolve().parent / "legacy-mt"))
            from opus import Opus

            server.model = Opus(use_disk_cache=args.reuse_inference)
            server.part = server.model.part
        else:
            server.part = lambda s: "文档翻译测试" if len(s) > 14 else "测试"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            measure(server, source, path, exe, kind, args)
        finally:
            server.shutdown()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("pdf", type=Path, nargs="+")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--python", type=Path)
    p.add_argument("--pythonpath", default=str(Path("source").resolve()))
    p.add_argument("--rust", type=Path)
    p.add_argument(
        "--pages", help="Inspect selected pages, retaining the other source pages"
    )
    p.add_argument(
        "--also-mono",
        action="store_true",
        help="Also generate a mono PDF for structural checks",
    )
    p.add_argument(
        "--wine",
        type=Path,
        help="Wine 64-bit runner for a Windows --rust executable on Linux",
    )
    p.add_argument(
        "--tier", choices=["eco", "balanced", "performance"], default="balanced"
    )
    p.add_argument(
        "--use-engine-cache",
        action="store_true",
        help="Enable local engine caches for explicit warm comparisons",
    )
    p.add_argument(
        "--api-timeout", type=int, help="Local inference timeout override, in seconds"
    )
    p.add_argument("--provider", choices=["fixture", "opus"], default="fixture")
    p.add_argument(
        "--reuse-inference",
        action="store_true",
        help="Read and update the OPUS sentence log for layout regressions. Reported separately from cold runs.",
    )
    args = p.parse_args()
    if args.wine and not args.rust:
        p.error("--wine requires --rust")
    if args.reuse_inference and args.provider != "opus":
        p.error("--reuse-inference requires --provider opus")
    if not args.python and not args.rust:
        p.error("provide --python or --rust (or both)")
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=False)
    args.home = args.home.resolve(strict=True)
    measurements = []
    # Fresh adapter address space per worker/document. No shared ORT
    # arenas, prior PDF inspection caches or warm tokenizer allocations.
    context = multiprocessing.get_context("spawn")
    for index, pdf in enumerate(args.pdf, start=1):
        for kind, exe in [("python", args.python), ("rust", args.rust)]:
            if not exe:
                continue
            path = args.out / f"{index}-{kind}"
            runner = context.Process(
                target=run_one,
                args=(pdf.resolve(), path, exe.absolute(), kind, args),
            )
            runner.start()
            runner.join()
            if runner.exitcode != 0:
                raise SystemExit(f"{kind} benchmark failed, see {path}")
            measurements.append(json.loads((path / "measurement.json").read_bytes()))
    (args.out / "results.json").write_text(json.dumps(measurements, indent=2))


if __name__ == "__main__":
    main()
