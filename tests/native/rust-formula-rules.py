"""Verify thin rules and mixed-font math independently of translation text.

Use the same original papers and output folders as dual-engine-audit.py.
With --preview, check the packaged renderer as well as PyMuPDF, including
one-pixel stencils which otherwise disappear at some display scales.
"""

import argparse
import collections
import hashlib
import io
import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path

import numpy as np
import pymupdf as pdf
from PIL import Image

audit = runpy.run_path(str(Path(__file__).with_name("dual-engine-audit.py")))
EXPECTED = {"0209272": 128, "0302270": 76, "9902004": 345}

# Source origin windows, in points from the upper left. Unlike an inventory
# of math fonts this includes Roman digits, bold variables and parentheses.
# Compare the actual font and relative position of each printed character.
CLUSTERS = {
    ("0209272", 3): [((453, 520, 506, 523), "0≤R<n")],
    ("0302270", 6): [
        ((445, 132, 480, 144), "A(A+C)+"),
        ((126, 147, 173, 158), "B(A+C)(1−q)"),
        ((199, 147, 246, 158), "−B(A+C)(1−q)"),
        ((370, 151, 400, 154), "q→1"),
    ],
    ("0302270", 10): [((377, 595, 411, 598), "|k|≥0")],
    # CMEX summation glyphs have no Unicode on these pages. The glyph
    # ID below is essential for distinguishing them from other operators.
    ("0302270", 11): [
        # This power occurs twice. The intact display near the top of the
        # page cannot also stand in for the inline copy in a later sentence.
        ((257, 215, 334, 228), "q−(|k|2)+r\ufffdri=1(ki2)"),
        ((124, 459, 172, 480), "\ufffdi≤l<jml"),
        ((311, 460, 393, 474), "q−(|k|2)+r\ufffdri=1(ki2)"),
    ],
    ("0302270", 12): [
        ((377, 529, 400, 533), "r>1"),
        ((184, 541, 264, 545), "max(|az|,|b|)≥1"),
        ((289, 548, 412, 560), "|az|r<|q|(r2)<|qr(r−1)b−r|"),
        ((233, 562, 348, 574), "|az|<|q|r−12<|qr−1b−1|"),
        ((125, 581, 201, 585), "max(|az|,|b|)≥1"),
        ((225, 581, 251, 585), "r≥1"),
    ],
    ("9902004", 12): [
        ((184, 121, 246, 126), "detMn(a,b)"),
        ((425, 121, 490, 127), "detMn−1(.)"),
        ((68, 131, 130, 140), "detMn−2(.)"),
    ],
    ("9902004", 59): [((68, 112, 144, 130), "\ufffdn≥0Λn(B)tn")],
}


def glyphs(page, start):
    for span in page.get_texttrace():
        font = span["font"].split("+")[-1]
        for code, gid, (x, y), _ in span["chars"]:
            if x >= start and not chr(code).isspace():
                yield (font, chr(code), gid), x - start, y, span["size"]


def placement(group, locations):
    # Match the least frequent symbol first. Text objects may be reordered
    # when a private Form is produced, so paint order is immaterial here.
    k, x, y, size = min(group, key=lambda g: len(locations[g[0]]))
    for u, v, new_size in locations[k]:
        scale = new_size / size
        if not 0.3 <= scale <= 1.5:
            continue
        if all(
            any(
                abs(t - scale * s) < 0.15
                and abs(a - u - scale * (px - x)) < 0.15
                and abs(b - v - scale * (py - y)) < 0.15
                for a, b, t in locations[name]
            )
            for name, px, py, s in group
        ):
            yield (scale, u - x * scale, v - y * scale)


def check_clusters(page, spread, cases, faults):
    locations = collections.defaultdict(list)
    for key, x, y, size in glyphs(spread, page.rect.width):
        locations[key].append((x, y, size))
    original = list(glyphs(page, 0))
    used = set()
    for bounds, expected in cases:
        group = [g for g in original if (g[1], g[2]) in pdf.Rect(bounds)]
        actual = "".join(g[0][1] for g in group)
        if actual != expected:
            raise ValueError(
                f"source window changed {page.number + 1} {bounds} {actual!r}"
            )
        for scale, dx, dy in placement(group, locations):
            # A repeated formula on the same page requires its own location.
            anchor = (
                expected,
                round(dx + group[0][1] * scale),
                round(dy + group[0][2] * scale),
            )
            if anchor not in used:
                used.add(anchor)
                break
        else:
            faults.append(["mixed-formula", page.number + 1, bounds])


def mask_bars(page, start):
    return [
        pdf.Rect(r)
        for kind, r in page.get_bboxlog()
        if kind == "fill-imgmask"
        and r[0] >= start
        and r[2] - r[0] > 3
        and 0 < r[3] - r[1] < 1
    ]


