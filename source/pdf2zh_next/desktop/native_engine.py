"""Optional native core for the locked BabelDOC worker. No global model mutation."""

import copy
import ctypes as ct
import functools
import hashlib
import logging
import os
from pathlib import Path

_LOG = logging.getLogger(__name__)
_MODEL_SHA = "fece9af02f618b603ff7921ccec6861d13e7e1f9830e091dfb7e8ad9311e5b21"
_MAX_ROWS = 512


@functools.lru_cache(maxsize=1)
def _load():
    path = Path(__file__).resolve().with_name("pdfmath_core.dll")
    if os.name != "nt" or not path.is_file() or path.is_symlink():
        return None
    try:
        dll = ct.CDLL(str(path), winmode=0x800)  # System32 for dependencies
        dll.math_breaks_v1.argtypes = (ct.c_void_p, ct.c_size_t)
        dll.math_breaks_v1.restype = ct.c_int
        dll.math_cluster_v1.argtypes = (
            ct.c_void_p,
            ct.c_size_t,
            ct.c_size_t,
            ct.c_double,
            ct.c_void_p,
        )
        dll.math_cluster_v1.restype = ct.c_int
        dll.math_tokens_v1.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
        )
        dll.math_tokens_v1.restype = ct.c_int
        dll.math_matrix_v1.argtypes = (ct.c_void_p, ct.c_size_t)
        dll.math_matrix_v1.restype = ct.c_int
        dll.math_assign_v1.argtypes = (
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
        )
        dll.math_assign_v1.restype = ct.c_int
        dll.math_enclose_v2.argtypes = (ct.c_void_p, ct.c_size_t)
        dll.math_enclose_v2.restype = ct.c_int
        dll.math_tensor_v1.argtypes = (
            ct.c_void_p,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_size_t,
        )
        dll.math_tensor_v1.restype = ct.c_int
        dll.math_tensor_plan_v2.argtypes = (
            ct.c_uint32,
            ct.c_uint32,
            ct.POINTER(ct.c_uint32),
        )
        dll.math_tensor_plan_v2.restype = ct.c_int
        dll.math_tensor_v2.argtypes = (
            ct.c_uint32,
            ct.c_uint32,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
        )
        dll.math_tensor_v2.restype = ct.c_int
        dll.math_detections_v1.argtypes = (
            ct.c_uint32,
            ct.c_uint32,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_uint32,
        )
        dll.math_detections_v1.restype = ct.c_int
        dll.math_term_zh_v1.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_ubyte,
            ct.c_void_p,
        )
        dll.math_term_zh_v1.restype = ct.c_size_t
        dll.math_fraction_v1.argtypes = (ct.c_void_p, ct.c_size_t)
        dll.math_fraction_v1.restype = ct.c_int
        dll.math_stream_v2.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_void_p,
            ct.c_size_t,
        )
        dll.math_stream_v2.restype = ct.c_int
        dll.math_font_mode_v1.argtypes = (ct.c_void_p, ct.c_size_t)
        dll.math_font_mode_v1.restype = ct.c_double
        dll.math_reflow_v1.argtypes = (
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_void_p,
        )
        dll.math_reflow_v1.restype = ct.c_int
        dll.math_glyphs_v1.argtypes = (
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_void_p,
        )
        dll.math_glyphs_v1.restype = ct.c_int
        dll.math_lines_v1.argtypes = (
            ct.c_void_p,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_ubyte,
            ct.c_void_p,
        )
        dll.math_lines_v1.restype = ct.c_int
        dll.math_plain_v1.argtypes = (ct.c_void_p, ct.c_size_t, ct.c_void_p)
        dll.math_plain_v1.restype = ct.c_int
        dll.math_wrap_words_v1.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_char_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
        )
        dll.math_wrap_words_v1.restype = ct.c_int
        dll.math_correct_zh_v1.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_size_t,
            ct.c_size_t,
            ct.c_ubyte,
        )
        dll.math_correct_zh_v1.restype = ct.c_int
        dll.layout_v1.argtypes = (
            ct.c_char_p,
            ct.c_size_t,
            ct.c_void_p,
            ct.c_uint32,
            ct.c_uint32,
            ct.c_void_p,
            ct.c_void_p,
            ct.c_int,
            ct.c_uint32,
        )
        dll.layout_v1.restype = ct.c_int
        return dll
    except (AttributeError, OSError):
        _LOG.warning("Native math engine unavailable, using BabelDOC defaults")
        return None


