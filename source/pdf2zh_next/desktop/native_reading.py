"""Adapt the pinned paragraph IL to native line and text decisions."""

import ctypes as ct
import re
import unicodedata
from collections import defaultdict

_BODY = {"plain text", "text", "paragraph", "paragraph_hybrid", "content"}
_LEFT = re.compile(r"(?<![\w-])([a-zA-Z]{2,32})-$")
_RIGHT = re.compile(r"^([a-z]{2,32})(?![\w-])")
_NO_EDIT = re.compile(r"(?:https?://|www\.|@|<code|\x60)", re.I)


def plain_layout(cfg, page, doc):
    """Avoid a raster and a model call only when the text covers a simple page."""
    core = getattr(cfg, "native_math", None)
    if (
        not core
        or not core.allow_vector
        or cfg.debug
        or cfg.ocr_workaround
        or cfg.table_model
    ):
        return None
    chars = page.pdf_character
    if (
        not 64 <= len(chars) <= 20000
        or page.pdf_xobject
        or page.pdf_figure
        or page.pdf_form
        or page.pdf_rectangle
        or page.pdf_curve
        or page.page_layout
        or page.pdf_paragraph
    ):
        return None
    import numpy as np
    from babeldoc.format.pdf.document_il import il_version_1 as il

    try:
        first = chars[0].pdf_style.font_id
        if any(
            c.vertical
            or c.pdf_style.font_id != first
            or c.xobj_id not in (0, -1, None)
            or not c.char_unicode
            or not c.char_unicode.isascii()
            or not (
                c.char_unicode.isalpha()
                or c.char_unicode.isdigit()
                or c.char_unicode in " ,.:;!?'-()\""
            )
            for c in chars
        ):
            return None
        if not any(
            f.font_id == first
            and not re.search(
                "math|symbol|dingbat|courier|mono|cmmi|cmex|cmsy", f.name or "", re.I
            )
            for f in page.pdf_font
        ):
            return None
        pdf = doc[page.page_number]
        if (
            pdf.rotation
            or pdf.get_images()
            or pdf.get_drawings()
            or pdf.get_image_info()
        ):
            return None
        data = np.array(
            [
                (b.x, b.y, b.x2, b.y2, c.pdf_style.font_size, c.char_unicode.isalpha())
                for c in chars
                for b in (c.box,)
            ],
            dtype=np.float64,
        )
        out = np.zeros((200, 4), dtype=np.float64)
        n = core.dll.math_plain_v1(data.ctypes.data, len(chars), out.ctypes.data)
        if not 0 < n <= 200:
            return None
        result = [
            il.PageLayout(id=i + 1, box=il.Box(*box), conf=1.0, class_name="plain text")
            for i, box in enumerate(out[:n].tolist())
        ]
        core.vector_pages += 1
        return result
    except (
        ArithmeticError,
        AttributeError,
        IndexError,
        TypeError,
        ValueError,
        RuntimeError,
    ):
        return None


def vision_pages(cfg, pages, doc, progress):
    """Keep page order in docs; run the detector on the residual pages only."""
    residual = []
    for page in pages:
        cfg.raise_if_cancelled()
        proposed = plain_layout(cfg, page, doc)
        if proposed is None:
            residual.append(page)
        else:
            page.page_layout = proposed
            progress.advance(1)
    return residual


def _row(char, fonts):
    b = char.visual_bbox.box
    s = char.char_unicode or ""
    kind = 0
    if char.vertical or char.formula_layout_id or char.pdf_style.font_id in fonts:
        kind = -1
    elif s.isalpha():
        kind = -1 if unicodedata.bidirectional(s[0]) in ("R", "AL") else 1
    return (
        b.x,
        b.y,
        b.x2,
        b.y2,
        (char.box.y + char.box.y2) / 2,
        char.pdf_style.font_size,
        kind,
    )