def drawn_bars(page, start):
    return [
        f["rect"]
        for f in page.get_drawings()
        if f["type"] == "f"
        and f["rect"].x0 >= start
        and f["rect"].width > 1
        and 0 < f["rect"].height < 1.5
        and f["items"][0][0] == "re"
    ]


def preview(binary, path, number, count, width, home):
    data = subprocess.check_output(
        [binary, "preview", path, str(number), str(width)],
        env=dict(os.environ, PDF2ZH_HOME=home),
        timeout=360,
    )
    header, png = data.split(b"\n", 1)
    assert json.loads(header) == {"page_count": count, "page_index": number}
    with Image.open(io.BytesIO(png)) as img:
        assert img.width == width
        return np.array(img.convert("L"))


def coverage(pixels, zoom, rect, x=0, y=0):
    # Allow for pixel rounding, not an arbitrary nearby horizontal line.
    middle = (rect.y0 + rect.y1) * zoom / 2 - y
    lo = max(0, round(middle) - 1)
    hi = round(middle) + 1
    begin = round(rect.x0 * zoom) - x
    end = round(rect.x1 * zoom) - x
    row = pixels[lo:hi, begin:end]
    return float((row.min(axis=0) < 224).mean()) if row.size else 0


def visible(page, bars, native, label, faults):
    if not bars:
        return
    # Rasterize small clips without allocating a supersampled full spread.
    display = page.get_displaylist()
    for rect in bars:
        clip = rect + (-1, -1, 1, 1)
        pix = display.get_pixmap(
            matrix=pdf.Matrix(4, 4), colorspace=pdf.csGRAY, clip=clip
        )
        samples = np.frombuffer(pix.samples_mv, np.uint8).reshape(pix.height, pix.width)
        for backend, value in [
            ("pdf", coverage(samples, 4, rect, pix.x, pix.y)),
            (
                "preview",
                coverage(native, native.shape[1] / page.rect.width, rect)
                if native is not None
                else 1,
            ),
        ]:
            if value < 0.75:
                faults.append(
                    [
                        backend,
                        label,
                        page.number + 1,
                        [round(x, 2) for x in rect],
                        round(value, 3),
                    ]
                )


def examine(src, target, binary, home):
    faults = []
    counts = collections.Counter()
    with pdf.open(src) as original, pdf.open(target) as dual:
        for number, (page, spread) in enumerate(zip(original, dual, strict=True), 1):
            cases = CLUSTERS.get((src.stem, number))
            if cases:
                check_clusters(page, spread, cases, faults)
                counts["mixed_formulas"] += len(cases)
            w = page.rect.width
            assert abs(spread.rect.width - 2 * w) < 0.01
            source = mask_bars(page, 0)
            right = mask_bars(spread, w)
            if not source and not right:
                continue
            counts["pages_with_rules"] += 1
            counts["source"] += len(source)
            fixed, shifted = [], []
            for r in source:
                expected = r + (w, 0, w, 0)
                for s in right:
                    if max(abs(a - b) for a, b in zip(s, expected)) < 0.15:
                        fixed.append(s)
                        right.remove(s)
                        break
                else:
                    shifted.append(r)
            if right:
                faults.append(["unexpected-mask", number, len(right)])
            counts["unchanged"] += len(fixed)
            paths = drawn_bars(spread, w) if shifted else []
            for r in shifted:
                # Moved inline formulas contain vector redraws. Only allow a
                # uniform change of scale, not an arbitrary mark of equal area.
                for s in paths:
                    scale = s.width / r.width
                    if 0.3 <= scale <= 1.5 and abs(s.height - r.height * scale) < 0.03:
                        fixed.append(s)
                        counts["redrawn"] += 1
                        paths.remove(s)
                        break
                else:
                    faults.append(["missing-rule", number, list(r)])
            for obj, bars, path, width, label in (
                (page, source, src, 1200, "source"),
                (spread, fixed, target, 1600, "translation"),
            ):
                png = (
                    preview(binary, path, number, len(dual), width, home)
                    if binary
                    else None
                )
                visible(obj, bars, png, label, faults)
    assert counts["source"] == EXPECTED[src.stem], counts
    return {**counts, "native_preview": bool(binary), "issues": faults}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("papers", type=Path)
    parser.add_argument("outputs", type=Path)
    parser.add_argument("--preview", type=Path)
    parser.add_argument("--paper", choices=EXPECTED, action="append")
    options = parser.parse_args()
    results = {}
    with tempfile.TemporaryDirectory() as home:
        for key in options.paper or EXPECTED:
            source = options.papers / (key + ".pdf")
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            assert digest == audit["reference"]["CASES"][key][0]
            target = audit["find_result"](options.outputs, source, digest, "rust")
            results[key] = examine(source, target, options.preview, home)
    print(json.dumps(results, indent=2))
    if any(item["issues"] for item in results.values()):
        raise SystemExit(1)
