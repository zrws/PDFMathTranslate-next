"""Check copy/search independently of PDF clipping and page rasterization.

Run with the paper and measurement directories used by dual-engine-audit.py.
Poppler's pdftotext and PyMuPDF must both be available. The output records
counts and page numbers, never the extracted paper text.
"""

import argparse
import collections
import contextlib
import hashlib
import json
import runpy
import subprocess
import unicodedata
from pathlib import Path

import pymupdf

tools = runpy.run_path(str(Path(__file__).with_name("dual-engine-audit.py")))
cases = tools["reference"]["CASES"]
math_font = tools["reference"]["FONTS"]


def raw_math(page):
    # Every instruction of the PDF painter, including clipped glyphs. In the
    # test papers the same original TeX types should be painted exactly twice
    # in a bilingual spread, once in each half. Ignore font subset prefixes,
    # scale and positions because only the left half has fixed coordinates.
    counts = collections.Counter()
    for span in page.get_texttrace():
        name = span["font"].split("+")[-1]
        if math_font.match(name):
            counts.update((name, c[0]) for c in span["chars"] if c[0] != 32)
    return counts


def copied_math(path, right):
    # All three reference documents use US Letter pages. -raw observes
    # the horizontal crop, whereas Poppler -bbox may ignore it.
    width = 612
    args = ["pdftotext", "-raw", "-enc", "UTF-8", "-r", "72"]
    args.extend(
        ["-x", str(width if right else 0), "-y", "0", "-W", str(width), "-H", "792"]
    )
    data = subprocess.check_output([*args, path, "-"]).decode()
    pages = data.split("\f")
    if not pages[-1].strip():
        pages.pop()
    # Use math symbols and Greek letters that occur on the source page.
    # Names introduced by a translator, e.g. currency or full-width marks,
    # do not count as duplicated source glyphs.
    return [
        collections.Counter(
            ch
            for ch in text
            if unicodedata.category(ch) == "Sm" or "\u0391" <= ch <= "\u03f5"
        )
        for text in pages
    ]


def changed_pixels(a, b):
    """Quantify all differences, including antialiasing at the clip edges."""
    import numpy as np

    assert (a.width, a.height, a.n) == (b.width, b.height, b.n)
    shape = (a.height, a.width, a.n)
    old = np.frombuffer(a.samples_mv, dtype=np.uint8).reshape(shape)
    new = np.frombuffer(b.samples_mv, dtype=np.uint8).reshape(shape)
    count = brighter = darker = peak_delta = 0
    x0, y0, x1, y1 = a.width, a.height, -1, -1
    # Don't allocate a signed, full-spread copy just to compare a few points.
    for y in range(0, a.height, 64):
        diff = np.subtract(new[y : y + 64], old[y : y + 64], dtype=np.int16)
        ys, xs = np.nonzero(np.any(diff != 0, axis=2))
        if not xs.size:
            continue
        count += int(xs.size)
        brighter += int(np.any(diff > 0, axis=2).sum())
        darker += int(np.any(diff < 0, axis=2).sum())
        peak_delta = max(peak_delta, int(np.abs(diff).max()))
        x0, y0 = min(x0, int(xs.min())), min(y0, y + int(ys.min()))
        x1, y1 = max(x1, int(xs.max())), max(y1, y + int(ys.max()))
    return {
        "pixels": count,
        "brighter": brighter,
        "darker": darker,
        "max_channel_delta": peak_delta,
        "bbox_px": [x0, y0, x1 + 1, y1 + 1],
    }


def compare(source, target, prior, dpi):
    stats = {
        "pages": 0,
        "source_math": 0,
        "paint_missing": 0,
        "paint_extra": 0,
        "paint_changed": [],
        "copied_symbols": 0,
        "copy_missing": 0,
        "copy_extra": 0,
        "copy_changed": [],
    }
    left, right = copied_math(source, False), copied_math(target, True)
    with contextlib.ExitStack() as stack:
        original = stack.enter_context(pymupdf.open(source))
        dual = stack.enter_context(pymupdf.open(target))
        assert len(original) == len(dual) == len(left) == len(right)
        stats["pages"] = len(original)
        if prior:
            previous = stack.enter_context(pymupdf.open(prior))
            assert len(previous) == len(original)
            stats["raster_changed"] = {n: [] for n in dpi}
            stats["differences"] = {n: {} for n in dpi}
        for index, base in enumerate(original):
            page = dual[index]
            assert base.rect == pymupdf.Rect(0, 0, 612, 792)
            assert page.rect == pymupdf.Rect(0, 0, 1224, 792)
            before = raw_math(base)
            after = raw_math(page)
            expected = before + before
            stats["source_math"] += before.total()
            if expected != after:
                stats["paint_changed"].append(index + 1)
                stats["paint_extra"] += (after - expected).total()
                stats["paint_missing"] += (expected - after).total()
            baseline, read = left[index], right[index]
            read = collections.Counter({ch: read[ch] for ch in baseline})
            stats["copied_symbols"] += baseline.total()
            if baseline != read:
                stats["copy_changed"].append(index + 1)
                stats["copy_extra"] += (read - baseline).total()
                stats["copy_missing"] += (baseline - read).total()
            if source.stem == "0209272" and index == 1:
                stats["page_2_probe"] = {ch: [baseline[ch], read[ch]] for ch in "ψ≤−"}
            if prior:
                for n in dpi:
                    a = previous[index].get_pixmap(dpi=n)
                    b = page.get_pixmap(dpi=n)
                    if a.samples_mv != b.samples_mv:
                        stats["raster_changed"][n].append(index + 1)
                        stats["differences"][n][index + 1] = changed_pixels(a, b)
    return stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("papers", type=Path)
    parser.add_argument("outputs", type=Path)
    parser.add_argument("--worker", choices=["rust", "python"])
    parser.add_argument("--papers-only", nargs="+", choices=cases)
    parser.add_argument(
        "--compare",
        type=Path,
        help="Same deterministic translations with an earlier renderer (requires NumPy)",
    )
    parser.add_argument("--dpi", type=int, nargs="+", default=[72, 144])
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = {}
    for key in args.papers_only or cases:
        digest, _ = cases[key]
        source = args.papers / (key + ".pdf")
        assert hashlib.sha256(source.read_bytes()).hexdigest() == digest
        target = tools["find_result"](args.outputs, source, digest, args.worker)
        prior = (
            tools["find_result"](args.compare, source, digest, args.worker)
            if args.compare
            else None
        )
        result[key] = compare(source, target, prior, args.dpi)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    if args.check and any(
        r["paint_changed"]
        or r["copy_changed"]
        or any(r.get("raster_changed", {}).values())
        for r in result.values()
    ):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
