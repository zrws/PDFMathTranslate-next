"""Task-scoped adapters for native content streams and paragraph geometry."""

import ctypes as ct
import struct
from contextlib import contextmanager
from contextvars import ContextVar

_active = ContextVar("pdfmath_parser", default=None)


@contextmanager
def parsing(core):
    token = _active.set(core)
    try:
        yield
    finally:
        _active.reset(token)


def content_operations(data):
    """Return None on unsupported streams. Never forward a partial result."""
    core = _active.get()
    if core is None:
        return None
    if not data:
        return []
    if not isinstance(data, bytes) or len(data) > 8 << 20:
        core.fallback_streams += 1
        return None
    from babeldoc.format.pdf.new_parser.active_object_backend import (
        create_active_stream,
    )
    from babeldoc.format.pdf.new_parser.tokenizer import PdfKeyword
    from babeldoc.format.pdf.new_parser.tokenizer import PdfName
    from babeldoc.format.pdf.new_parser.tokenizer import PdfOperation
    from babeldoc.format.pdf.new_parser.tokenizer import PdfString

    capacity = min(len(data), 1 << 18)
    tape = (ct.c_uint32 * (capacity * 3))()
    strings = ct.create_string_buffer(len(data))
    count = core.dll.math_stream_v2(data, len(data), strings, tape, capacity)
    if not 0 <= count <= capacity:
        core.fallback_streams += 1
        return None

    operations, operands, stack = [], [], []
    for kind, start, end in struct.iter_unpack("<III", memoryview(tape)[: count * 3]):
        if kind == 0:
            operands.append(int(data[start:end]))
        elif kind == 1:
            operands.append(float(data[start:end]))
        elif kind == 2:
            operands.append(PdfName(data[start:end].decode("latin1")))
        elif kind in (3, 4):
            operands.append(PdfString(strings[start:end], kind == 4))
        elif kind in (5, 10):
            stack.append(operands)
            operands = []
        elif kind == 6:
            array, operands = operands, stack.pop()
            operands.append(array)
        elif kind == 11:
            entries, operands = operands, stack.pop()
            operands.append({entries[i].value: entries[i + 1] for i in range(0, len(entries), 2)})
        elif kind == 8:
            mask = {"IM": PdfKeyword("true"), "W": start, "H": end, "BPC": 1}
        elif kind == 9:
            image = create_active_stream(mask, data[start:end])
            operations.append(PdfOperation([image], "INLINE_IMAGE"))
        else:
            operations.append(PdfOperation(operands, data[start:end].decode("latin1")))
            operands = []
    core.streams += 1
    core.operations += len(operations)
    return operations


_DIGITS = frozenset("0123456789")


def _row(unit):
    value = unit.try_get_unicode()
    flags = (
        int(bool(unit.is_space))
        | int(bool(unit.can_break_line)) << 1
        | int(bool(unit.is_hung_punctuation)) << 2
        | int(bool(unit.is_cannot_appear_in_line_end_punctuation)) << 3
        | int(bool(unit.is_cjk_char)) << 4
        | int(bool(unit.mixed_character_blacklist or value == " ")) << 5
        | int(value in ("。", "！", "？", "；", "：", "，")) << 6
        | int(unit.formular is not None) << 7
        | int(not unit.formular and value in _DIGITS) << 8
        | int(not unit.formular and value in ("年", "月", "日")) << 9
    )
    formula = unit.formular
    return (
        unit.width,
        unit.height,
        formula.x_offset if formula else 0,
        formula.y_offset if formula else 0,
        flags,
        0,
    )


class Paragraph:
    """Measure once, then materialize only the final successful placement."""

    def __init__(self, core, typesetter, units):
        import numpy as np

        self.core = core
        self.units = units
        self.font = typesetter.font_mapper.base_font
        sizes = [unit.font_size for unit in units if unit.font_size]
        sizes.extend(
            unit.char.pdf_style.font_size
            for unit in units
            if unit.char and unit.char.pdf_style and unit.char.pdf_style.font_size
        )
        samples = np.asarray(sizes, dtype=np.float64)
        self.size = core.dll.math_font_mode_v1(samples.ctypes.data, len(samples))
        if not self.size:
            raise ValueError("unsupported font metrics")
        self.rows = np.array([_row(u) for u in units], dtype=np.float64)
        self.positions = np.zeros((len(units), 3), dtype=np.float64)
        self.text = [(i, u) for i, u in enumerate(units) if u.unicode]

    def layout(self, box, scale, line_skip, paragraph, english, apply):
        self.rows[:, 5] = self.rows[:, 0] * scale
        # PyMuPDF rounds glyph metrics at the requested point size. Compute
        # advances at that size to avoid shifting borderline wraps on retries.
        if scale != 1.0:
            for i, u in self.text:
                self.rows[i, 5] = u.font.char_lengths(u.unicode, u.font_size * scale)[0]
        space = self.font.char_lengths("你", self.size * scale)[0] * 0.5
        params = (ct.c_double * 9)(
            box.x,
            box.y,
            box.x2,
            box.y2,
            scale,
            line_skip,
            space,
            bool(paragraph.first_line_indent),
            bool(english),
        )
        status = self.core.dll.math_reflow_v1(
            self.rows.ctypes.data, len(self.units), params, self.positions.ctypes.data
        )
        if status < 0:
            self.core.fallback_layouts += 1
            return None
        self.core.layouts += 1
        if not status or not apply:
            return [], bool(status)
        placed = [
            unit.relocate(x, y, scale)
            for unit, (x, y, visible) in zip(
                self.units, self.positions.tolist(), strict=True
            )
            if visible
        ]
        self.core.placed += len(placed)
        return placed, True


def prepare(typesetter, units):
    core = getattr(typesetter.translation_config, "native_math", None)
    if core is None:
        return None
    if 0 < len(units) <= 65536:
        try:
            return Paragraph(core, typesetter, units)
        except (ArithmeticError, AttributeError, IndexError, TypeError, ValueError):
            pass
    core.fallback_layouts += 1
    return None
