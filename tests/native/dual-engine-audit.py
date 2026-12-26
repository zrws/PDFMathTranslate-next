"""Inspect the translated half independently of the untouched source half."""

import argparse
import collections
import hashlib
import json
import re
import runpy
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
        for run in re.findall(
            r"(?:[A-Za-z]{2,}\s+){5}[A-Za-z]{2,}(?:\s+[A-Za-z]{2,})*", text
        ):
            words = run.lower().split()
            for i in range(len(words) - 5):
                yield " ".join(words[i : i + 6])

    return sorted(set(phrases(source)).intersection(phrases(translated)))


def chinese_layout(blocks, sizes):
    """Flag severely overlapping horizontal Han glyphs for visual review.

    TeX extension fonts place some tall glyphs below their reported
    baseline, so this check deliberately excludes mixed-font math pairs.
    """
    grid = collections.defaultdict(list)
    overlap = False
    for block in blocks:
        for line in block.get("lines", []):
            if abs(line["dir"][1]) > 0.01:
                continue
            for span in line["spans"]:
                size = span["size"]
                for char in span["chars"]:
                    if not "\u3400" <= char["c"] <= "\u9fff":
                        continue
                    sizes.append(size)
                    x, y = char["origin"]
                    u, v = int(x // 24), int(y // 24)
                    for i in range(u - 1, u + 2):
                        for j in range(v - 1, v + 2):
                            for px, py, other in grid.get((i, j), ()):
                                threshold = 0.45 * min(size, other)
                                overlap |= (
                                    abs(px - x) < threshold and abs(py - y) < threshold
                                )
                    grid[u, v].append((x, y, size))
    return overlap


def glyphs(page, offset, sizes=None):
    # Measure visible math independently from the raw text operators.
    # rust-formula-copy.py audits the latter plus Poppler extraction.
    bounds = pdf.Rect(offset, 0, page.rect.width, page.rect.height)
    blocks = page.get_text("rawdict", clip=bounds, flags=pdf.TEXT_MEDIABOX_CLIP)[
        "blocks"
    ]
    overlap = sizes is not None and chinese_layout(blocks, sizes)
    return overlap, collections.Counter(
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
        stats = {
            "pages": len(original),
            "missing": 0,
            "extra": 0,
            "source_math": 0,
            "original_pixels_changed": [],
            "han_overlap": [],
            "no_chinese": [],
            "retained_headings": [],
            "shared_prose": {},
            "changed": [],
            "crops": [],
            "placeholders": [],
        }
        sizes = []
        for index in range(len(original)):
            a, b = original[index], dual[index]
            w, h = a.rect.width, a.rect.height
            assert abs(b.rect.width - 2 * w) < 1 and abs(b.rect.height - h) < 1
            # The reference set has integer-sized pages without watermarks.
            # Compare each full original half at 72 dpi, including images.
            if a.get_pixmap().samples != b.get_pixmap(clip=a.rect).samples:
                stats["original_pixels_changed"].append(index + 1)
            right = b.get_text(clip=pdf.Rect(w, 0, 2 * w, h))
            shared = shared_prose(a.get_text(), right)
            if shared:
                stats["shared_prose"][index + 1] = shared
            heading = HEADINGS.get((source.stem, index + 1))
            if heading:

                def normalized(text):
                    return re.sub(r"\s+", " ", text.casefold())

                assert heading in normalized(a.get_text()), (source.stem, index + 1)
                if heading in normalized(right):
                    stats["retained_headings"].append(index + 1)
            if not any("\u4e00" <= ch <= "\u9fff" for ch in right):
                stats["no_chinese"].append(index + 1)
            if "{v" in right or "<style" in right:
                stats["placeholders"].append(index + 1)
            _, before = glyphs(a, 0)
            overlap, after = glyphs(b, w, sizes)
            if overlap:
                stats["han_overlap"].append(index + 1)
            if source.stem == "9902004" and index == 2:
                # This hanging indent shares its first row with a URL.
                # A short translation can fit on the first row. Check the
                # entire two-line paragraph and both neighbouring URLs.
                foot_text = b.get_text(clip=pdf.Rect(w + 64, 688, w + 535, 714))
                url_text = "".join(
                    b.get_text(clip=pdf.Rect(w + 64, 670, w + 545, 727)).split()
                )
                stats["footnote_page_3"] = (
                    not any(
                        word in foot_text
                        for word in ("Wegschaider", "Schorn", "implementations")
                    )
                    and any("\u4e00" <= c <= "\u9fff" for c in foot_text)
                    and "http://www.math.temple.edu/~zeilberg" in url_text
                    and "http://www.risc.uni-linz.ac.at/research/combinat/risc/software"
                    in url_text
                )
                area = pdf.Rect(79, 674, 86, 684)
                left = a.get_pixmap(clip=area, matrix=pdf.Matrix(3, 3))
                translated = b.get_pixmap(
                    clip=area + (w, 0, w, 0), matrix=pdf.Matrix(3, 3)
                )
                stats["footnote_number_page_3"] = (
                    min(left.samples) < 80 and left.samples == translated.samples
                )
                if render:
                    b.get_pixmap(
                        clip=pdf.Rect(w + 64, 677, w + 535, 736),
                        matrix=pdf.Matrix(2, 2),
                    ).save(render / "footnote.png")
            if source.stem == "9902004" and index == 8:
                # TeX overlays a CMSY negation stroke on a CMR equals sign.
                # Missing the stroke reverses the condition on the leading coefficient.
                crop = pdf.Rect(w + 64, 277, w + 525, 334)
                text = b.get_text(clip=crop)
                stats["negation_page_9"] = "\u0338" in text or "≠" in text
                if render:
                    b.get_pixmap(clip=crop, matrix=pdf.Matrix(3, 3)).save(
                        render / "negation.png"
                    )
            stats["source_math"] += before.total()
            stats["missing"] += (before - after).total()
            stats["extra"] += (after - before).total()
            if before != after:
                stats["changed"].append(index + 1)
            for n, rect in areas:
                if index + 1 == n:
                    left = a.get_pixmap(clip=rect, matrix=pdf.Matrix(2, 2))
                    translated = b.get_pixmap(
                        clip=pdf.Rect(*rect) + (w, 0, w, 0), matrix=pdf.Matrix(2, 2)
                    )
                    stats["crops"].append(
                        {"page": n, "identical": left.samples == translated.samples}
                    )
                    if render:
                        b.get_pixmap(matrix=pdf.Matrix(1, 1)).save(
                            render / f"{source.stem}-{n}.png"
                        )
        if sizes:
            sizes.sort()
            stats["han_size_pt"] = {
                "count": len(sizes),
                "min": round(min(sizes), 2),
                "p01": round(sizes[len(sizes) // 100], 2),
                "median": round(sizes[len(sizes) // 2], 2),
            }
        return stats


def find_result(outputs, source, digest, worker):
    matches = list(outputs.rglob(source.stem + "*.dual.pdf"))
    # The new private worker publishes inside a per-document directory.
    # Bind it to the input by both name and SHA, never directory order.
    for measurement in outputs.rglob("measurement.json"):
        row = json.loads(measurement.read_text(encoding="utf-8"))
        target = measurement.with_name("dual.pdf")
        if (
            target.is_file()
            and row.get("input") == source.name
            and row.get("sha256") == digest
        ):
            matches.append(target)
    if worker:
        matches = [f for f in matches if f.parent.name.endswith("-" + worker)]
    (target,) = matches
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("papers", type=Path)
    parser.add_argument("outputs", type=Path)
    parser.add_argument("--render", type=Path)
    parser.add_argument(
        "--worker",
        choices=["rust", "python"],
        help="Select one worker in a paired rust-service-bench run",
    )
    parser.add_argument("--papers-only", nargs="+", choices=reference["CASES"])
    parser.add_argument(
        "--check",
        action="store_true",
        help="Fail on missing math, incomplete pages or changed display samples",
    )
    args = parser.parse_args()
    if args.render:
        args.render.mkdir(exist_ok=True, parents=True)
    results = {}
    for key in args.papers_only or reference["CASES"]:
        digest, regions = reference["CASES"][key]
        source = args.papers / (key + ".pdf")
        assert hashlib.sha256(source.read_bytes()).hexdigest() == digest
        target = find_result(args.outputs, source, digest, args.worker)
        results[key] = audit(source, target, regions, args.render)
    print(json.dumps(results, indent=2))
    if args.check and any(
        r["missing"]
        or r["extra"]
        or r["original_pixels_changed"]
        or r["han_overlap"]
        or r["retained_headings"]
        or r["no_chinese"]
        or r["placeholders"]
        or not r.get("negation_page_9", True)
        or not r.get("footnote_page_3", True)
        or not r.get("footnote_number_page_3", True)
        or not all(crop["identical"] for crop in r["crops"])
        for r in results.values()
    ):
        raise SystemExit(1)
