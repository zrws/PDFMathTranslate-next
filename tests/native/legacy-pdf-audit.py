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
OPERATORS = re.compile(
    r"(?<![a-zA-Z])(?:det|lim|max|min|sin|cos|tan|log|exp|gcd|sgn|mod)(?![a-zA-Z])"
)


def roman_operators(page):
    # Text spans keep the font boundary between e.g. upright det and an
    # italic M. Include as diagnostics only: line breaks and prose such as
    # "max- imal" can also produce isolated three-letter runs.
    return collections.Counter(
        name
        for block in page.get_text("dict", flags=0)["blocks"]
        for line in block.get("lines", [])
        for span in line["spans"]
        if span["font"].split("+")[-1].startswith("CMR")
        for name in OPERATORS.findall(span["text"])
    )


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


def bold_norms(page):
    """Count only math-font bars around a bold TeX k, excluding prose in CMBX."""
    glyphs = [
        (span["font"].split("+")[-1], c[0])
        for span in page.get_texttrace()
        for c in span["chars"]
        if c[0] != 32
    ]
    return sum(
        mid == ("CMBX7", ord("k")) and left == right == ("CMSY7", ord("|"))
        for left, mid, right in zip(glyphs, glyphs[1:], glyphs[2:], strict=False)
    )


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
            operators = [
                (roman_operators(s), roman_operators(d))
                for s, d in zip(src, dst, strict=True)
            ]
            norms = (
                [(bold_norms(s), bold_norms(d)) for s, d in zip(src, dst, strict=True)]
                if key == "0302270"
                else []
            )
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
                    "roman": {
                        "source": dict(
                            sum((a for a, _ in operators), collections.Counter())
                        ),
                        "translated": dict(
                            sum((b for _, b in operators), collections.Counter())
                        ),
                        "differences": [
                            {"page": i, "missing": dict(a - b), "extra": dict(b - a)}
                            for i, (a, b) in enumerate(operators, 1)
                            if a != b
                        ],
                    },
                    "bold_norms": {
                        "source": sum(a for a, _ in norms),
                        "translated": sum(b for _, b in norms),
                        "mismatched_pages": [
                            i for i, (a, b) in enumerate(norms, 1) if a != b
                        ],
                    },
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
    cli.add_argument(
        "--check-operators",
        action="store_true",
        help="Require the same Roman math operators per page in these pinned papers.",
    )
    args = cli.parse_args()
    rows = audit(args.originals, args.translated)
    print(json.dumps(rows, indent=2))
    if args.check_operators:
        # The one match on p.14 of 9902004 is the split prose word
        # 'max- imal', not a maximum. This exception is bound to the input SHA.
        for row in rows:
            for diff in row["roman"]["differences"]:
                if row["id"] == "9902004" and diff == {
                    "page": 14,
                    "missing": {"max": 1},
                    "extra": {},
                }:
                    continue
                raise SystemExit(
                    f"Roman operator mismatch in {row['id']} on page {diff['page']}"
                )
    if args.strict and any(
        row["missing"]
        or row["extra"]
        or row["bold_norms"]["mismatched_pages"]
        or row["pages"] != row["cjk_pages"]
        or any(crop["pixels"] for crop in row["pixel_differences"])
        for row in rows
    ):
        raise SystemExit(1)
