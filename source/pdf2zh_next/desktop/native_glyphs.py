"""Batch horizontal TeX glyphs once per page, keeping font decoding local."""

from array import array


class PageGlyphs:
    def __init__(self, core, fallback):
        self.core = core
        self.fallback = fallback
        self.runs = {}

    def measure(self, events, resources):
        from babeldoc.format.pdf.new_parser.active_direct_font_backend import (
            ActiveSimpleRuntimeFontBackend,
        )
        from babeldoc.format.pdf.new_parser.active_direct_font_backend import (
            ActiveType3RuntimeFontBackend,
        )
        from babeldoc.format.pdf.new_parser.interpreter import TextRunEvent
        from babeldoc.format.pdf.new_parser.state import multiply_matrices

        commands, tokens = array("d"), array("d")
        planned, fonts = {}, {}
        glyph_count = 0
        for event in events:
            if not isinstance(event, TextRunEvent) or not event.font_name:
                continue
            key = (event.xobject_path, event.font_name)
            if key not in fonts:
                font = resources.get_font(*key)
                if type(getattr(font, "backend", None)) not in (
                    ActiveSimpleRuntimeFontBackend,
                    ActiveType3RuntimeFontBackend,
                ):
                    fonts[key] = None
                else:
                    fonts[key] = font, font.get_descent(), {}
            face = fonts[key]
            if face is None:
                continue
            font, descent, metrics = face
            matrix = multiply_matrices(event.text_matrix, event.ctm)
            start = len(tokens)
            ids = bytearray()
            for part in event.segments:
                if isinstance(part, bytes):
                    if len(tokens) // 2 + len(part) > 131072:
                        return
                    ids.extend(part)
                    for cid in part:
                        if cid not in metrics:
                            metrics[cid] = (
                                font.char_width(cid),
                                font.unicode_text(cid, f"(cid:{cid})"),
                            )
                        tokens.append(cid)
                        tokens.append(metrics[cid][0])
                elif isinstance(part, float):
                    tokens.append(-1)
                    tokens.append(part)
                else:
                    return
                if len(tokens) > 262144:
                    return
            commands.extend(
                (
                    *matrix,
                    *event.line_matrix,
                    event.font_size,
                    event.horizontal_scaling * 0.01,
                    event.char_spacing,
                    event.word_spacing,
                    event.rise,
                    descent,
                    (len(tokens) - start) // 2,
                )
            )
            planned[id(event)] = (face, matrix, ids, glyph_count)
            glyph_count += len(ids)
            if len(planned) > 32768:
                return
        if glyph_count == 0:
            return
        self.output = array("d", [0.0]) * (len(tokens) // 2 * 7)
        count = self.core.dll.math_glyphs_v1(
            commands.buffer_info()[0],
            len(planned),
            tokens.buffer_info()[0],
            len(tokens) // 2,
            self.output.buffer_info()[0],
        )
        if count == glyph_count:
            self.runs = planned

    def position_text_run(self, event, resource_bundle, *, xobj_id):
        from babeldoc.format.pdf.awlt_char import AWLTChar
        from babeldoc.format.pdf.new_parser.bridge_types import GraphicStateSnapshot

        plan = self.runs.get(id(event))
        if plan is None:
            self.core.fallback_runs += 1
            return self.fallback.position_text_run(
                event, resource_bundle, xobj_id=xobj_id
            )
        (font, descent, metrics), matrix, ids, index = plan
        if font.get_descent() != descent:
            self.core.fallback_runs += 1
            return self.fallback.position_text_run(
                event, resource_bundle, xobj_id=xobj_id
            )

        # Populate the locked AWLTChar carrier without running a second layout
        # pass in its constructor. set_bbox also fills width and height.
        a, b, c, d = matrix[:4]
        upright = a * d * (event.horizontal_scaling * 0.01) > 0 and b * c <= 0
        font_id = font.font_id_temp or event.font_name
        state = GraphicStateSnapshot()
        chars = []
        for i, cid in enumerate(ids, index):
            tx, ty, advance, x0, y0, x1, y1 = self.output[7 * i : 7 * i + 7]
            char = AWLTChar.__new__(AWLTChar)
            char.cid = cid
            char.font = font
            char.fontname = font.fontname
            char._text = metrics[cid][1]
            char.matrix = (a, b, c, d, tx, ty)
            char.ncs = None
            char.graphicstate = state
            char.xobj_id = xobj_id
            char.adv = advance
            char.aw_font_id = font_id
            char.render_order = 0
            char.render_mode = event.render_mode
            char.upright = upright
            char.set_bbox((x0, y0, x1, y1))
            char.size = char.width if a == 0 else char.height
            chars.append(char)
        self.core.glyphs += len(chars)
        return chars


def positioner(core, fallback, events, resources):
    if core is None:
        return fallback
    from babeldoc.format.pdf.new_parser.text_positioning import NativeTextRunPositioner

    if type(fallback) is not NativeTextRunPositioner:
        return fallback
    page = PageGlyphs(core, fallback)
    try:
        page.measure(events, resources)
    except (
        ArithmeticError,
        AttributeError,
        IndexError,
        TypeError,
        ValueError,
        KeyError,
    ):
        # A malformed or unsupported run must retain the original behavior.
        page.runs.clear()
    return page
