"""Time the fallback line grouper with identical glyph boxes, including Python glue."""

import json
import os
import time
from pathlib import Path
from unittest.mock import patch

import numpy as np
import pymupdf
from babeldoc.format.pdf.document_il.il_version_1 import Box
from babeldoc.format.pdf.document_il.utils import extract_char
from pdf2zh_next.desktop.native_engine import _load, line_clusters
from sklearn.cluster import DBSCAN


def reference(points, eps):
    metric = "manhattan" if points.shape[1] == 2 else "euclidean"
    return DBSCAN(eps=eps, min_samples=1, metric=metric).fit(points).labels_


def run(pages, implementation):
    start = time.perf_counter()
    groups = []
    with patch.object(extract_char, "line_clusters", implementation):
        for glyphs in pages:
            lines = extract_char.process_page_chars_to_lines_internal(glyphs)
            groups.append([[id(char) for char in line.chars] for line in lines])
    return groups, time.perf_counter() - start


def main():
    assert _load() is not None
    pages = []
    root = Path(os.environ["PDFMATH_BENCH_ROOT"])
    for key in ("0209272", "0302270"):
        with pymupdf.open(root / "papers" / (key + ".pdf")) as doc:
            for page in doc:
                glyphs = []
                for span in page.get_texttrace():
                    for unicode_value, _, _, (x, top, right, bottom) in span["chars"]:
                        box = Box(
                            x, page.rect.height - bottom, right, page.rect.height - top
                        )
                        glyphs.append((box, chr(unicode_value), False))
                pages.append(glyphs)
    for impl in (line_clusters, reference):
        run(pages[:1], impl)
    samples = {"rust": [], "sklearn": []}
    expected = None
    for impl in (reference, line_clusters, line_clusters, reference):
        groups, elapsed = run(pages, impl)
        if expected is not None:
            assert groups == expected, "Changed glyph order or line membership"
        expected = groups
        samples["rust" if impl == line_clusters else "sklearn"].append(elapsed)
    print(
        json.dumps(
            {
                "pages": len(pages),
                "glyphs": sum(map(len, pages)),
                "lines": sum(map(len, groups)),
                "identical": True,
                "seconds": samples,
                "mean": {k: float(np.mean(v)) for k, v in samples.items()},
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