def lines(core, paragraph, fonts, gaps):
    import numpy as np

    parts = paragraph.pdf_paragraph_composition
    if paragraph.vertical or not 0 < len(parts) <= 65536:
        return None
    chars = [part.pdf_character for part in parts]
    try:
        data = np.array([_row(c, fonts) for c in chars], dtype=np.float64)
        keys = {}
        metrics = np.array(
            [
                (
                    c.box.x,
                    c.box.x2,
                    keys.setdefault(c.pdf_style.font_id, len(keys) + 1)
                    if c.char_unicode
                    and c.char_unicode.isascii()
                    and c.char_unicode.isalpha()
                    else 0,
                )
                for c in chars
            ],
            dtype=np.float64,
        )
    except (AttributeError, ArithmeticError, TypeError, ValueError):
        return None
    labels = np.empty((len(parts), 2), dtype=np.uint32)
    status = core.dll.math_lines_v1(
        data.ctypes.data,
        metrics.ctypes.data,
        len(parts),
        paragraph.layout_label in _BODY,
        labels.ctypes.data,
    )
    if status < 0:
        return None
    results = [defaultdict(list) for _ in range(2 if status & 2 else 1)]
    for char, (line, column) in zip(chars, labels.tolist(), strict=True):
        results[column & 1][line].append(char)
        if column & 2:
            gaps.add(id(char))
    core.line_blocks += 1
    core.line_glyphs += len(chars)
    core.dense_blocks += status & 1
    core.column_blocks += int(bool(status & 2))
    return [[rows[k] for k in sorted(rows)] for rows in results]


def plan_lines(finder, paragraph, fonts, new_id, gaps):
    cfg = finder.translation_config
    core = getattr(cfg, "native_math", None)
    if not core or cfg.ocr_workaround:
        return None
    groups = lines(core, paragraph, fonts, gaps)
    if not groups:
        return None
    result = []
    for i, group in enumerate(groups):
        p = (
            paragraph
            if not i
            else type(paragraph)(
                layout_id=paragraph.layout_id,
                layout_label=paragraph.layout_label,
                debug_id=new_id(),
            )
        )
        p.pdf_paragraph_composition = [finder.create_line(chars) for chars in group]
        finder.update_paragraph_data(p)
        result.append(p)
    return result


def prepare_words(cfg, document):
    """Record only real line-end joins before the line IL becomes style runs."""
    core = getattr(cfg, "native_math", None)
    if core is None:
        return
    core.word_repairs.clear()
    core.bylines.clear()
    core.matrix_text = False
    if cfg.ocr_workaround or (cfg.lang_in or "").lower() != "en":
        return
    matrices = determinants = 0
    corpus, candidates, total = [], [], 0
    for page in document.page:
        for p in page.pdf_paragraph:
            text = p.unicode
            if not text or p.vertical or _NO_EDIT.search(text):
                continue
            total += len(text)
            if total > 8_388_608:
                return
            corpus.append(text)
            matrices += len(re.findall(r"\b(?:matrix|matrices)\b", text, re.I))
            determinants += len(re.findall(r"\bdeterminants?\b", text, re.I))
            if "- " not in text:
                continue
            parts = p.pdf_paragraph_composition
            for j in range(1, len(parts)):
                a, b = parts[j - 1].pdf_line, parts[j].pdf_line
                if not a or not b or b.box.x >= a.box.x2 or b.box.y >= a.box.y:
                    continue
                last, first = a.pdf_character[-1], b.pdf_character[0]
                if (
                    last.char_unicode != "-"
                    or last.formula_layout_id
                    or first.formula_layout_id
                ):
                    continue
                if (
                    not last.pdf_style
                    or not first.pdf_style
                    or last.pdf_style.font_id != first.pdf_style.font_id
                ):
                    continue
                m = _LEFT.search(
                    "".join(c.char_unicode or "" for c in a.pdf_character[-34:])
                )
                r = _RIGHT.match(
                    "".join(c.char_unicode or "" for c in b.pdf_character[:33])
                )
                if m and r:
                    left, right = m[1], r[1]
                    key = f"{left}- {right}"
                    if text.count(key) == 1:
                        candidates.append((p, key))
                        if len(candidates) > 16384:
                            return
    core.matrix_text = matrices >= 3 and determinants >= 3
    # Confirm a byline against an independent initial + surname citation.
    # This keeps uppercase author names and their original footnote marks
    # together. Do not infer a name solely from capitalization.
    if document.page and document.page[0].page_number == 0:
        citations = set()
        for text in corpus:
            citations.update(re.findall(r"\b([A-Z])\. ([A-Z][a-z]{3,})\b", text))
        for p in document.page[0].pdf_paragraph[:12]:
            if p.layout_label not in _BODY or not p.unicode:
                continue
            match = re.fullmatch(
                r"([A-Z])(?:\.|[A-Z]{2,}) ([A-Z]{4,})[†‡*]?", p.unicode
            )
            if match and (match[1], match[2].capitalize()) in citations:
                core.bylines.add(id(p))
    if not candidates:
        return
    src = "\n".join(corpus).encode("utf8")
    words = "\n".join(key.replace(" ", "") for _, key in candidates).encode("ascii")
    decisions = (ct.c_ubyte * len(candidates))()
    if core.dll.math_wrap_words_v1(
        src, len(src), words, len(words), decisions, len(decisions)
    ):
        return
    for (p, key), code in zip(candidates, decisions, strict=True):
        if not code:
            continue
        new = key.replace("- ", "" if code == 1 else "-")
        core.word_repairs.setdefault(id(p), []).append((key, new))
        p.unicode = p.unicode.replace(key, new, 1)
        core.joined_words += int(code == 1)
        core.hard_hyphens += int(code == 2)


