"""Real legacy math glyph protection and relocation, without a translation service.

Use the staged Python, offline font cache and site-packages. Supply cmmi10.ttf
from Matplotlib with --font. Use --baseline against the original 2.9.3 payload.
"""
import argparse
import base64
import json
import math
import tempfile
from pathlib import Path

import pymupdf
from babeldoc.format.pdf.document_il import il_version_1 as il
from babeldoc.format.pdf.document_il.backend.pdf_creater import PDFCreater
from babeldoc.format.pdf.document_il.midend.styles_and_formulas import StylesAndFormulas
from babeldoc.format.pdf.document_il.midend.typesetting import TypesettingUnit
from babeldoc.format.pdf.document_il.utils.formular_helper import is_formulas_font
from babeldoc.format.pdf.new_parser.native_parse import (
    parse_prepared_pdf_with_new_parser_to_legacy_ir,
)
from babeldoc.format.pdf.parse_shared import build_parse_only_config, prepare_pdf_for_parse


def font_cases():
    for name in (
        "TJHGXF+cmmi10", "Cmmi10 Regular", "cmsy9", "cmex10", "CMBSY10",
        "msbm10", "lmmib10", "MT Extra", "EuclidSymbol", "Euclid Math One",
    ):
        assert is_formulas_font(name, None), name
    for name in (
        "CMR10", "cmti10", "cmss10", "TimesNewRomanPS-ItalicMT", "Helvetica",
        "Cambria", "Symbol", "cmmi10Body", "BASE64:***", "", None,
    ):
        assert not is_formulas_font(name, None), name
    encoded = "BASE64:" + base64.b64encode(b"\xff+cmmi10").decode()
    assert is_formulas_font(encoded, None)
    assert not is_formulas_font("cmmi10", "^CustomOnly$")
    assert is_formulas_font("CustomOnly", "^CustomOnly$")


def fixture(path, font):
    with pymupdf.open() as pdf:
        page = pdf.new_page()
        page.insert_text((40, 100), "The measured quantity", fontsize=13)
        ref = page.insert_font(fontname="F1", fontfile=str(font), set_simple=True)
        page.insert_text((190, 100), "x", fontsize=15, fontname="F1")
        page.insert_text((198, 104), "i", fontsize=9, fontname="F1")
        page.insert_text((204, 94), "2", fontsize=9)
        page.insert_text((218, 100), " is positive.", fontsize=13)
        pdf.xref_set_key(ref, "ToUnicode", "null")
        assert pdf.xref_get_key(ref, "ToUnicode")[0] == "null"
        pdf.save(path)


def parse_line(path, work, native=False):
    cfg = build_parse_only_config(path, working_dir=work)
    cfg.lang_out = "zh"
    if native:
        from pdf2zh_next.desktop.native_engine import attach
        assert attach(cfg, ignore_cache=True)
    pdf, prepared = prepare_pdf_for_parse(path, cfg)
    with pdf:
        docs = parse_prepared_pdf_with_new_parser_to_legacy_ir(
            prepared, config=cfg, doc_pdf=pdf
        )
    page = docs.page[0]
    # Isolate the real math stage from any version-specific layout model:
    # supply the fixture's single known line of parser-produced glyphs.
    line = il.PdfParagraphComposition(pdf_line=il.PdfLine(pdf_character=page.pdf_character))
    paragraph = il.PdfParagraph(pdf_paragraph_composition=[line], debug_id="fixture")
    page.pdf_paragraph = [paragraph]
    StylesAndFormulas(cfg).process_page(page)
    comps = paragraph.pdf_paragraph_composition
    formulas = [comp.pdf_formula for comp in comps if comp.pdf_formula]
    assert len(formulas) == 1
    return cfg, prepared, docs, page, formulas[0], comps


