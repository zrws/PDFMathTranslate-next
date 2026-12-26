"""Audit existing Rust PDFs against an unrotated source, without inference or network.

    python rust-navigation.py 9902004.pdf --dual R13=old/dual.pdf --dual R17=new/dual.pdf
    python rust-navigation.py 9902004.pdf --pages 2,12,59,63 --mono mono.pdf --dual dual.pdf

Tested with PyMuPDF 1.25.2. --pages accepts either a full output or only the selected pages.
Check structure, original link areas, URI policy and destinations on every side.
Report numbered-reference and visible URI hit rates separately for each output. OCR, unusual font
encodings and changed wording make a fixed hit-rate threshold unsafe on arbitrary
papers. --strict-labels also checks labels whose rectangles never moved.
Use --strict-pixels to compare the original side of a known fixture.
"""

import argparse
import hashlib
import itertools
import json
import re
from collections import Counter, defaultdict
from contextlib import ExitStack
from dataclasses import dataclass
from pathlib import Path

import pymupdf as pdf

EPS = 0.01
REF = re.compile(
    r"[\[(]?(?:[A-Z]|(?:[A-Za-z]\.)?[0-9]{1,7}(?:[.-][0-9]{1,7}){0,5}[a-z]?)[\])]?"
)
DEST = re.compile(r"\[(\d+)\s+\d+\s+R\s*/(XYZ|FitR|FitB?[HV]?)\s*([^\]]*)\]")


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def near(a, b):
    return len(a) == len(b) and all(abs(x - y) <= EPS for x, y in zip(a, b))


def digest(path):
    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def selection(pages, total):
    if pages is None:
        return list(range(1, total + 1))
    picked = set()
    for part in pages.split(","):
        start, sep, end = part.strip().partition("-")
        first, last = int(start), int(end if sep else start)
        require(1 <= first <= last <= total, "invalid --pages range")
        picked.update(range(first, last + 1))
    return sorted(picked)


def text_index(page):
    # Query the actual glyph centers. PDF text extraction inside a small
    # clip alone can miss a whole label due to the font's large ascender.
    rows = defaultdict(list)
    for span in page.get_texttrace():
        if span["type"] not in (0, 1) or span["opacity"] < 0.5:
            continue
        horizontal = near(span["dir"], (1, 0))
        for u, _, (_, baseline), (x0, y0, x1, y1) in span["chars"]:
            c = chr(u) if 0 <= u <= 0x10FFFF else "?"
            if not c.isspace():
                x, y = (x0 + x1) / 2, (y0 + y1) / 2
                rows[int(y)].append(
                    (x, y, c, x0, x1, baseline, span["size"], horizontal)
                )
    return rows


def inside(rows, box):
    found = []
    for line in range(int(box.y0), int(box.y1) + 1):
        found.extend(
            g
            for g in rows.get(line, ())
            if box.x0 <= g[0] <= box.x1 and box.y0 <= g[1] <= box.y1
        )
    return sorted(found)


def label(rows, box):
    return "".join(g[2] for g in inside(rows, box))


def visible_url(rows, box, uri):
    # A URL substring alone is not a safe reason to move an external link.
    glyphs = inside(rows, box)
    if not glyphs or len(glyphs) > 1024:
        return ""
    text = "".join(g[2] for g in glyphs)
    if not text.isascii() or not text.isprintable():
        return ""
    if text != uri:
        alias = re.fullmatch(
            r"(?i:mailto:)([a-zA-Z0-9._+-]+@[a-zA-Z0-9.-]+)", uri
        ) or re.fullmatch(
            r"(?i:https?://arxiv\.org)/abs/((?:[a-zA-Z.-]+/[0-9]{7}|[0-9]{4}\.[0-9]{4,5})(?:v[1-9][0-9]*)?)",
            uri,
        )
        if not alias or alias[1] != text:
            return ""
    base, em = glyphs[0][5:7]
    if not all(
        g[7] and abs(g[5] - base) < 0.16 and abs(g[6] - em) < 0.04 * em for g in glyphs
    ):
        return ""
    if not all(
        -0.14 * em < b[3] - a[4] < 0.18 * em for a, b in itertools.pairwise(glyphs)
    ):
        return ""
    return text


