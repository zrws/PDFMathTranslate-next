"""Audit math-font inventories per page and fixed display crops on the three arXiv PDFs.

Run with a staged Python and its site-packages. Each folder contains one PDF
per arXiv id, prefixed 9902004, 0209272 or 0302270. No text or images are logged.
"""

import argparse
import collections
import hashlib
import json
import re
from pathlib import Path

import numpy as np
import pymupdf

CASES = {
    "9902004": (
        "d185dc9aa4c264170246938a291bac726198c217289c2e2e63b386554c4b62d0",
        [
            (26, (65, 155, 515, 243)),
            (26, (98, 395, 480, 485)),
        ],
    ),
    "0209272": (
        "7a154b426f81e07a83e11a08a0c77a8827b1d487815c4344f658aa3ec6217d1e",
        [
            (7, (67, 123, 520, 248)),
        ],
    ),
    "0302270": (
        "11433cc26cc435459677a7fe946624e4c40b8c5ee8ee1ec6de7ac73be8ef271c",
        [
            (8, (115, 251, 500, 338)),
        ],
    ),
}
FONTS = re.compile(r"^(?:CM(?:MI|EX|SY)|MS[AB]M|EUFM|MATH)", re.IGNORECASE)


def inventory(page):
    glyphs = collections.Counter()
    for span in page.get_texttrace():
        font = span["font"].split("+")[-1]
        if FONTS.match(font):
            glyphs.update((font, c[0], c[1]) for c in span["chars"] if c[0] != 32)
    return glyphs


def pixels(page, rect):
    pix = page.get_pixmap(
        matrix=pymupdf.Matrix(3, 3), clip=rect, colorspace=pymupdf.csGRAY
    )
    return np.frombuffer(pix.samples, np.uint8).reshape(pix.height, pix.width)


def audit(raw, result):
    rows = []
    for key, (digest, crops) in CASES.items():
        source = raw / (key + ".pdf")
        (target,) = result.glob(key + "*.pdf")
        if hashlib.sha256(source.read_bytes()).hexdigest() != digest:
            raise ValueError("different arXiv PDF " + key)
        with pymupdf.open(source) as src, pymupdf.open(target) as dst:
            if len(src) != len(dst) or any(
                s.rect != d.rect for s, d in zip(src, dst, strict=True)
            ):
                raise ValueError("page count or dimensions changed " + key)
            counts = [
                (inventory(s), inventory(d)) for s, d in zip(src, dst, strict=True)
            ]
            rows.append(
                {
                    "id": key,
                    "pages": len(src),
                    "sha256": digest,
                    "cjk_pages": sum(
                        bool(re.search(r"[\u4e00-\u9fff]", p.get_text())) for p in dst
                    ),
                    "source_math": sum(a.total() for a, _ in counts),
                    "missing": sum((a - b).total() for a, b in counts),
                    "extra": sum((b - a).total() for a, b in counts),
                    "pixel_differences": [
                        {
                            "page": n,
                            "rect": r,
                            "pixels": int(
                                np.count_nonzero(
                                    pixels(src[n - 1], r) != pixels(dst[n - 1], r)
                                )
                            ),
                        }
                        for n, r in crops
                    ],
                }
            )
    return rows


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("originals", type=Path)
    cli.add_argument("translated", type=Path)
    cli.add_argument("--strict", action="store_true")
    args = cli.parse_args()
    rows = audit(args.originals, args.translated)
    print(json.dumps(rows, indent=2))
    if args.strict and any(
        row["missing"]
        or row["extra"]
        or row["pages"] != row["cjk_pages"]
        or any(crop["pixels"] for crop in row["pixel_differences"])
        for row in rows
    ):
        raise SystemExit(1)
