"""Offline full-pipeline fixture for text pages, columns and visual fallbacks."""

import hashlib
import json
import os
import sys
import time
from pathlib import Path

ROOT = Path(os.environ["PDFMATH_BENCH_ROOT"]).resolve()


def create(path):
    import pymupdf

    with pymupdf.open() as doc:
        page = doc.new_page()
        lines = [
            "The committee reviewed the information and approved the annual budget.",
            "Every team can now read the public report and check the sources.",
            "The new procedure helps the staff share reliable infor-",
            "mation between the two offices. The right-hand door stays open.",
            "The first report describes major changes in local transport.",
            "A new training course will start in the autumn. The right-",
            "hand door leads to the library and the reading room.",
            "Visitors may request an electronic copy at the front desk.",
        ]
        for i, line in enumerate(lines):
            page.insert_text(
                (56, 90 + 15 * i + (15 if i >= 4 else 0)), line, fontsize=11
            )
        page = doc.new_page()
        for x, lines in [
            (
                45,
                [
                    "The river rises in the north.",
                    "Rain feeds the forest in spring.",
                    "Green trees grow near the river.",
                    "Water flows to the ocean.",
                ],
            ),
            (
                321,
                [
                    "The train arrives at the station.",
                    "Please keep the ticket safe.",
                    "Passengers can buy food here.",
                    "The last train leaves at noon.",
                ],
            ),
        ]:
            for i, line in enumerate(lines):
                page.insert_text((x, 90 + 15 * i), line, fontsize=11)
        page = doc.new_page()
        page.insert_text((48, 78), "Water consumption", fontsize=22)
        for y in [113, 147, 181, 215]:
            page.draw_line((48, y), (526, y))
        for x in [48, 235, 380, 526]:
            page.draw_line((x, 113), (x, 215))
        for y, labels in [
            (135, ("District", "January", "February")),
            (169, ("North", "1234", "5678")),
            (203, ("South", "1752", "9527")),
        ]:
            for x, s in zip((60, 249, 399), labels, strict=True):
                page.insert_text((x, y), s, fontsize=12)
        page.insert_text(
            (48, 259),
            "Table 1. The numbers show water use in each district.",
            fontsize=12,
        )
        page = doc.new_page()
        page.insert_text((55, 78), "Research notes", fontsize=18)
        page.draw_circle(
            (145, 147), 39, color=(0.12, 0.31, 0.6), fill=(0.32, 0.64, 0.91)
        )
        page.draw_line((184, 147), (275, 147), width=2)
        page.draw_rect((275, 108, 360, 186), color=(0.12, 0.31, 0.6))
        page.insert_text(
            (55, 220), "Figure 1. Two stations share observations.", fontsize=12
        )
        page.insert_text(
            (55, 258), "The report describes the results for each season.", fontsize=12
        )
        doc.save(path)


def run(path, output):
    from babeldoc.docvision.doclayout import OnnxModel
    from babeldoc.format.pdf.high_level import translate
    from babeldoc.format.pdf.translation_config import (
        TranslationConfig,
        WatermarkOutputMode,
    )
    from opus import Opus
    from pdf2zh_next.desktop.native_engine import attach

    model = Opus()
    model.cache.clear()
    model.log = output / "segments.jsonl"
    layout = OnnxModel(
        str(next((Path.home() / ".cache/babeldoc/models").glob("*.onnx")))
    )
    start = time.perf_counter()
    cfg = TranslationConfig(
        translator=model,
        input_file=path,
        lang_in="en",
        lang_out="zh-CN",
        doc_layout_model=layout,
        output_dir=output,
        watermark_output_mode=WatermarkOutputMode.NoWatermark,
        no_dual=True,
        qps=4,
        pool_max_workers=4,
        auto_extract_glossary=False,
        use_rich_pbar=False,
        disable_rich_text_translate=True,
    )
    core = attach(cfg)
    assert core
    result = translate(cfg)
    elapsed = time.perf_counter() - start
    return result, elapsed, core, model


def check_leaflet(pdf):
    """Verify the selected facts in their respective columns after localization."""
    import re

    targets = [
        (["6750多亿美元", "2021"], ["2018", "2019", "2020", "2021", "248"]),
        (["50", "6750多亿美元", "90000", "350万", "400"], ["1790", "1840", "1902"]),
    ]
    for i, page in enumerate(pdf):
        a, b = [(391, 404), (394, 412)][i]
        clips = [(36, 46, a, 664), (b, 46, 575, 664)]
        for clip, facts in zip(clips, targets[i], strict=True):
            text = page.get_text(clip=clip)
            assert not re.search(r"\d+\n\d*[年月日]", text)
            # A subset font can return a control character for a space.
            flat = re.sub(r"[\s,\x01]", "", text)
            assert all(fact in flat for fact in facts), facts
    timeline = pdf[0].get_text(clip=(404, 46, 575, 660))
    for date in ("2020年4月1日", "2020年12月31日", "2021年3月31日"):
        assert timeline.count(date) == 1
    assert "2020CENSUS.GOV" in pdf[0].get_text()
    assert "350万个地址" in pdf[1].get_text()


