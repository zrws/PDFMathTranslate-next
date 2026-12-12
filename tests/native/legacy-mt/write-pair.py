"""Alternate old/new PDF subprocesses on identical input. Run with staged Python."""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def child(src, folder, mode):
    import multiprocessing as mp

    from pdf2zh_next.desktop.pdf_operations import (
        save_pdf_clean_process,
        subset_fonts_process,
    )

    compact = folder / "compact.pdf"
    out = folder / "clean.pdf"
    for function, args in [
        (subset_fonts_process, (src, compact)),
        (save_pdf_clean_process, (compact, out)),
    ]:
        p = mp.get_context("spawn").Process(target=function, args=args)
        p.start()
        deadline = time.monotonic() + 120
        while p.is_alive():
            if time.monotonic() >= deadline:
                p.terminate()
                p.join(5)
                raise TimeoutError("PDF worker")
            if mode == "old":
                time.sleep(0.5)
            else:
                p.join(0.5)
        assert p.exitcode == 0 and args[-1].stat().st_size
        p.close()


def main():
    import hashlib

    import pymupdf

    root = Path(os.environ["PDFMATH_BENCH_ROOT"])
    src = next((root / "outputs" / "next").glob("0209272*.pdf"))
    paths = {"old": sys.argv[1], "new": sys.argv[2]}
    rows = {"old": [], "new": []}
    digests = set()
    for mode in ("old", "new", "new", "old"):
        with tempfile.TemporaryDirectory() as td:
            env = dict(os.environ, PYTHONPATH=paths[mode])
            t = time.perf_counter()
            subprocess.run(
                [sys.executable, "-B", __file__, "worker", src, td, mode],
                env=env,
                check=True,
            )
            rows[mode].append(time.perf_counter() - t)
            digest = hashlib.sha256()
            with pymupdf.open(Path(td) / "clean.pdf") as doc:
                assert len(doc) == 9
                for page in doc:
                    digest.update(page.get_pixmap(colorspace=pymupdf.csGRAY).samples)
            digests.add(digest.hexdigest())
    assert len(digests) == 1
    print(json.dumps({"seconds": rows, "pages": 9, "render_digest": digests.pop()}))


if __name__ == "__main__":
    if sys.argv[1] == "worker":
        child(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4])
    else:
        main()
