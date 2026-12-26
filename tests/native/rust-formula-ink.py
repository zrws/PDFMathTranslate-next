"""Check the actual pixels shared by Chinese typesetting and the other ink.

For Rust side-by-side Chinese translations of the three TeX test documents.
The independent PyMuPDF renderer and NumPy are the only dependencies.
This check isolates Form XObjects in memory and never saves a modified PDF.
It intentionally fails for unsupported PDF structures, e.g. a flat spread.
"""

import argparse
import json
import re
from pathlib import Path

import numpy as np
import pymupdf as pdf


def split(page):
    """Identify the original strokes, the new text, and reinserted formulas."""
    forms = page.get_xobjects()
    roots = [xref for xref, _, owner, _ in forms if owner == 0]
    if len(roots) != 2 or page.rect.width < page.rect.height:
        raise ValueError("need a side-by-side output with the translation on the right")
    right = roots[-1]
    translations = {
        owner
        for _, _, _, font, _, _, owner in page.get_fonts(full=True)
        if "SourceHan" in font
    }
    paints = [
        name
        for xref, name, owner, _ in forms
        if owner == right and xref in translations
    ]
    if len(paints) != 1:
        raise ValueError("cannot isolate a single translated text form")
    body = page.parent.xref_stream(right)
    pattern = rb"q [^\r\n]*/" + re.escape(paints[0].encode()) + rb" Do Q\r?\n"
    parts = re.findall(pattern, body)
    if len(parts) != 1:
        raise ValueError("cannot identify the translated text invocation")
    return right, body, parts[0], re.sub(pattern, b"", body)


def examine(page, scale):
    # Bounding boxes include ascenders, descenders and spaces. To avoid
    # mistaking a close baseline for a collision, require a non-white stroke
    # in *both* independent renders at the exact same output pixel.
    doc = page.parent
    right, original, translated, other = split(page)
    clip = page.rect
    clip.x0 += clip.width / 2

    def mask(stream):
        doc.update_stream(right, stream)
        pix = page.get_pixmap(
            matrix=pdf.Matrix(scale, scale),
            colorspace=pdf.csGRAY,
            clip=clip,
            annots=False,
        )
        pixels = np.frombuffer(pix.samples_mv, dtype=np.uint8)
        return pixels.reshape(pix.height, pix.width) < 157

    try:
        text = mask(translated)
        ink = mask(other)
    finally:
        doc.update_stream(right, original)
    if not text.any() or not ink.any():
        raise ValueError("one of the two layers is empty")
    y, x = np.nonzero(text & ink)
    if not len(x):
        return None
    return {
        "page": page.number + 1,
        "pixels": len(x),
        "bounds_pt": [
            round(float(v) / scale, 2)
            for v in (x.min(), y.min(), x.max() + 1, y.max() + 1)
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path, nargs="+")
    parser.add_argument("--scale", type=int, choices=(2, 3, 4), default=3)
    parser.add_argument(
        "--pages", help="inspect only these one-based pages (e.g. 2,11)"
    )
    args = parser.parse_args()
    result = []
    failed = False
    for path in args.pdf:
        with pdf.open(path) as doc:
            selected = (
                sorted({int(v) for v in args.pages.split(",")})
                if args.pages
                else range(1, len(doc) + 1)
            )
            if not selected or min(selected) < 1 or max(selected) > len(doc):
                parser.error("empty or invalid selection")
            issues = []
            for number in selected:
                try:
                    conflict = examine(doc[number - 1], args.scale)
                except ValueError as exc:
                    conflict = {"page": number, "error": str(exc)}
                if conflict:
                    issues.append(conflict)
            result.append(
                {
                    "document": path.parent.name + "/" + path.name,
                    "pages": len(doc),
                    "selected": len(selected),
                    "dpi": 72 * args.scale,
                    "issues": issues,
                }
            )
            failed |= bool(issues)
    print(json.dumps(result, indent=2))
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
