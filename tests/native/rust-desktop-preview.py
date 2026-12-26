"""Measure a real desktop upload and page preview through the private HTTP API.

The transport streams a 32-page, 96 MiB image-heavy fixture. The operating
system reports the controller high-water mark. A separate sampler includes
the short-lived preview children. Neither includes the test driver or window.
"""

import argparse
import contextlib
import hashlib
import http.client
import json
import runpy
import secrets
import sys
import tempfile
import threading
from functools import partial
from pathlib import Path
from urllib.parse import quote

import psutil
import pymupdf

HERE = Path(__file__).resolve().parent
history = runpy.run_path(str(HERE / "rust-web-history.py"))
large = runpy.run_path(str(HERE / "rust-large-pdf.py"))
PAGES = 32


def upload(src, port, token):
    # Include the source path and exact content length like the Windows host.
    boundary = secrets.token_hex(16)
    first = (
        f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="paper.pdf"\r\n'
        "Content-Type: application/pdf\r\n\r\n"
    ).encode()
    last = (
        f'\r\n--{boundary}\r\nContent-Disposition: form-data; name="source_path"\r\n\r\n'
        f"{src}\r\n--{boundary}--\r\n"
    ).encode()
    size = src.stat().st_size
    h = hashlib.sha256()
    with contextlib.closing(
        http.client.HTTPConnection("127.0.0.1", port, timeout=420)
    ) as c:
        c.putrequest("POST", "/api/files")
        c.putheader("Authorization", "Bearer " + token)
        c.putheader("Content-Type", "multipart/form-data; boundary=" + boundary)
        c.putheader("Content-Length", str(size + len(first) + len(last)))
        c.endheaders(first)
        with src.open("rb") as stream:
            while block := stream.read(128 * 1024):
                h.update(block)
                c.send(block)
        c.send(last)
        response = c.getresponse()
        assert response.status == 200, (response.status, response.reason)
        data = json.load(response)
        assert data["sha256"] == h.hexdigest() and data["size_bytes"] == size
        assert data["page_count"] == PAGES and data["filename"] == "paper.pdf"
        return quote(data["file_id"], safe="")


def preview(port, token, ident, number):
    with contextlib.closing(
        http.client.HTTPConnection("127.0.0.1", port, timeout=420)
    ) as c:
        c.request(
            "GET",
            f"/api/files/{ident}/preview?page={number}&width=512",
            headers={"Authorization": "Bearer " + token},
        )
        response = c.getresponse()
        assert response.status == 200, (number, response.status)
        assert int(response.getheader("X-Page-Count")) == PAGES
        assert int(response.getheader("X-Page-Index")) == number
        data = response.read()
    assert data.startswith(b"\x89PNG")
    pix = pymupdf.Pixmap(data)
    assert (pix.width, pix.height) == (512, 720), (pix.width, pix.height)
    # Pixel centres of the coloured tiles, away from interpolation boundaries.
    for col, row in [(0, 0), (12, 6), (30, 29)]:
        x, y = int(56 + 400 * (col + 0.5) / 32), int(188 + 400 * (row + 0.5) / 32)
        target = (col + number - 1, row * 3 + number - 1, col + row)
        actual = pix.pixel(x, y)[:3]
        assert all(abs(a - b) <= 1 for a, b in zip(target, actual, strict=True)), (
            number,
            target,
            actual,
        )
    return hashlib.sha256(data).digest()


def probe(src, pid, port, token):
    parent = psutil.Process(pid)
    done = threading.Event()
    peak = 0
    samples = 0

    def monitor():
        nonlocal peak, samples
        while not done.is_set():
            with contextlib.suppress(psutil.NoSuchProcess):
                children = parent.children(recursive=True)
                value = parent.memory_info().rss + sum(
                    p.memory_info().rss for p in children
                )
                if children:
                    samples += 1
                peak = max(peak, value)
            done.wait(0.025)

    thread = threading.Thread(target=monitor)
    thread.start()
    try:
        start = history["memory"](pid)["VmRSS"]
        ident = upload(src, port, token)
        uploaded = history["memory"](pid)["VmHWM"]
        first = preview(port, token, ident, 1)
        last = preview(port, token, ident, PAGES)
        assert first != last
        assert preview(port, token, ident, 1) == first
    finally:
        done.set()
        thread.join()
    assert samples > 0, "No child sampled. Run on a system with /proc and psutil."
    return {
        "startup_bytes": start,
        "controller_after_import_hwm": uploaded,
        "controller_after_preview_hwm": history["memory"](pid)["VmHWM"],
        "sampled_tree_peak": peak,
        "observations_with_children": samples,
    }


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--bin", required=True, type=Path)
    cli.add_argument("--legacy-root", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    args = cli.parse_args()
    if not sys.platform.startswith("linux"):
        cli.error("Linux /proc required")
    with tempfile.TemporaryDirectory(prefix="pdfmath-preview-") as tmp:
        src = Path(tmp).resolve() / "paper.pdf"
        large["create"](src, PAGES)
        check = partial(probe, src)
        result = {"input_bytes": src.stat().st_size, "pages": PAGES}
        for kind, command, ref in [
            (
                "python",
                [sys.executable, "-B", "-u", "-m", "pdf2zh_next.desktop.server"],
                args.legacy_root.resolve(),
            ),
            ("rust", [args.bin.resolve(), "serve"], None),
        ]:
            result[kind] = history["measure"](
                command, history["legacy_state"](0), 0, ref, probe=check
            )
            print(kind, result[kind], flush=True)
    with args.out.open("x", encoding="utf-8") as f:
        json.dump(result, f, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main()