def fraction(work, args):
    path = work / "fraction.pdf"
    with pymupdf.open() as pdf:
        p = pdf.new_page()
        ref = p.insert_font(fontname="F1", fontfile=str(args.font), set_simple=True)
        p.insert_text((40, 100), "The measured quantity", fontsize=13)
        p.insert_text((190, 94), "x", fontsize=12, fontname="F1")
        p.draw_line((187, 97), (200, 97), color=(0, 0, 0), width=0.7)
        p.insert_text((190, 107), "y", fontsize=12, fontname="F1")
        p.insert_text((208, 100), " is positive.", fontsize=13)
        pdf.xref_set_key(ref, "ToUnicode", "null")
        pdf.save(path)
    cfg, prepared, docs, page, formula, _ = parse_line(path, work, args.native)
    assert len(formula.pdf_curve) == 1 and not page.pdf_curve
    bar = formula.pdf_curve[0].box
    assert bar.y == bar.y2
    for unrelated in (
        il.Box(50, 745, 340, 745),   # table rule
        il.Box(187, 732, 200, 732),  # underline
        il.Box(187, 744, 200, 751),  # rectangular illustration
        il.Box(205, 745, 213, 745),  # nearby minus sign
    ):
        assert not StylesAndFormulas._is_fraction_bar(unrelated, formula)
    page.pdf_paragraph = []
    scale = 0.85
    moved = TypesettingUnit(formular=formula).relocate(90, 740, scale)
    page.pdf_character, page.pdf_curve, page.pdf_form = moved.render()
    with pymupdf.open(prepared) as pdf:
        PDFCreater(prepared, docs, cfg, {}).update_page_content_stream(False, page, pdf, cfg)
        lines = pdf[0].get_drawings()
        assert len(lines) == 1
        rect = lines[0]["rect"]
        assert math.isclose(rect.width, 13 * scale, abs_tol=0.01)
        points = {chr(ch[0]): ch[2] for span in pdf[0].get_texttrace() for ch in span["chars"]}
        assert points["x"][1] < rect.y0 < points["y"][1]
        assert all(rect.x0 < points[g][0] < rect.x1 for g in "xy")
        if args.fraction_render:
            pdf[0].get_pixmap(
                matrix=pymupdf.Matrix(8, 8), clip=pymupdf.Rect(79, 72, 125, 121)
            ).save(args.fraction_render)
        print(json.dumps({"fraction_bar": True, "width": rect.width, "scale": scale,
                          "negative_cases": 4, "between_glyphs": True}))


def run(work, args):
    path = work / "legacy.pdf"
    fixture(path, args.font)
    cfg, prepared, docs, page, formula, comps = parse_line(path, work, args.native)
    protected = "".join(c.char_unicode for c in formula.pdf_character).strip()
    prose = "".join(
        c.char_unicode
        for comp in comps if comp.pdf_same_style_characters
        for c in comp.pdf_same_style_characters.pdf_character
    )
    assert protected == ("i2" if args.baseline else "xi2"), protected
    assert prose == "The measured quantity" + ("x" if args.baseline else "") + "is positive.", prose
    scale = 0.85
    relocated = TypesettingUnit(formular=formula).relocate(90, 740, scale)
    moved, _, _ = relocated.render()
    original = formula.pdf_character
    assert len(moved) == len(original)
    for old, new in zip(original, moved, strict=True):
        assert old.pdf_character_id == new.pdf_character_id
        assert old.pdf_style.font_id == new.pdf_style.font_id
        assert math.isclose(old.pdf_style.font_size * scale, new.pdf_style.font_size)
        for attr in ("x", "y"):
            before = getattr(old.box, attr) - getattr(original[0].box, attr)
            after = getattr(new.box, attr) - getattr(moved[0].box, attr)
            assert math.isclose(before * scale, after, abs_tol=1e-6)
    # Render the protected glyphs alone into an actual PDF content stream.
    # A lost base cannot be disguised by a translation service echoing "x".
    page.pdf_paragraph = []
    page.pdf_character = moved
    with pymupdf.open(prepared) as pdf:
        PDFCreater(prepared, docs, cfg, {}).update_page_content_stream(False, page, pdf, cfg)
        trace = pdf[0].get_texttrace()
        rendered = "".join(chr(char[0]) for run in trace for char in run["chars"]).strip()
        assert rendered == protected, rendered
        if args.render:
            pdf[0].get_pixmap(
                matrix=pymupdf.Matrix(8, 8), clip=pymupdf.Rect(79, 72, 125, 121)
            ).save(args.render)
    print(json.dumps({
        "baseline": args.baseline, "font": next(f.name for f in page.pdf_font if f.font_id == "F1"),
        "to_unicode": False, "protected_and_rendered": rendered, "scale": scale,
        "relative_positions_preserved": True, "base_in_prose": "x" in prose,
    }))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--font", type=Path, required=True)
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--render", type=Path)
    parser.add_argument("--fraction-render", type=Path)
    options = parser.parse_args()
    if options.native and options.baseline:
        parser.error("--baseline and --native require separate runs")
    if not options.baseline:
        font_cases()
    with tempfile.TemporaryDirectory(prefix="pdf-legacy-") as directory:
        run(Path(directory), options)
    if not options.baseline:
        with tempfile.TemporaryDirectory(prefix="pdf-fraction-") as directory:
            fraction(Path(directory), options)
