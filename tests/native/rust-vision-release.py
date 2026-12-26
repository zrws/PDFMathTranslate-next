"""Measure how much memory the document worker retains while the provider is slow.

A single OCR page ensures the only request happens after page analysis. The
test replies after sampling RSS, then checks the translated PDF. The data
excludes the protocol process, testing tools, UI and external service.
"""

import argparse
import hashlib
import json
import runpy
import statistics
import subprocess
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path

import psutil
import pymupdf

docs = runpy.run_path(str(Path(__file__).with_name("rust-documents.py")))


def measure(bin_path, home, root, server):
    server.release.clear()
    server.reached.clear()
    server.requests.clear()
    args = argparse.Namespace(bin=bin_path, home=home, out=root, wine=None)
    client = docs["Validate"](args, server)
    boot = client.boot(
        "slow-ocr",
        file=root / "扫描与文字.pdf",
        endpoint="slow",
        pdf={
            "pages": "2",
            "auto_enable_ocr_workaround": True,
            "only_include_translated_page": True,
        },
    )
    with (
        tempfile.TemporaryFile() as events,
        subprocess.Popen(
            [client.exe, "translate-json"],
            cwd=root,
            env=client.env,
            stdin=subprocess.PIPE,
            stdout=events,
            stderr=subprocess.PIPE,
        ) as child,
    ):
        try:
            child.stdin.write(boot.encode())
            child.stdin.flush()
            start = time.monotonic()
            while not server.reached.wait(0.5):
                if child.poll() is not None or time.monotonic() - start > 480:
                    raise RuntimeError(
                        "The OCR worker did not reach the local provider"
                    )
            workers = psutil.Process(child.pid).children()
            assert len(workers) == 1, workers
            worker = workers[0]
            assert "worker" in worker.cmdline()[1:]
            # The worker can finish scheduling before blocking on this request.
            time.sleep(1)
            samples = []
            for _ in range(11):
                samples.append(worker.memory_info().rss)
                time.sleep(0.1)
            server.release.set()
            _, err = child.communicate(timeout=180)
            events.seek(0)
            result = [json.loads(line) for line in events][-1]
            assert child.returncode == 0 and result["type"] == "finish", (
                result.get("type"),
                err[-128:],
            )
        finally:
            server.release.set()
            if child.poll() is None:
                child.kill()
    assert not result["unplaced_lines"]
    assert not result["skipped_scans"]
    with pymupdf.open(result["outputs"]["mono"]) as pdf:
        assert len(pdf) == 1 and "实验" in pdf[0].get_text()
        image_hash = hashlib.sha256(pdf[0].get_pixmap(dpi=108).samples).hexdigest()
    return {
        "binary_sha256": hashlib.sha256(client.exe.read_bytes()).hexdigest(),
        "requests": len(server.requests),
        "median_rss_while_waiting": statistics.median(samples),
        "rss_samples": samples,
        "peak_rss_bytes": result["peak_rss_bytes"],
        "image_sha256": image_hash,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--home", type=Path, required=True, help="Prepared OCR assets in a test home"
    )
    parser.add_argument(
        "--bin", type=Path, required=True, help="Rust pdf2zh executable"
    )
    parser.add_argument("--compare", type=Path, help="Earlier Rust pdf2zh build")
    args = parser.parse_args()
    runs = {
        "measurement": "Document worker only, RSS in bytes while awaiting the first translation of one scanned page",
        "sample_interval_seconds": 0.1,
        "initial_delay_seconds": 1,
        "render_dpi": 108,
    }
    with (
        tempfile.TemporaryDirectory() as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), docs["Adapter"]) as server,
    ):
        server.requests = []
        server.reached = threading.Event()
        server.release = threading.Event()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for k, path in [("before", args.compare), ("after", args.bin)]:
                if path:
                    runs[k] = measure(path, args.home, Path(tmp) / k, server)
        finally:
            server.release.set()
            server.shutdown()
            thread.join()
    if args.compare:
        for k in ("image_sha256", "requests"):
            assert runs["before"][k] == runs["after"][k], k
        key = "median_rss_while_waiting"
        runs["waiting_reduction_pct"] = round(
            100 * (1 - runs["after"][key] / runs["before"][key]), 2
        )
    print(json.dumps(runs, indent=2))


if __name__ == "__main__":
    main()