def pixels(page, box):
    return page.get_pixmap(clip=box, annots=False, colorspace=pdf.csGRAY, dpi=72).digest


@dataclass
class Anchor:
    box: pdf.Rect
    target: int | None = None
    point: tuple = ()
    zoom: float = 0
    uri: str | None = None
    text: str = ""
    ordinal: int = 0


def target(kind, raw, names, refs, bounds):
    # PyMuPDF can expose a direct FitH as LINK_NAMED with a one-based string
    # page, and XYZ as a zero-based integer. Normalize PDF destinations once
    # in bottom-left user space before comparing the viewer's top-left points.
    if kind in ("string", "name"):
        entry = names[raw.removeprefix("/") if kind == "name" else raw]
        number = entry["page"] + 1
        point = entry.get("to")
        require(point is not None, "unsupported named destination")
        x, y = point
        zoom = entry.get("zoom", 0)
    else:
        match = DEST.fullmatch(raw)
        require(kind == "array" and match, "unsupported source destination")
        ref, mode, values = match.groups()
        number = refs[int(ref)]
        args = [None if x == "null" else float(x) for x in values.split()] + [None] * 4
        x = y = zoom = None
        if mode == "XYZ":
            x, y, zoom = args[:3]
        elif mode in ("FitH", "FitBH"):
            y = args[0]
        elif mode in ("FitV", "FitBV"):
            x = args[0]
        elif mode == "FitR":
            x, y = min(args[0], args[2]), max(args[1], args[3])
    w, h = bounds[number]
    return (
        number,
        (min(w, max(0, x or 0)), min(h, max(0, h - y if y is not None else 0))),
        max(0, zoom or 0),
    )


def anchors(page, names, refs, bounds):
    doc = page.parent
    links = []
    blocked = 0
    for ordinal, (xref, kind, _) in enumerate(page.annot_xrefs()):
        if kind != pdf.PDF_ANNOT_LINK:
            continue

        def get(key, xref=xref):
            return doc.xref_get_key(xref, key)

        k, raw = get("Rect")
        require(k == "array", "invalid link rectangle")
        box = (
            pdf.Rect([float(x) for x in raw[1:-1].split()]) * page.transformation_matrix
        )
        box.normalize()
        box &= page.rect
        if box.is_empty:
            continue
        k, raw = get("Dest")
        if k == "null":
            action = get("A/S")[1]
            if action == "/URI":
                uri = get("A/URI")[1]
                if uri.lower().startswith(
                    ("http://", "https://", "mailto:")
                ) and not re.search(r"[\x00-\x1f\x7f]", uri):
                    links.append(Anchor(box, uri=uri, ordinal=ordinal))
                else:
                    blocked += 1
                continue
            if action != "/GoTo":
                blocked += 1
                continue
            k, raw = get("A/D")
        links.append(Anchor(box, *target(k, raw, names, refs, bounds), ordinal=ordinal))
    if links:
        rows = text_index(page)
        for a in links:
            a.text = label(rows, a.box) if a.target else visible_url(rows, a.box, a.uri)
    return links, blocked