def keep_byline(translator, paragraph):
    cfg = translator.translation_config
    core = getattr(cfg, "native_math", None)
    return (
        core is not None
        and id(paragraph) in core.bylines
        and not translator._cached_glossaries
        and not getattr(cfg, "custom_system_prompt", None)
    )


def normalize_input(core, paragraph, source):
    if not core or source.original_placeholder_tokens:
        return
    for old, new in core.word_repairs.get(id(paragraph), ()):
        if source.unicode.count(old) == 1:
            source.unicode = source.unicode.replace(old, new, 1)


def refine_output(translator, source, output):
    cfg = translator.translation_config
    core = getattr(cfg, "native_math", None)
    if (
        not core
        or not any(
            w in output
            for w in (
                "柠檬",
                "柠ma",
                "Lemma",
                "决定因素",
                "决定性因素",
                "三重产品",
                "理论",
                "产品",
            )
        )
        or getattr(translator, "_cached_glossaries", None)
        or getattr(cfg, "custom_system_prompt", None)
        or (cfg.lang_in or "").lower() != "en"
        or (cfg.lang_out or "").lower() not in ("zh-cn", "zh-hans")
        or source.original_placeholder_tokens
        or "<" in output
        or _NO_EDIT.search(output)
        or len(output) > 65536
        or len(source.unicode) > 65536
    ):
        return output
    src = source.unicode.encode("utf8")
    raw = output.encode("utf8")
    dst = ct.create_string_buffer(raw, len(raw) * 2 + 1)
    n = core.dll.math_correct_zh_v1(
        src, len(src), dst, len(raw), len(dst), core.matrix_text
    )
    if n > 0:
        core.corrected += 1
        return dst.raw[:n].decode("utf8")
    return output


def ordered_results(items, count):
    """Validate a whole batch before mutating a single paragraph."""
    if not isinstance(items, list) or len(items) != count:
        raise ValueError("Incomplete translation batch")
    by_id = {}
    for item in items:
        if not isinstance(item, dict):
            raise ValueError("Expected translation object")
        key = item.get("id")
        if isinstance(key, str) and re.fullmatch(r"0|[1-9][0-9]{0,8}", key):
            key = int(key)
        if type(key) is not int or not 0 <= key < count or key in by_id:
            raise ValueError("Unexpected or duplicate paragraph ID")
        by_id[key] = item.get("output", item.get("input"))
    return by_id
