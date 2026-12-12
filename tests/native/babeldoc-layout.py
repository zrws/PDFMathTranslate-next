"""Exercise the bundled BabelDOC parser/renderer with synthetic papers and scans.

Run with the staged Python, site-packages on PYTHONPATH and a prepared offline
BabelDOC font cache in USERPROFILE. No model provider is needed. Use
--baseline on the unmodified 2.9.3 payload to reproduce the old failure.
"""
import argparse
import json
import tempfile
import time
from pathlib import Path

import pymupdf
from babeldoc.format.pdf.document_il.midend import detect_scanned_file as detector
from babeldoc.format.pdf.new_parser.native_parse import (
    parse_prepared_pdf_with_new_parser_to_legacy_ir,
)
from babeldoc.format.pdf.parse_shared import build_parse_only_config, prepare_pdf_for_parse
from babeldoc.progress_monitor import ProgressMonitor


def sparse(page, number):
    # Reproduce the 7-page fixture that used to fail just above SSIM 0.95.
    page.insert_text((50, 64), f"Experimental evidence - page {number}", fontsize=18)
    page.insert_textbox(
        pymupdf.Rect(50, 100, 545, 650),
        f"This is experimental page {number}. The experiment compares a baseline "
        "with a bounded resource policy. The scientific observations record the "
        "effective configuration. All pages and mathematical notation should "
        "survive translation.",
        fontsize=13,
    )
    page.insert_text((50, 723), "E = m c^2", fontsize=14)


def fixture(path, kinds):
    with pymupdf.open() as sample:
        sparse(sample.new_page(), 1)
        scan = sample[0].get_pixmap().tobytes("png")
    with pymupdf.open() as pdf:
        for index, kind in enumerate(kinds, 1):
            page = pdf.new_page()
            if kind == "paper":
                sparse(page, index)
            elif kind == "formula":
                page.insert_text((50, 120), "E = m c^2", fontsize=14)
            elif kind == "table":
                page.set_rotation(90)
                page.draw_rect((50, 100, 350, 160))
                page.draw_line((50, 130), (350, 130))
                for y, label in ((120, "Method"), (150, "Baseline")):
                    page.insert_text((60, y), label)
                    page.insert_text((260, y), "0.965")
            elif kind == "figure":
                page.insert_image((50, 100, 151, 245), stream=scan)
                page.insert_text((50, 265), "Figure 1. Experimental protocol.")
            elif kind == "tiles":
                for x in range(0, 500, 100):
                    page.insert_image((x, 0, x + 100, 842), stream=scan, keep_proportion=False)
                page.insert_text((5, 835), "Appendix A")
            elif kind in ("scan", "ocr", "header"):
                page.insert_image(page.rect, stream=scan)
                if kind == "ocr":
                    page.insert_text((50, 300), "Hidden OCR text layer", render_mode=3)
                if kind == "header":
                    page.insert_text((50, 35), "Proceedings 2026")
            else:
                raise ValueError(kind)
        pdf.save(path)


def run(path, pages=None, ocr=False):
    cfg = build_parse_only_config(path, working_dir=path.parent, pages=pages)
    cfg.lang_out = "zh"
    cfg.auto_enable_ocr_workaround = ocr
    pdf, prepared = prepare_pdf_for_parse(path, cfg)
    with pdf:
        docs = parse_prepared_pdf_with_new_parser_to_legacy_ir(
            prepared, config=cfg, doc_pdf=pdf
        )
    cfg.progress_monitor = ProgressMonitor([(detector.DetectScannedFile.stage_name, 1)])
    start = time.perf_counter()
    try:
        detector.DetectScannedFile(cfg).process(docs, prepared, {})
        outcome = "ocr" if cfg.ocr_workaround else "text"
    except detector.ScannedPDFError:
        outcome = "scan"
    return {"result": outcome, "detect_ms": round((time.perf_counter() - start) * 1000)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args()
    tests = [
        ("sparse", ["paper"] * 7, "text"),
        ("single_scan", ["scan"], "scan"),
        ("formula", ["formula"], "text"),
        ("rotated_table", ["table"], "text"),
        ("figure_caption", ["figure"], "text"),
        ("tiled_scan", ["tiles"], "scan"),
        ("hidden_ocr", ["ocr"], "scan"),
        ("scan_with_header", ["header"], "scan"),
        ("exactly_80_percent", ["paper"] + ["scan"] * 4, "scan"),
        ("mixed", ["paper", "table", "scan", "ocr", "header"], "text"),
        ("selected_scan", ["paper", "scan"], "scan"),
        ("ocr_enabled", ["ocr"], "ocr"),
    ]
    with tempfile.TemporaryDirectory(prefix="pdf-layout-") as work:
        failures = []
        for name, kinds, expected in tests:
            path = Path(work) / f"{name}.pdf"
            fixture(path, kinds)
            actual = run(
                path,
                pages="2" if name == "selected_scan" else None,
                ocr=name == "ocr_enabled",
            )
            if args.baseline:
                # Show the original sparse false positive and one-page false negative.
                expected = "scan" if name == "sparse" else "text"
            if actual["result"] != expected:
                failures.append(name)
            print(json.dumps({"case": name, "expected": expected, **actual}), flush=True)
            if args.baseline and name == "single_scan":
                break
        if failures:
            raise AssertionError(failures)


if __name__ == "__main__":
    main()