class Output:
    def __init__(self, stack, spec, dual, source_count, pages, args):
        match = re.fullmatch(r"([A-Za-z0-9_.-]+)=(.+)", spec)
        self.tag, path = match.groups() if match else ("current", spec)
        self.doc = stack.enter_context(pdf.open(path))
        self.path = Path(path)
        self.sha = digest(path)
        self.dual = dual
        self.step = 2 if dual and args.alternating else 1
        self.first = args.translated_first
        order = (
            range(1, source_count + 1)
            if len(self.doc) == source_count * self.step
            else pages
        )
        require(
            len(self.doc) == len(order) * self.step,
            "output page count does not match source or --pages",
        )
        self.index = {n: i * self.step for i, n in enumerate(order)}
        self.c = Counter(
            targets_checked=0,
            moved=0,
            numbered=0,
            numbered_hits=0,
            empty=0,
            moved_numbered=0,
            moved_hits=0,
        )
        self.examples = []
        self.unmatched = []
        self.by_page = {}

    def inspect(self, number, bounds, links, blocked, original_digest):
        c = Counter(pages=1, blocked_source_actions=blocked)
        w, h = bounds[number]
        expected = [a for a in links if a.target is None or a.target in self.index]
        c["omitted_target"] = len(links) - len(expected)
        c["internal"] = sum(a.target is not None for a in expected)
        c["uri"] = len(expected) - c["internal"]
        c["uri_labelled"] = sum(a.uri is not None and bool(a.text) for a in expected)
        spread = self.dual and self.step == 1
        for j in range(self.step):
            page = self.doc[self.index[number] + j]
            require(
                near(page.rect, (0, 0, w * (2 if spread else 1), h)),
                "wrong page dimensions",
            )
            actual = page.get_links()
            raw = sum(k == pdf.PDF_ANNOT_LINK for _, k, _ in page.annot_xrefs())
            require(
                raw == len(actual) == len(expected) * (2 if spread else 1),
                "link count mismatch",
            )
            rows = text_index(page) if expected else {}
            for side in range(2) if spread else [j]:
                translated = not self.dual or self.first == (side == 0)
                x = side * w if spread else 0
                area = pdf.Rect(x, 0, x + w, h)
                if not translated:
                    c["source_pixel_match"] += int(
                        pixels(page, area) == original_digest
                    )
                for i, a in enumerate(expected):
                    found = actual[(side * len(expected) if spread else 0) + i]
                    box = found["from"]
                    origin = a.box + (x, 0, x, 0)
                    require(near(box, box & area), "link outside page or on wrong side")
                    if a.target is None:
                        require(
                            found["kind"] == pdf.LINK_URI and found.get("uri") == a.uri,
                            "URI changed",
                        )
                        moved = not near(origin, box)
                        if not translated:
                            require(not moved, "source URI area changed")
                            continue
                        hit = bool(a.text) and visible_url(rows, box, a.uri) == a.text
                        c["uri_hits"] += int(hit)
                        if a.text and not hit and len(self.unmatched) < 10:
                            self.unmatched.append([number, a.ordinal, "uri"])
                        c["uri_moved"] += int(moved)
                        if moved:
                            require(hit, f"moved URI label mismatch at link {i}")
                            require(
                                not any(
                                    (box & other["from"]).get_area() > EPS
                                    for other in actual
                                    if other is not found
                                ),
                                f"moved URI overlaps another link at {i}",
                            )
                        continue
                    target_x = (bounds[a.target][0] * side if spread else 0) + a.point[
                        0
                    ]
                    require(
                        found["kind"] == pdf.LINK_GOTO
                        and found["page"] == self.index[a.target] + j
                        and near(
                            (*found["to"], found.get("zoom", 0)),
                            (target_x, a.point[1], a.zoom),
                        ),
                        f"changed destination at link {i}",
                    )
                    c["targets_checked"] += 1
                    if not translated:
                        require(near(origin, box), "source link area changed")
                        c["source_areas_checked"] += 1
                        c["source_label_matches"] += int(label(rows, box) == a.text)
                        continue
                    moved = not near(origin, box)
                    c["moved"] += int(moved)
                    if not REF.fullmatch(a.text):
                        c["other_labels"] += 1
                        continue
                    c["numbered"] += 1
                    got = label(rows, box)
                    hit = a.text == got
                    c["numbered_hits"] += int(hit)
                    if not hit and len(self.unmatched) < 10:
                        self.unmatched.append([number, a.ordinal, "reference"])
                    c["empty"] += int(not got)
                    c["moved_numbered"] += int(moved)
                    c["moved_hits"] += int(moved and hit)
                    if moved and not hit and len(self.examples) < 10:
                        self.examples.append(
                            {
                                "source_page": number,
                                "source_annotation": a.ordinal,
                                "rect": [round(v, 3) for v in box],
                            }
                        )
            del rows
        self.c.update(c)
        self.by_page[number] = dict(c)

    def summary(self):
        return {
            "tag": self.tag,
            "format": "dual" if self.dual else "mono",
            "sha256": self.sha,
            "output_pages": len(self.doc),
            "counts": dict(self.c),
            "moved_miss_examples": self.examples,
            "unmatched_labels": self.unmatched,
            "per_source_page": self.by_page,
        }


