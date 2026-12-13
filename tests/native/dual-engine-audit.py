"""Inspect the translated half independently of the untouched source half."""
import argparse
import collections
import hashlib
import json
import runpy
import re
from pathlib import Path

import pymupdf as pdf

reference = runpy.run_path(str(Path(__file__).with_name("legacy-pdf-audit.py")))


# Regressions on Computer Modern small-cap headings. Check only the
# translated half, so the original text on the left cannot trip the test.
HEADINGS = {
    ("0209272", 1): "introduction, statement of the result",
    ("0302270", 5): "type generalizations of jacobi",
    ("0302270", 7): "multidimensional generalizations",
    ("0302270", 10): "convergence of multiple series",
    ("9902004", 7): "a general determinant lemma, plus variations",
}


def shared_prose(source, translated):
    # Long unchanged passages can flag skipped paragraphs even on pages with
    # Chinese elsewhere. Report for review since references may be intentional.
    def phrases(text):
        for run in re.findall(r"(?:[A-Za-z]{2,}\s+){5}[A-Za-z]{2,}(?:\s+[A-Za-z]{2,})*", text):
            words = run.lower().split()
            for i in range(len(words)-5):
                yield " ".join(words[i:i+6])

    return sorted(set(phrases(source)).intersection(phrases(translated)))


def glyphs(page, offset):
    # Brayer reuses clipped content streams for inline equations. A raw
    # texttrace counts invisible copies of the original page for each clip.
    bounds = pdf.Rect(offset, 0, page.rect.width, page.rect.height)
    blocks = page.get_text("rawdict", clip=bounds, flags=pdf.TEXT_MEDIABOX_CLIP)["blocks"]
    return collections.Counter(
        (font, char["c"])
        for block in blocks
        for line in block.get("lines", [])
        for span in line["spans"]
        if reference["FONTS"].match(font := span["font"].split("+")[-1])
        for char in span["chars"]
        if char["c"] != " "
    )


def audit(source, target, areas, render):
    with pdf.open(source) as original, pdf.open(target) as dual:
        assert len(original) == len(dual)
        stats = dict(pages=len(original), missing=0, extra=0, source_math=0,
                     no_chinese=[], retained_headings=[], shared_prose={}, changed=[], crops=[], placeholders=[])
        for index in range(len(original)):
            a, b = original[index], dual[index]
            w, h = a.rect.width, a.rect.height
            assert abs(b.rect.width - 2*w) < 1 and abs(b.rect.height-h) < 1
            right = b.get_text(clip=pdf.Rect(w, 0, 2*w, h))
            shared = shared_prose(a.get_text(), right)
            if shared:
                stats["shared_prose"][index+1] = shared
            heading = HEADINGS.get((source.stem, index+1))
            if heading:
                normalized = lambda text: re.sub(r"\s+", " ", text.casefold())
                assert heading in normalized(a.get_text()), (source.stem, index+1)
                if heading in normalized(right):
                    stats["retained_headings"].append(index+1)
            if not any("\u4e00" <= ch <= "\u9fff" for ch in right):
                stats["no_chinese"].append(index+1)
            if "{v" in right or "<style" in right:
                stats["placeholders"].append(index+1)
            before, after = glyphs(a, 0), glyphs(b, w)
            if source.stem == "9902004" and index == 2:
                # This hanging indent shares its first row with a URL.
                foot = pdf.Rect(w+64, 688, w+535, 714)
                foot_text = b.get_text(clip=foot)
                stats["footnote_page_3"] = (
                    "Wegschaider" not in foot_text and
                    any("\u4e00" <= c <= "\u9fff" for c in b.get_text(clip=pdf.Rect(w+64, 699, w+535, 714)))
                )
                if render:
                    b.get_pixmap(clip=pdf.Rect(w+64, 677, w+535, 736), matrix=pdf.Matrix(2, 2)).save(render / "footnote.png")
            if source.stem == "9902004" and index == 8:
                # TeX overlays a CMSY negation stroke on a CMR equals sign.
                # Missing the stroke reverses the condition on the leading coefficient.
                crop = pdf.Rect(w + 64, 277, w + 525, 334)
                text = b.get_text(clip=crop)
                stats["negation_page_9"] = "\u0338" in text or "≠" in text
                if render:
                    b.get_pixmap(clip=crop, matrix=pdf.Matrix(3, 3)).save(render / "negation.png")
            stats["source_math"] += before.total()
            stats["missing"] += (before-after).total()
            stats["extra"] += (after-before).total()
            if before != after:
                stats["changed"].append(index+1)
            for n, rect in areas:
                if index+1 == n:
                    left = a.get_pixmap(clip=rect, matrix=pdf.Matrix(2, 2))
                    translated = b.get_pixmap(clip=pdf.Rect(*rect)+(w,0,w,0), matrix=pdf.Matrix(2, 2))
                    stats["crops"].append(dict(page=n, identical=left.samples == translated.samples))
                    if render:
                        b.get_pixmap(matrix=pdf.Matrix(1, 1)).save(render / f"{source.stem}-{n}.png")
        return stats


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("papers", type=Path)
    parser.add_argument("outputs", type=Path)
    parser.add_argument("--render", type=Path)
    parser.add_argument("--papers-only", nargs="+", choices=reference["CASES"])
    parser.add_argument("--check", action="store_true", help="Fail on missing math, incomplete pages or changed display samples")
    args = parser.parse_args()
    if args.render:
        args.render.mkdir(exist_ok=True, parents=True)
    results = {}
    for key in args.papers_only or reference["CASES"]:
        digest, regions = reference["CASES"][key]
        source = args.papers / (key + ".pdf")
        assert hashlib.sha256(source.read_bytes()).hexdigest() == digest
        target, = args.outputs.rglob(key + "*.dual.pdf")
        results[key] = audit(source, target, regions, args.render)
    print(json.dumps(results, indent=2))
    if args.check and any(
        r["missing"] or r["extra"] or r["retained_headings"] or r["no_chinese"] or r["placeholders"]
        or not r.get("negation_page_9", True) or not r.get("footnote_page_3", True)
        or not all(crop["identical"] for crop in r["crops"])
        for r in results.values()
    ):
        raise SystemExit(1)