def leaflet(output):
    """A real sidebar, timeline and bitmap map. Keep numerical discrepancies visible."""
    import pymupdf

    path = ROOT / "papers/census.pdf"
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    assert digest == "83b27ee6c832e3aa0e0f2bd4ad72ba668981939c51ac02d6a7992226379f54b5"
    result, elapsed, core, model = run(path, output)
    with pymupdf.open(result.mono_pdf_path) as pdf, pymupdf.open(path) as src:
        assert len(pdf) == len(src) == 2
        anchors = [
            (["675", "2021"], ["2018", "2019", "2020", "2021", "248"]),
            (["50", "675", "90,000", "3.5", "400"], ["1790", "1840", "1902"]),
        ]
        regions = []
        for i, (page, cols) in enumerate(zip(pdf, anchors, strict=True)):
            left, right = [(391, 404), (394, 412)][i]
            gutter = page.get_text(clip=(left, 46, right, 660)).strip()
            missing = []
            han = []
            for clip, numbers in zip(
                [(36, 46, left, 664), (right, 46, 575, 664)], cols, strict=True
            ):
                source = src[i].get_text(clip=clip)
                assert all(n in source for n in numbers)
                text = page.get_text(clip=clip)
                missing.append([n for n in numbers if n not in text])
                han.append(sum("\u4e00" <= c <= "\u9fff" for c in text))
            regions.append(
                {"missing_literals": missing, "han": han, "gutter_chars": len(gutter)}
            )

        def map_bytes(doc):
            return doc[0].get_pixmap(dpi=144, clip=(54, 249, 381, 424)).samples

        stats = {
            "sha256": digest,
            "seconds": elapsed,
            "map_channels_changed": sum(
                a != b for a, b in zip(map_bytes(src), map_bytes(pdf), strict=True)
            ),
            "regions": regions,
            "requests": model.calls,
            "vector_pages": getattr(core, "vector_pages", 0),
            "hits": core.hits,
            "misses": core.misses,
        }
        print(stats)
        (output / "census.json").write_text(
            json.dumps(stats, indent=2), encoding="utf8"
        )
        assert core.misses == 2 and not core.hits and not stats["vector_pages"]
        assert all(all(p["han"]) and not p["gutter_chars"] for p in regions)
        assert not stats["map_channels_changed"]
        if "--strict" in sys.argv:
            check_leaflet(pdf)


def main():
    import re

    import pymupdf

    if not re.fullmatch(r"[a-z][a-z0-9-]*", sys.argv[1]):
        raise ValueError("Use a new test group")
    output = ROOT / "outputs" / sys.argv[1]
    output.mkdir(exist_ok=False, parents=True)
    if "--census" in sys.argv:
        return leaflet(output)
    path = output / "mixed.pdf"
    create(path)
    result, elapsed, core, model = run(path, output)
    with pymupdf.open(result.mono_pdf_path) as pdf, pymupdf.open(path) as src:
        assert len(pdf) == 4
        han = [sum("\u4e00" <= c <= "\u9fff" for c in p.get_text()) for p in pdf]
        missing = missing_cells(pdf[2])

        def raster(doc):
            return doc[3].get_pixmap(dpi=144, clip=(65, 99, 400, 196)).samples

        changes = [sum(a != b for a, b in zip(raster(src), raster(pdf), strict=True))]
        table = pdf[2].get_text()
        columns = [
            sum("\u4e00" <= c <= "\u9fff" for c in pdf[1].get_text(clip=clip))
            for clip in [(0, 0, 270, 800), (300, 0, 590, 800)]
        ]
        gutter = pdf[1].get_text(clip=(270, 0, 300, 800)).strip()
    stats = {
        "seconds": elapsed,
        "han": han,
        "missing": missing,
        "changed_channels": changes,
        "columns": columns,
        "gutter_chars": len(gutter),
        "vector_pages": getattr(core, "vector_pages", 0),
        "hits": core.hits,
        "misses": core.misses,
        "joined": getattr(core, "joined_words", 0),
        "hard": getattr(core, "hard_hyphens", 0),
        "requests": model.calls,
    }
    (output / "mixed.json").write_text(json.dumps(stats, indent=2), encoding="utf8")
    print(stats)
    if "--strict" in sys.argv:
        assert (
            all(han)
            and all(columns)
            and not gutter
            and not any(changes)
            and not missing
        )
        assert (core.vector_pages, core.hits, core.misses) == (2, 0, 2)
        assert core.joined_words == core.hard_hyphens == 1
        assert not any(s in table for s in ("南南", "区区", "一月一月"))
        assert all(s in table for s in ("一月", "二月", "北部", "南部"))


def missing_cells(page):
    return [
        value
        for y, row in [(147, ("1234", "5678")), (181, ("1752", "9527"))]
        for (left, right), value in zip([(235, 380), (380, 526)], row, strict=True)
        if page.get_text(clip=(left, y, right, y + 34)).strip() != value
    ]


if __name__ == "__main__":
    main()