def run(args):
    with ExitStack() as stack:
        src = stack.enter_context(pdf.open(args.source))
        pages = selection(args.pages, len(src))
        outputs = [
            Output(stack, spec, dual, len(src), pages, args)
            for dual, files in ((False, args.mono), (True, args.dual))
            for spec in files
        ]
        require(outputs, "supply --mono and/or --dual")
        refs = {src.page_xref(i): i + 1 for i in range(len(src))}
        bounds = {}
        for p in src:
            require(
                not p.rotation and near(p.mediabox, p.rect) and near(p.cropbox, p.rect),
                "expects unrotated, uncropped source pages with zero origin",
            )
            bounds[p.number + 1] = p.rect.width, p.rect.height
        names = src.resolve_names()
        for n in pages:
            page = src[n - 1]
            links, blocked = anchors(page, names, refs, bounds)
            image = pixels(page, page.rect) if args.dual else None
            for out in outputs:
                try:
                    out.inspect(n, bounds, links, blocked, image)
                except ValueError as exc:
                    raise ValueError(f"{out.tag} page {n}: {exc}") from exc
        results = [out.summary() for out in outputs]
        report = {
            "source_sha256": digest(args.source),
            "source_pages": len(src),
            "selected": pages,
            "outputs": results,
        }
        if args.json:
            inputs = [args.source, *(out.path for out in outputs)]
            require(
                not args.json.exists()
                or not any(args.json.samefile(p) for p in inputs),
                "report path is an input PDF",
            )
            args.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        for result in results:
            print(
                json.dumps({k: v for k, v in result.items() if k != "per_source_page"})
            )
        for out in outputs:
            if args.strict_moved:
                require(
                    out.c["moved_numbered"] == out.c["moved_hits"],
                    "moved numbered label mismatch",
                )
            if args.strict_labels:
                require(
                    out.c["numbered"] == out.c["numbered_hits"]
                    and out.c["uri_labelled"] == out.c["uri_hits"],
                    f"{out.tag} unmatched printed labels at {out.unmatched}",
                )
            if args.strict_pixels and out.dual:
                require(
                    out.c["source_pixel_match"] == len(pages),
                    "original page pixels differ",
                )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("source", type=Path)
    for key in ("--mono", "--dual"):
        parser.add_argument(key, action="append", default=[], metavar="[TAG=]PDF")
    parser.add_argument("--pages", help="one-based numbers and ranges, e.g. 2,12,59-63")
    parser.add_argument(
        "--translated-first",
        action="store_true",
        help="translation on left / first page of a pair",
    )
    parser.add_argument(
        "--alternating", action="store_true", help="dual output alternates entire pages"
    )
    parser.add_argument(
        "--strict-moved",
        action="store_true",
        help="require every moved numbered link to match the printed source label",
    )
    parser.add_argument(
        "--strict-labels",
        action="store_true",
        help="require every readable number, appendix and URI to remain clickable",
    )
    parser.add_argument(
        "--strict-pixels",
        action="store_true",
        help="require identical 72 dpi grayscale original sides",
    )
    parser.add_argument("--json", type=Path)
    run(parser.parse_args())
