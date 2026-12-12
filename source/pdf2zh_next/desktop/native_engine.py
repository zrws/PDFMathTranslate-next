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
        results = model.predict(image)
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
        path = home / ".cache" / "pdf2zh" / "layout-v1"
        owned_path(home, path)
        path.mkdir(exist_ok=True, parents=True)
        directory = str(path).encode("utf-8")
    except (OSError, ValueError):
        return core
    local = copy.copy(model)
    local.predict = lambda image, *a, **kw: core.predict(
        model, directory, image, *a, **kw
    )
    config.doc_layout_model = local
    return core
