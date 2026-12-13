"""Batch adapters for the pinned BabelDOC intermediate representation."""
import ctypes as ct
import re

import numpy as np


def enable(core):
    try:
        flow = core.dll.math_flow_v1
        draw = core.dll.math_draw_v1
    except AttributeError:
        return
    flow.argtypes = (ct.c_uint32, ct.c_void_p, ct.c_size_t)
    flow.restype = ct.c_int
    draw.argtypes = (ct.c_char_p, ct.c_size_t, ct.c_size_t, ct.c_void_p,
                     ct.c_size_t, ct.c_void_p, ct.c_size_t)
    draw.restype = ct.c_size_t
    core.flow_counts = dict(pages=0, lines=0, written=0)


def group_page(core, finder, page, index, layouts):
    from babeldoc.format.pdf.document_il.midend import paragraph_finder as p

    chars = page.pdf_character
    if not 0 < len(chars) <= 100000:
        return None
    assigned = core.assign_layouts(page)
    regions, objects, labels, rows = {}, {}, [], []
    for i, char in enumerate(chars):
        match = assigned[i] if assigned else None
        if match is None:
            layout = p.get_character_layout(char, index, layouts)
            char.formula_layout_id = p.is_character_in_formula_layout(char, page, index, layouts)
        else:
            layout, char.formula_layout_id = match
        box = char.visual_bbox.box
        area = (box.x2 - box.x) * (box.y2 - box.y)
        region = flags = 0
        if p.is_text_layout(layout) and not finder.is_isolated_formula(char):
            region = regions.setdefault(layout.id, len(regions) + 1)
            value = char.char_unicode
            flags = int(value in p.HEIGHT_NOT_USFUL_CHAR_IN_CHAR)
            if value and p.SPACE_REGEX.match(value):
                flags |= 2
        rows.append((region, objects.setdefault(char.xobj_id, len(objects)), area, flags, 0))
        labels.append(layout)
    data = np.asarray(rows, dtype=np.float64)
    if not core.dll.math_flow_v1(1, data.ctypes.data, len(chars)):
        return None
    groups, skipped = [], []
    for char, layout, (region, _, _, _, split) in zip(chars, labels, data.tolist(), strict=True):
        if not region:
            skipped.append(char)
            continue
        if split:
            groups.append(p.PdfParagraph(pdf_paragraph_composition=[], layout_id=layout.id,
                                         debug_id=p.generate_base58_id(), layout_label=layout.name))
        groups[-1].pdf_paragraph_composition.append(p.PdfParagraphComposition(pdf_character=char))
    page.pdf_character = skipped
    core.flow_counts["pages"] += 1
    return groups


def classify(core, processor, chars, fonts, bullet):
    from babeldoc.format.pdf.document_il.midend import styles_and_formulas as s

    if not 0 < len(chars) <= 32768:
        return None
    bullet = bullet or s.is_bullet_point(chars[0])
    rows = []
    for char in chars:
        value = char.char_unicode
        box, visual = char.box, char.visual_bbox.box
        fixed = (char.formula_layout_id or char.pdf_style.font_id in fonts or char.vertical
                 or box.x > visual.x2 or box.x2 < visual.x
                 or box.y > visual.y2 or box.y2 < visual.y)
        flags = int(bool(fixed))
        if not fixed:
            args = (value, processor.font_mapper, processor.translation_config)
            if s.is_formulas_start_char(*args):
                flags |= 6
            elif value is None or value.startswith(','):
                flags |= 4
        if value and value.isspace():
            flags |= 8
        if value == " ":
            flags |= 16
        rows.append((char.pdf_style.font_size, flags, bool(bullet), 0, 0))
    data = np.asarray(rows, dtype=np.float64)
    if not core.dll.math_flow_v1(2, data.ctypes.data, len(rows)):
        return None
    core.flow_counts["lines"] += 1
    return [(c, bool(tag & 1), bool(tag & 2))
            for c, tag in zip(chars, data[:, 4].astype(int).tolist(), strict=True)], bullet


# Only repeatable color / graphics-state selections can be shared by a run.
_STATE = re.compile(r"\s*(?:/[A-Za-z0-9_.+-]+\s+gs\s+)?(?:[0-9.]+\s+g\s*)?")


def simple_state(ops):
    return not ops or (len(ops) <= 128 and _STATE.fullmatch(ops.strip() + " ") is not None)


def write_units(core, units, context, page_op, objects):
    from babeldoc.format.pdf.document_il.backend.pdf_creater import CharacterRenderUnit

    pending = []
    key = None
    buffer = ct.create_string_buffer(8192 * 96 + 256)

    def flush():
        if not pending:
            return
        font, size, width, state = key
        name = font.encode()
        rows = np.asarray([(size, u.char.box.x, u.char.box.y, u.char.pdf_character_id)
                           for u in pending], dtype=np.float64)
        length = core.dll.math_draw_v1(name, len(name), width, rows.ctypes.data,
                                       len(rows), buffer, len(buffer))
        if length:
            if state:
                page_op.append(b"q " + state.encode() + b" \n")
            page_op.append(buffer[:length])
            if state:
                page_op.append(b" Q \n")
            core.flow_counts["written"] += len(rows)
        else:
            for u in pending:
                u.render(page_op, context)
        pending.clear()

    for unit in units:
        current = None
        if (type(unit) is CharacterRenderUnit and unit.xobj_id not in objects
                and unit.xobj_id not in context.xobj_encoding_length_map
                and unit.xobj_id not in context.xobj_available_fonts):
            c = unit.char
            if not c.vertical and c.char_unicode != "\n" and c.pdf_character_id is not None:
                style = c.pdf_style
                font = style.font_id
                state = style.graphic_state
                width = context.page_encoding_length_map.get(font)
                ops = (state.passthrough_per_char_instruction if state else '') or ''
                if (width and font and simple_state(ops)
                        and (not context.check_font_exists or font in context.available_font_list)):
                    current = font, style.font_size, width, ops
        if current != key or len(pending) == 8192:
            flush()
            key = current
        if current is None:
            unit.render(objects.get(unit.xobj_id, page_op), context)
        else:
            pending.append(unit)
    flush()
