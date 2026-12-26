"""Inspect compact inline formula clipping in an existing Rust mono/dual PDF.

Requires PyMuPDF and Pillow. No translation, network access or PDF rewrite.
For 0302270.pdf translated in full use --minimum 200. A formula can still be
present in extracted text even when its ink is cut off by a placement clip.
"""

import argparse
import json
import re
from pathlib import Path

import pymupdf as pdf
from PIL import Image

# Grafter::stamp_page emits an axis-aligned clip and scale around a Form.
NUMBER = rb"([\d.\-]+) "
STAMP = re.compile(
    rb"q "
    + NUMBER * 4
    + rb"re W n "
    + NUMBER
    + rb"0 0 "
    + NUMBER * 3
    + rb"cm /(Fm\d+) Do Q"
)
ZOOM = 8


def inspect(doc):
    # Add one temporary scratch page to this in-memory document. Never save
    # it. Reuse the actual private Form, including its own internal clips.
    count = len(doc)
    scratch = doc.new_page()
    stream = doc.get_new_xref()
    doc.update_object(stream, "<<>>")
    doc.update_stream(stream, b"q /Stamp Do Q")
    scratch.set_contents(stream)
    for index in range(count):
        forms = doc[index].get_xobjects()
        lookup = {
            (parent, name): (xref, pdf.Rect(box)) for xref, name, parent, box in forms
        }
        for parent, _, _, _ in forms:
            for match in STAMP.finditer(doc.xref_stream(parent)):
                name = match.group(9).decode()
                if (parent, name) not in lookup:
                    continue
                child, box = lookup[parent, name]
                raw = doc.xref_stream(child)
                if b" 1 Tf " not in raw or b" Tm <" not in raw or b"> Tj" not in raw:
                    continue
                x, y, w, h, sx, sy, tx, ty = map(float, match.groups()[:8])
                if min(sx, sy) <= 0 or box.x0 != 0 or box.y0 != 0:
                    continue
                clip = pdf.Rect(
                    (x - tx) / sx,
                    box.height - (y + h - ty) / sy,
                    (x + w - tx) / sx,
                    box.height - (y - ty) / sy,
                )
                if clip.is_empty or clip.width > 220 or clip.height > 120:
                    continue
                if scratch.rect != box:
                    scratch.set_mediabox(box)
                doc.xref_set_key(
                    scratch.xref,
                    "Resources",
                    f"<< /XObject << /Stamp {child} 0 R >> >>",
                )
                pix = scratch.get_pixmap(
                    clip=clip + (-6, -12, 6, 12),
                    matrix=pdf.Matrix(ZOOM, ZOOM),
                    colorspace=pdf.csGRAY,
                )
                bbox = (
                    Image.frombytes("L", (pix.width, pix.height), pix.samples)
                    .point(lambda p: 255 if p < 200 else 0)
                    .getbbox()
                )
                if not bbox:
                    continue
                left, top, right, bottom = [
                    (v + (pix.y if i % 2 else pix.x)) / ZOOM for i, v in enumerate(bbox)
                ]
                yield {
                    "page": index + 1,
                    "form": child,
                    "overflow_pt": [
                        round(max(0, v), 3)
                        for v in (
                            clip.x0 - left,
                            clip.y0 - top,
                            right - clip.x1,
                            bottom - clip.y1,
                        )
                    ],
                }


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("pdf", type=Path)
    ap.add_argument(
        "--minimum",
        type=int,
        default=1,
        help="minimum number of inspected private stamps",
    )
    ap.add_argument(
        "--tolerance",
        type=float,
        default=0.15,
        help="allowed print-point error per side",
    )
    args = ap.parse_args()
    with pdf.open(args.pdf) as doc:
        stamps = list(inspect(doc))
    lost = [r for r in stamps if max(r["overflow_pt"]) > args.tolerance]
    print(json.dumps({"inspected": len(stamps), "clipped": len(lost), "issues": lost}))
    if len(stamps) < max(args.minimum, 1):
        ap.error("too few compact stamps to validate this PDF")
    if lost:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
