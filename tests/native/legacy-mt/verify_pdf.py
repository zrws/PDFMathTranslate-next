"""Out-of-band differential checks for an isolated replay process."""

import math
import time
from collections import Counter

from babeldoc.format.pdf.new_parser.tokenizer import ContentStreamTokenizer
from pdf2zh_next.desktop import native_pdf
from pdf2zh_next.desktop.native_glyphs import PageGlyphs

checks = Counter()


def _equal(left, right):
    return all(
        math.isclose(a, b, rel_tol=0, abs_tol=1e-6)
        for a, b in zip(left, right, strict=True)
    )


def install():
    original = PageGlyphs.position_text_run
    prepare = native_pdf.prepare
    layout = native_pdf.Paragraph.layout
    operations = native_pdf.content_operations

    def verify_stream(data):
        result = operations(data)
        if result is not None and data:
            assert result == ContentStreamTokenizer(data).iter_operations()
            checks["operations"] += len(result)
        return result

    def verify_run(self, event, resource_bundle, *, xobj_id):
        result = original(self, event, resource_bundle, xobj_id=xobj_id)
        reference = self.fallback.position_text_run(
            event, resource_bundle, xobj_id=xobj_id
        )
        for a, b in zip(result, reference, strict=True):
            for field in (
                "cid",
                "font",
                "fontname",
                "_text",
                "aw_font_id",
                "upright",
                "render_mode",
                "xobj_id",
            ):
                assert getattr(a, field) == getattr(b, field), field
            assert _equal(
                (*a.matrix, *a.bbox, a.adv, a.size), (*b.matrix, *b.bbox, b.adv, b.size)
            )
        checks["glyphs"] += len(result)
        return result

    def track(typesetter, units):
        start = time.perf_counter()
        result = prepare(typesetter, units)
        checks["rust_layout_s"] += time.perf_counter() - start
        if result is not None:
            result.ref = typesetter._layout_typesetting_units
        return result

    def verify_layout(self, box, scale, line_skip, paragraph, english, apply):
        start = time.perf_counter()
        result = layout(self, box, scale, line_skip, paragraph, english, apply)
        checks["rust_layout_s"] += time.perf_counter() - start
        if result is None:
            return None
        start = time.perf_counter()
        expected, fits = self.ref(self.units, box, scale, line_skip, paragraph, english)
        checks["python_layout_s"] += time.perf_counter() - start
        # The engine catches Exception on trial scales. Record failures outside
        # the try block in the engine, then fail the benchmark at end of file.
        checks["layouts"] += 1
        if fits != result[1]:
            checks["bad_fit"] += 1
        elif fits and apply:
            if len(result[0]) != len(expected):
                checks["bad_length"] += 1
            space = self.font.char_lengths("你", self.size * scale)[0] * 0.5
            prev = None
            offset = 0
            for a, b in zip(result[0], expected, strict=False):
                delta = a.box.x - b.box.x
                if delta > 1e-6:
                    checks["shifted"] += 1
                if (
                    not _equal(
                        (a.box.y, a.box.x2 - a.box.x, a.box.y2),
                        (b.box.y, b.box.x2 - b.box.x, b.box.y2),
                    )
                    or delta < -1e-6
                    or (delta > 1e-6 and a.box.x2 > max(box.x2, b.box.x2) + 1e-6)
                ):
                    checks["bad_position"] += 1
                if prev is None or a.box.x < prev.box.x - 1e-6:
                    offset = 0
                if delta > offset + 1e-6:
                    if (
                        prev is None
                        or delta - offset > space * 0.32 + 1e-6
                        or not (
                            prev.formular
                            and a.is_cjk_char
                            or a.formular
                            and prev.is_cjk_char
                        )
                    ):
                        checks["bad_gap"] += 1
                    checks["spaced_boundaries"] += 1
                prev = a
                offset = delta
                checks["placed"] += 1
        return result

    native_pdf.content_operations = verify_stream
    PageGlyphs.position_text_run = verify_run
    native_pdf.prepare = track
    native_pdf.Paragraph.layout = verify_layout


def finish(core):
    result = dict(checks)
    print("PDF differential", result, flush=True)
    assert not any(name.startswith("bad_") for name in result)
    for k in ("glyphs", "layouts", "placed", "operations"):
        assert result[k] == getattr(core, k) > 0, k
    assert not (core.fallback_streams or core.fallback_runs or core.fallback_layouts)
    checks.clear()
    return result