def line_clusters(points, eps):
    """Exact min_samples=1 components for the two locked fallback-line passes."""
    import numpy as np

    dll = _load()
    n, dims = points.shape
    if dll and 0 < n <= 4096 and dims in (1, 2):
        data = np.require(points, dtype=np.float64, requirements=["C", "A"])
        labels = np.empty(n, dtype=np.int32)
        if not dll.math_cluster_v1(data.ctypes.data, n, dims, eps, labels.ctypes.data):
            return labels
    from sklearn.cluster import DBSCAN

    metric = "manhattan" if dims == 2 else "euclidean"
    return DBSCAN(eps=eps, min_samples=1, metric=metric).fit(points).labels_


class Core:
    def __init__(self, dll):
        self.dll = dll
        self.hits = self.misses = self.protected = 0
        self.parsed = 0
        self.matrices = 0
        self.assigned = self.enclosed = self.rectangular = 0
        self.terms = 0
        self.streams = self.fallback_streams = self.operations = 0
        self.layouts = self.fallback_layouts = self.placed = 0
        self.glyphs = self.fallback_runs = 0
        self.line_blocks = self.line_glyphs = self.dense_blocks = self.column_blocks = 0
        self.joined_words = self.hard_hyphens = self.corrected = 0
        self.word_repairs = {}
        self.bylines = set()
        self.vector_pages = 0
        self.allow_vector = False
        self.matrix_text = False
        self.word_gaps = 0

    def math_term(self, text, context=0):
        """Only complete English runs. Use the caller's provider for every miss."""
        if not text or len(text) > 64 or not text.isascii():
            return None
        out = ct.create_string_buffer(128)
        n = self.dll.math_term_zh_v1(text.encode("ascii"), len(text), context, out)
        if n:
            self.terms += 1
            return out.raw[:n].decode("utf8")
        return None

    def plain_translation(self, engine, source, config, glossaries):
        # Keep proper paragraph context for all normal providers. Only a
        # segment-based engine can opt into separately handling math runs.
        if (
            glossaries
            or getattr(config, "custom_system_prompt", None)
            or source.original_placeholder_tokens
            or (config.lang_in or "").lower() != "en"
            or (config.lang_out or "").lower() not in ("zh-cn", "zh-hans")
        ):
            return None
        if not source.placeholders:
            return self.math_term(source.unicode.strip())
        translate_runs = getattr(engine, "translate_math_runs", None)
        if callable(translate_runs) and all(
            getattr(p, "placeholder", None) == "{v" + str(i) + "}"
            for i, p in enumerate(source.placeholders, 1)
        ):
            return translate_runs(source.unicode, self.math_term)
        return None

    def assign_layouts(self, page):
        """One call per page. Keep the reference R-tree for ambiguous matches."""
        import numpy as np
        from babeldoc.format.pdf.document_il.utils.layout_helper import Layout
        from babeldoc.format.pdf.document_il.utils.layout_helper import (
            native_layout_priority,
        )

        chars = page.pdf_character
        layouts = [r for r in page.page_layout if r.box]
        n, m = len(chars), len(layouts)
        if not 0 < n <= 100_000 or not 0 < m <= 2048 or n * m > 8_000_000:
            return None
        order = native_layout_priority()
        ranks = {v: i for i, v in reversed(list(enumerate(order)))}
        try:
            regions = np.asarray(
                [
                    (
                        r.box.x,
                        r.box.y,
                        r.box.x2,
                        r.box.y2,
                        ranks.get(r.class_name, len(order)),
                        r.class_name == "formula",
                    )
                    for r in layouts
                ],
                dtype=np.float64,
            )
            points = np.asarray(
                [
                    (v.x, v.y, v.x2, v.y2, b.x, b.y, b.x2, b.y2)
                    for c in chars
                    for v, b in [(c.visual_bbox.box, c.box)]
                ],
                dtype=np.float64,
            )
        except (AttributeError, TypeError, ValueError, OverflowError):
            return None
        pairs = np.empty((n, 2), dtype=np.int32)
        if self.dll.math_assign_v1(
            points.ctypes.data, n, regions.ctypes.data, m, pairs.ctypes.data
        ):
            return None
        labels = [Layout(r.id, r.class_name) for r in layouts] + [None]
        ids = [r.id for r in layouts] + [None]
        results = [None if i == -2 else (labels[i], ids[j]) for i, j in pairs.tolist()]
        self.assigned += n - results.count(None)
        return results

    def enclose(self, tagged, font_ids):
        """Protect matched punctuation in TeX arguments before grouping a line."""
        if (
            not font_ids
            or not 0 < len(tagged) <= 32768
            or (
                not any(
                    math and c.pdf_style and c.pdf_style.font_id in font_ids
                    for c, math, _ in tagged
                )
                and [c.char_unicode for c, _, _ in tagged[:3]] != ["m", "o", "d"]
            )
        ):
            return
        tags = bytearray(len(tagged))
        for i, (char, math, _) in enumerate(tagged):
            value = char.char_unicode or " "
            if value in ("(", ")", "[", "]"):
                tags[i] = ord(value)
            elif math and value == "≡":
                tags[i] = 4
            elif math and char.pdf_style and char.pdf_style.font_id in font_ids:
                tags[i] = 124 if value in ("|", "∣", "‖", "∥") else 2
            elif math and len(value) == 1 and value.isascii() and value.isdigit():
                tags[i] = 5
            elif len(value) == 1 and value.isascii() and value.isalpha():
                tags[i] = ord(value)
            elif any(c.isalpha() for c in value):
                tags[i] = 3
            elif math:
                tags[i] = 1
            elif len(value) == 1 and value in " ,;./+-:":
                tags[i] = ord(value)
            else:
                tags[i] = 3
        if self.dll.math_enclose_v2(
            (ct.c_ubyte * len(tags)).from_buffer(tags), len(tags)
        ):
            return
        for i, protect in enumerate(tags):
            char, math, corner = tagged[i]
            if protect and not math:
                tagged[i] = (char, True, corner)
                self.enclosed += 1

    def _infer(self, model, image):
        """CPU only. Preserve image scale and restore the square coordinate frame."""
        import cv2
        import numpy as np
        from babeldoc.docvision.base_doclayout import YoloResult
        from babeldoc.docvision.doclayout import OnnxModel

        if type(model) is not OnnxModel:
            return model.predict(image)
        h, w = image.shape[:2]
        if not 0 < min(h, w) <= max(h, w) <= 16384:
            return model.predict(image)

        plan = (ct.c_uint32 * 4)()
        if self.dll.math_tensor_plan_v2(w, h, plan) != 0:
            return model.predict(image)
        rw, rh, width, height = plan
        # The renderer exposes a negative-stride BGR view over packed RGB.
        # Resize the original RGB storage. Rust swaps planes while packing.
        pix = cv2.resize(image[:, :, ::-1], (rw, rh), interpolation=cv2.INTER_LINEAR)
        if (
            pix.dtype != np.uint8
            or not pix.flags.c_contiguous
            or pix.shape != (rh, rw, 3)
        ):
            return model.predict(image)
        data = np.empty((1, 3, height, width), dtype=np.float32)
        if self.dll.math_tensor_v2(
            w, h, pix.ctypes.data, pix.size, data.ctypes.data, data.size
        ):
            return model.predict(image)
        del pix
        rectangular = width != height
        try:
            pred = model.model.run(None, {"images": data})[0][0]
        except Exception:
            if not rectangular:
                raise
            _LOG.warning("Rectangular layout inference failed, retrying square input")
            return model.predict(image)
        del data
        if (
            pred.dtype != np.float32
            or pred.ndim != 2
            or pred.shape[1] != 6
            or not pred.flags.c_contiguous
            or not pred.flags.aligned
        ):
            return model.predict(image)
        boxes = np.empty((min(len(pred), _MAX_ROWS), 6), dtype=np.float32)
        n = self.dll.math_detections_v1(
            w,
            h,
            pred.ctypes.data,
            len(pred),
            boxes.ctypes.data,
            len(boxes),
            len(model._names),
        )
        if n < 0:
            return model.predict(image)
        self.rectangular += int(rectangular)
        return [YoloResult(names=model._names, boxes_data=boxes[:n])]

    def fraction(self, stroke, formula):
        """Resolve a zero-area rule using only its local glyph geometry."""
        import numpy as np

        if len(formula.pdf_character) > 32768:
            return None
        boxes = [stroke, formula.box]
        boxes.extend(
            char.visual_bbox.box
            for char in formula.pdf_character
            if (char.char_unicode or "").strip()
            and char.visual_bbox
            and char.visual_bbox.box
        )
        rows = np.asarray([(b.x, b.y, b.x2, b.y2) for b in boxes], dtype=np.float64)
        result = self.dll.math_fraction_v1(rows.ctypes.data, len(rows))
        return None if result < 0 else bool(result)

    def protect_matrices(self, page):
        """Only inspect table detections with dedicated TeX extension fonts."""
        import re

        import numpy as np

        tables = [p for p in page.page_layout if p.class_name == "table" and p.box]
        if not tables or len(tables) > 64 or len(page.pdf_character) > 100_000:
            return
        font_types = {}
        for font in page.pdf_font or ():
            name = (font.name or "").rsplit("+", 1)[-1].lower()
            if re.fullmatch(r"(?:cm|lm)ex\d+", name):
                font_types[font.font_id] = 2
            elif re.fullmatch(r"(?:cm|lm)(?:mi|sy|bsy|mib)\d+", name):
                font_types[font.font_id] = 1
        if 2 not in font_types.values():
            return
        for layout in tables:
            rect = layout.box
            width, height = rect.x2 - rect.x, rect.y2 - rect.y
            if width < 24 or height < 24:
                continue
            rows = []
            for char in page.pdf_character:
                b = char.visual_bbox.box
                x, y = (b.x + b.x2) / 2, (b.y + b.y2) / 2
                if not (rect.x <= x <= rect.x2 and rect.y <= y <= rect.y2):
                    continue
                if char.xobj_id not in (None, -1, 0) or not char.pdf_style:
                    break  # ambiguous font scope
                kind = font_types.get(char.pdf_style.font_id, 0)
                if not kind and any(c.isalpha() for c in (char.char_unicode or "")):
                    break  # do not freeze text in regular tables
                rows.append(((x - rect.x) / width, (y - rect.y) / height, kind))
            else:
                if len(rows) >= 10:
                    points = np.array(rows, dtype=np.float32)
                    if self.dll.math_matrix_v1(points.ctypes.data, len(rows)) == 1:
                        layout.class_name = "isolate_formula"
                        self.matrices += 1

    def restore(self, source, output):
        """Fast path for standard formula-only markers. Keep custom grammars in BabelDOC."""
        from babeldoc.format.pdf.document_il.il_version_1 import PdfParagraphComposition
        from babeldoc.format.pdf.document_il.il_version_1 import (
            PdfSameStyleUnicodeCharacters,
        )

        marks = source.placeholders
        if (
            not marks
            or len(marks) > 65536
            or source.original_placeholder_tokens
            or "<" in output
            or any(
                getattr(p, "placeholder", None) != "{v" + str(i) + "}"
                for i, p in enumerate(marks, 1)
            )
        ):
            return None
        data = output.encode("utf-8")
        rows = ((ct.c_uint32 * 3) * len(marks))()
        if self.dll.math_tokens_v1(data, len(data), rows, len(marks)) != 1:
            return None
        result = []

        def text(start, end):
            if end > start:
                result.append(
                    PdfParagraphComposition(
                        pdf_same_style_unicode_characters=PdfSameStyleUnicodeCharacters(
                            unicode=data[start:end].decode("utf-8"),
                            pdf_style=source.base_style,
                        )
                    )
                )

        pos = 0
        for start, end, index in rows:
            text(pos, start)
            result.append(PdfParagraphComposition(pdf_formula=marks[index].formula))
            pos = end
        text(pos, len(data))
        self.parsed += 1
        return result

    def split(self, chars, font_ids):
        """Return None for the original splitter. Never send PDF text across the ABI."""
        from babeldoc.format.pdf.document_il.utils.layout_helper import LEFT_BRACKET
        from babeldoc.format.pdf.document_il.utils.layout_helper import RIGHT_BRACKET

        if not chars or len(chars) > 1_000_000:
            return None
        tokens = bytearray(len(chars))
        count = 0
        for i, char in enumerate(chars):
            value = char.char_unicode
            if value in LEFT_BRACKET:
                tokens[i] = 40
            elif value in RIGHT_BRACKET:
                tokens[i] = 41
            elif value == ",":
                if char.pdf_style and char.pdf_style.font_id in font_ids:
                    tokens[i] = 109  # 'm' marks a comma in a math font.
                    count += 1
                else:
                    tokens[i] = 44
        if self.dll.math_breaks_v1(
            (ct.c_ubyte * len(chars)).from_buffer(tokens), len(chars)
        ):
            return None
        self.protected += count
        result = []
        start = 0
        for i, split in enumerate(tokens):
            if split:
                result.append((chars[start:i], chars[i]))
                start = i + 1
        if start < len(chars):
            result.append((chars[start:], None))
        return result

    def predict(self, model, directory, image, *args, **kwargs):
        import numpy as np
        from babeldoc.docvision.base_doclayout import YoloResult

        if (
            args
            or kwargs
            or not isinstance(image, np.ndarray)
            or image.dtype != np.uint8
            or image.ndim != 3
            or image.shape[2] != 3
            or not image[:, :, ::-1].flags.c_contiguous
        ):
            return model.predict(image, *args, **kwargs)
        h, w, _ = image.shape
        # get_no_rotation_img exposes BGR via a negative-stride view over RGB.
        rgb = image[:, :, ::-1]
        boxes = np.zeros((_MAX_ROWS, 6), dtype=np.float32)
        key = (ct.c_ubyte * 32)()
        params = (
            directory,
            len(directory),
            rgb.ctypes.data,
            w,
            h,
            key,
            boxes.ctypes.data,
        )
        classes = len(model._names)
        n = self.dll.layout_v1(*params, -1, classes)
        if 0 <= n <= _MAX_ROWS:
            self.hits += 1
            return [YoloResult(names=model._names, boxes_data=boxes[:n])]
        self.misses += 1
        results = self._infer(model, image)
        if n == -1 and len(results) == 1 and len(results[0].boxes) <= _MAX_ROWS:
            for i, box in enumerate(results[0].boxes):
                boxes[i] = (*box.xyxy, box.conf, box.cls)
            self.dll.layout_v1(*params, len(results[0].boxes), classes)
        return results


