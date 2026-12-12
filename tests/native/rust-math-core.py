"""Run with a staged Rust preview's Python and site-packages, using a test home."""

import json
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
from pdf2zh_next.desktop import native_engine as native


def clusters():
    from sklearn.cluster import DBSCAN

    rng = np.random.default_rng(260912)
    cases = [
        (rng.normal(size=(n, dims)), eps)
        for dims in (1, 2)
        for n in (1, 4, 12, 37, 90, 251)
        for eps in (0.001, 0.05, 0.2, 0.5, 1.25)
    ]
    # Include a negative-stride view and duplicates.
    cases.append(
        (np.array([[0.0, 3.0], [0.0, 0.0], [0.0, 3.0], [2.0, 2.0]])[::-1], 3.0)
    )
    cases.append((np.array([[1.0], [0.0], [1.5], [0.5], [8.0]]), 0.5))
    samples = []
    for points, eps in cases:
        metric = "manhattan" if points.shape[1] == 2 else "euclidean"
        samples.append(
            DBSCAN(eps=eps, min_samples=1, metric=metric).fit(points).labels_
        )
    with patch.object(
        DBSCAN, "fit", side_effect=AssertionError("DLL silently fell back")
    ):
        for (points, eps), expected in zip(cases, samples, strict=True):
            assert np.array_equal(native.line_clusters(points, eps), expected)
    with patch.object(native, "_load", return_value=None):
        assert np.array_equal(native.line_clusters(*cases[-1]), samples[-1])
    return len(cases)


def math_breaks(core):
    from babeldoc.format.pdf.document_il.midend.styles_and_formulas import (
        StylesAndFormulas,
    )

    def glyph(ch, font):
        return SimpleNamespace(char_unicode=ch, pdf_style=SimpleNamespace(font_id=font))

    chars = [glyph(ch, "cmmi") for ch in "x1,x2,...,xn"]
    assert core.split(chars, {"cmmi"}) == [(chars, None)]
    separator = glyph(",", "body")
    text = [glyph(ch, "body") for ch in "(a,b)"]
    assert core.split(chars + [separator] + text, {"cmmi"}) == [
        (chars, separator),
        (text, None),
    ]
    assert len(core.split(chars, set())) == 4
    # CIDs used in legacy TeX PDFs must behave just like literal brackets.
    cid = [glyph(c, "body") for c in ["(cid:8)", "a", ",", "b", "(cid:9)"]]
    assert core.split(cid, set()) == [(cid, None)]

    styles = object.__new__(StylesAndFormulas)
    styles._native_fonts = ({"cmmi"}, {})
    dots = SimpleNamespace(
        pdf_character=[glyph(".", "cmmi") for _ in range(96)], is_corner_mark=False
    )
    comp = SimpleNamespace(pdf_formula=dots)
    paragraph = SimpleNamespace(xobj_id=-1, pdf_paragraph_composition=[comp])
    styles.process_translatable_formulas(SimpleNamespace(pdf_paragraph=[paragraph]))
    assert paragraph.pdf_paragraph_composition == [comp]
    assert len(comp.pdf_formula.pdf_character) == 96


def restore(core):
    import re

    from babeldoc.format.pdf.document_il.il_version_1 import PdfFormula
    from babeldoc.format.pdf.document_il.midend.il_translator import (
        FormulaPlaceholder,
        ILTranslator,
        ParagraphTranslateTracker,
    )

    il = object.__new__(ILTranslator)
    il.translation_config = SimpleNamespace(native_math=core)
    il._formula_placeholder_pattern = re.compile(r"{\s*v\s*\d+\s*}", re.IGNORECASE)
    il._style_left_placeholder_pattern = re.compile(r"<style[^>]+>")
    il._style_right_placeholder_pattern = re.compile(r"</style>")
    marks = [
        FormulaPlaceholder(i, PdfFormula(), f"{{v{i}}}", rf"{{\s*v\s*{i}\s*}}")
        for i in (1, 2)
    ]
    source = il.TranslateInput("if {v1} then {v2}", marks)
    p = SimpleNamespace(
        unicode="original", pdf_paragraph_composition=[], pdf_style=None
    )
    tracker = ParagraphTranslateTracker()
    tracker.new_llm_translate_tracker()
    for invalid in ("遗漏{v1}", "重复{v1}{v1}{v2}", "替换{v1}{v3}"):
        try:
            il.post_translate_paragraph(p, tracker, source, invalid)
        except ValueError as exc:
            assert "Formula placeholders" in str(exc)
        else:
            raise AssertionError("malformed provider result accepted")
        assert p.unicode == "original" and not p.pdf_paragraph_composition
    assert il.post_translate_paragraph(p, tracker, source, "若{ V 2 }，则{v1}。")
    assert p.pdf_paragraph_composition[1].pdf_formula is marks[1].formula
    assert p.pdf_paragraph_composition[3].pdf_formula is marks[0].formula
    assert core.parsed == 1


def cache(core):
    from babeldoc.docvision.base_doclayout import YoloResult

    class Model:
        _names = ("title", "equation")
        calls = 0

        def predict(self, image):
            self.calls += 1
            boxes = np.array(
                [[0.125, 1, 5, 7, 0.75, 0], [5, 4, 6, 8, 0.88, 1]], dtype=np.float32
            )
            return [YoloResult(self._names, boxes_data=boxes)]

    model = Model()
    with tempfile.TemporaryDirectory(prefix="layout-") as temp:
        folder = Path(temp) / "排版"
        folder.mkdir()

        def predict(image):
            result = core.predict(model, str(folder).encode(), image)[0]
            return np.array([(*b.xyxy, b.conf, b.cls) for b in result.boxes])

        page = np.zeros((8, 8, 3), dtype=np.uint8)[:, :, ::-1]
        data = predict(page)
        assert np.array_equal(data, predict(page)) and model.calls == 1
        (path,) = folder.glob("*.boxes")
        path.write_bytes(b"truncated")
        assert np.array_equal(data, predict(page)) and model.calls == 2
        page[0, 0, 0] = 1
        predict(page)
        assert model.calls == 3
        predict(page)
        assert model.calls == 3
        predict(page.copy())  # non-BabelDOC memory layout
        assert model.calls == 4
        assert (core.hits, core.misses) == (2, 3)
        assert not list(folder.glob("*.part"))


if __name__ == "__main__":
    start = time.perf_counter()
    dll = native._load()
    assert dll, "This check needs the actual Rust core"
    core = native.Core(dll)
    count = clusters()
    math_breaks(core)
    restore(core)
    cache(core)
    print(
        json.dumps(
            {
                "clustering_equivalence": count,
                "layout_hits": core.hits,
                "layout_misses": core.misses,
                "fallback": "passed",
                "seconds": time.perf_counter() - start,
                "python": sys.version.split()[0],
            }
        )
    )
