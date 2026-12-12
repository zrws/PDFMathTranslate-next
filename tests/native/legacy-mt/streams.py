"""Differential test of decoded stream operations, including inline image bytes."""

import json
import os
import time
from pathlib import Path

import pymupdf
from babeldoc.format.pdf.new_parser.tokenizer import (
    ContentStreamTokenizer,
    tokenize_operations,
)
from pdf2zh_next.desktop import native_engine as native
from pdf2zh_next.desktop.native_pdf import content_operations, parsing


def main():
    core = native.Core(native._load())
    assert core.dll
    sample = b"BT /F#31 12 Tf [(.\\170\\\r\n(nested)) -.25 <4f 3> [1 +5]]TJ ET"
    assert content_operations(sample) is None
    with parsing(core):
        assert (
            tokenize_operations(sample)
            == ContentStreamTokenizer(sample).iter_operations()
        )
        with parsing(None):
            assert content_operations(sample) is None
        for data in (
            b"/Mc << /Tag /Name >> BDC",
            b"Q Tf25",
            b"q BI /F /Fl ID abc EI Q",
        ):
            assert content_operations(data) is None
        assert content_operations(b"((abc)") is None
        assert content_operations(b"q " * 262145) is None
        assert content_operations(b"[" * 33 + b"]" * 33 + b"TJ") is None
        assert content_operations(sample)
    assert content_operations(sample) is None
    core = native.Core(core.dll)
    total = {"python_s": 0.0, "rust_bridge_s": 0.0, "inline_images": 0}
    with parsing(core):
        for key in ("0209272", "0302270", "9902004"):
            path = Path(os.environ["PDFMATH_BENCH_ROOT"]) / "papers" / (key + ".pdf")
            with pymupdf.open(path) as doc:
                for page in doc:
                    data = page.read_contents()
                    start = time.perf_counter()
                    expected = ContentStreamTokenizer(data).iter_operations()
                    total["python_s"] += time.perf_counter() - start
                    start = time.perf_counter()
                    actual = content_operations(data)
                    total["rust_bridge_s"] += time.perf_counter() - start
                    assert actual == expected, (key, page.number + 1)
                    total["inline_images"] += sum(
                        op.operator == "INLINE_IMAGE" for op in actual
                    )
    assert core.streams == 90 and core.fallback_streams == 0
    print(
        json.dumps(
            dict(total, streams=core.streams, operations=core.operations), indent=2
        )
    )


if __name__ == "__main__":
    main()