def attach(config, *, ignore_cache=False):
    """Enable only the CPU model verified for this ABI. Failure costs a cache miss."""
    dll = _load()
    if dll is None:
        return None
    core = Core(dll)
    if not config.ocr_workaround:
        from .native_flow import enable

        enable(core)
    config.native_math = core
    if ignore_cache or config.debug:
        return core
    from babeldoc.docvision.doclayout import OnnxModel

    from .protected_config import owned_path

    model = config.doc_layout_model
    if type(model) is not OnnxModel or model.model.get_providers() != [
        "CPUExecutionProvider"
    ]:
        return core
    try:
        with Path(model.model_path).open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != _MODEL_SHA:
                return core
        home = Path.home()
        path = home / ".cache" / "pdf2zh" / "layout-v2"
        owned_path(home, path)
        path.mkdir(exist_ok=True, parents=True)
        directory = str(path).encode("utf-8")
    except (OSError, ValueError):
        return core
    local = copy.copy(model)
    core.allow_vector = True
    local.predict = lambda image, *a, **kw: core.predict(
        model, directory, image, *a, **kw
    )
    config.doc_layout_model = local
    return core


@functools.lru_cache(maxsize=1)
def _transfer():
    dll = _load()
    if dll is None or not hasattr(dll, "math_transfer_v1"):
        return None
    fn = dll.math_transfer_v1
    fn.argtypes = (ct.c_void_p, ct.c_void_p, ct.POINTER(ct.c_uint64), ct.POINTER(ct.c_ubyte))
    fn.restype = ct.c_int
    return fn


def transfer(source, target=None):
    """Fresh, unbuffered files only. Never retry a partly written destination."""
    fn = _transfer()
    if fn is None:
        return None
    import msvcrt

    size = ct.c_uint64()
    digest = (ct.c_ubyte * 32)()
    status = fn(
        msvcrt.get_osfhandle(source.fileno()),
        None if target is None else msvcrt.get_osfhandle(target.fileno()),
        ct.byref(size),
        digest,
    )
    if status:
        raise ct.WinError(status)
    return {"size_bytes": size.value, "sha256": bytes(digest).hex()}
