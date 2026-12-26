"""Linux memory check for large manual CSV files, separate from PDF translation.

The current UI asks the native HTTP endpoint for a page. The original Python
UI called _read_glossary_rows and materialized the complete list. Compare those
specific operations on identical data, excluding Python response encoding.
The default test needs no third-party module. --compare-python needs the
original source dependencies in this interpreter.
"""

import argparse
import json
import os
import re
import selectors
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
from contextlib import chdir
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ROWS = 700_000
LIMIT = 33


def usage(pid):
    status = Path("/proc", str(pid), "status").read_text()
    return {
        name: int(n) * 1024
        for name, n in re.findall(r"^(VmHWM|VmRSS):\s+(\d+) kB", status, re.MULTILINE)
    }


def measurement(pid, before):
    after = usage(pid)
    return {
        "rss_before": before["VmRSS"],
        "rss_after": after["VmRSS"],
        "peak_before": before["VmHWM"],
        "peak_after": after["VmHWM"],
    }


def original(source):
    # Only the real legacy reader is called. No translation or external API.
    sys.path.insert(0, str(REPO / "source"))
    from pdf2zh_next.http_api import _read_glossary_rows

    pid = os.getpid()
    before = usage(pid)
    rows = _read_glossary_rows(source)
    assert len(rows) == ROWS and rows[-1]["source"] == "Source 699999"
    return measurement(pid, before)


def address(proc):
    with selectors.DefaultSelector() as wait:
        wait.register(proc.stdout, selectors.EVENT_READ)
        if not wait.select(timeout=60):
            raise TimeoutError("The test WebUI did not start")
    line = proc.stdout.readline().strip()
    url = re.search(r"http://127\.0\.0\.1:\d+/", line)
    if not url:
        raise RuntimeError(f"Unable to start local service ({line})")
    return url.group()


def check_stream(response):
    # These generated records use fixed-width ASCII values. Decode the legacy
    # array in small chunks to avoid retaining 700,000 objects in the client.
    def item(number):
        return {
            "source": f"Source {number:06}",
            "target": f"Target {number:06}",
            "file": "large.csv",
        }

    width = len(json.dumps(item(0), separators=(",", ":")))
    assert response.read(1) == b"["
    for start in range(0, ROWS, 1024):
        count = min(1024, ROWS - start)
        if start:
            assert response.read(1) == b","
        block = response.read(count * (width + 1) - 1)
        rows = json.loads(b"[" + block + b"]")
        assert len(rows) == count
        assert all(row == item(start + i) for i, row in enumerate(rows))
    assert response.read(2) == b"]"
    return ROWS * (width + 1) + 1


def native(binary, root, source, search, stream):
    cfg = root / "profile.toml"
    cfg.write_text(f"[translation]\nglossaries='{source.name}'\n", encoding="utf-8")
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().replace("-", "_").startswith("PDF2ZH_")
    }
    env["PDF2ZH_HOME"] = str(root / "native")
    proc = subprocess.Popen(
        [
            binary,
            "--gui",
            "--server-port",
            "0",
            "--disable-config-auto-save",
            "--config-file",
            cfg,
        ],
        cwd=root,
        env=env,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    try:
        base = address(proc)
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(base + "api/settings", timeout=30) as response:
            response.read()
        before = usage(proc.pid)
        for offset in (ROWS - LIMIT, 0):
            with opener.open(
                base + f"api/glossary?offset={offset}&limit={LIMIT}", timeout=180
            ) as response:
                reply = response.read(8193)
            assert len(reply) <= 8192
            page = json.loads(reply)
            assert page["total"] == ROWS and len(page["rows"]) == LIMIT
            assert page["rows"][0]["source"] == f"Source {offset:06}"
            assert page["rows"][-1]["target"] == f"Target {offset + LIMIT - 1:06}"
        report = dict(
            page_size=LIMIT, reply_bytes=len(reply), **measurement(proc.pid, before)
        )
        if search:
            before_search = usage(proc.pid)
            # Hits in the source, translation or filename. Offsets must be
            # applied after filtering. A regex-like query is a literal.
            cases = (
                ("sOurce 69", 10_000, 10_000 - LIMIT, ROWS - LIMIT),
                ("TaRget 3100", 100, 7, 310_007),
                ("LARGE.CsV", ROWS, 1, 1),
                (".*?", 0, 0, None),
            )
            for query, total, offset, first in cases:
                params = urllib.parse.urlencode(
                    {"q": query, "limit": LIMIT, "offset": offset}
                )
                with opener.open(
                    base + "api/glossary?" + params, timeout=180
                ) as response:
                    reply = response.read(8193)
                assert len(reply) <= 8192
                page = json.loads(reply)
                assert page["total"] == total
                assert len(page["rows"]) == min(LIMIT, total - offset)
                if first is not None:
                    assert page["rows"][0]["source"] == f"Source {first:06}"
            report["search"] = {
                "queries": len(cases),
                **measurement(proc.pid, before_search),
            }
        if stream:
            before_stream = usage(proc.pid)
            with opener.open(base + "api/glossary", timeout=300) as response:
                size = check_stream(response)
            report["legacy_stream"] = {
                "reply_bytes": size,
                **measurement(proc.pid, before_stream),
            }
        return report
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    parser.add_argument("--compare-python", action="store_true")
    parser.add_argument(
        "--search", action="store_true", help="Also measure four filtered queries"
    )
    parser.add_argument(
        "--stream", action="store_true", help="Check the complete legacy array"
    )
    args = parser.parse_args()
    if not Path("/proc/self/status").exists():
        parser.error("This measurement requires Linux /proc")
    binary = args.bin.resolve(strict=True)
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        source = root / "large.csv"
        with source.open("w", encoding="utf-8", newline="") as out:
            for i in range(ROWS):
                out.write(f"Source {i:06},Target {i:06}\n")
        report = {"rows": ROWS, "csv_bytes": source.stat().st_size}
        report["native_pages"] = native(binary, root, source, args.search, args.stream)
        if args.compare_python:
            os.environ["HOME"] = str(root)
            with chdir(root):
                report["python_full_list"] = original(source)
        print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
