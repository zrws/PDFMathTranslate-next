"""Use only with the public sample papers and an isolated benchmark root."""

import os
import sys
import time
from pathlib import Path

ROOT = Path(os.environ["PDFMATH_BENCH_ROOT"]).resolve()
if __name__ == "__main__":
    import hashlib
    import json
    import logging

    start = time.perf_counter()
    logging.basicConfig(level=logging.ERROR)
    import pymupdf
    from babeldoc.docvision.doclayout import OnnxModel
    from babeldoc.format.pdf.document_il.backend.pdf_creater import PDFCreater
    from babeldoc.format.pdf.document_il.midend.il_translator import ILTranslator
    from babeldoc.format.pdf.document_il.midend.layout_parser import LayoutParser
    from babeldoc.format.pdf.document_il.midend.paragraph_finder import ParagraphFinder
    from babeldoc.format.pdf.document_il.midend.styles_and_formulas import (
        StylesAndFormulas,
    )
    from babeldoc.format.pdf.document_il.midend.typesetting import Typesetting
    from babeldoc.format.pdf.high_level import translate
    from babeldoc.format.pdf.new_parser import native_parse
    from babeldoc.format.pdf.translation_config import (
        TranslationConfig,
        WatermarkOutputMode,
    )
    from opus import Opus

    print("imports", round(time.perf_counter() - start, 2), flush=True)
    timers = {}

    def timed(cls, method):
        orig = getattr(cls, method)

        def run(*a, **kw):
            before = time.perf_counter()
            try:
                return orig(*a, **kw)
            finally:
                key = cls.__name__ + "." + method
                timers[key] = timers.get(key, 0) + time.perf_counter() - before
                print("stage", key, round(timers[key], 3), flush=True)

        if isinstance(vars(cls)[method], staticmethod):
            run = staticmethod(run)
        setattr(cls, method, run)

    for cls, method in [
        (native_parse, "parse_prepared_pdf_with_new_parser_to_legacy_ir"),
        (ILTranslator, "translate"),
        (StylesAndFormulas, "process"),
        (Typesetting, "typesetting_document"),
        (LayoutParser, "process"),
        (ParagraphFinder, "process"),
        (PDFCreater, "write"),
        (PDFCreater, "subset_fonts_in_subprocess"),
        (PDFCreater, "save_pdf_with_timeout"),
    ]:
        if hasattr(cls, method):
            timed(cls, method)
    if sys.argv[1] != "original":
        from pdf2zh_next.desktop.native_engine import attach
    model = Opus()
    layout = OnnxModel(
        str(next((Path.home() / ".cache/babeldoc/models").glob("*.onnx")))
    )
    print("ready", round(time.perf_counter() - start, 2), flush=True)
    replay = sys.argv[1] == "replay"
    isolated = sys.argv[1] == "cold" or replay
    if isolated:
        import re

        if (
            len(sys.argv) < 4
            or not re.fullmatch(r"[a-z][a-z0-9-]*", sys.argv[2])
            or sys.argv[2] in ("original", "bypass")
            or not set(sys.argv[3:]) <= {"0209272", "0302270", "9902004"}
        ):
            raise ValueError("Expected mode, new output name and one or more paper IDs")
    matched = 0
    if replay:
        import verify_pdf

        verify_pdf.install()
        from babeldoc.format.pdf.document_il.utils import layout_helper as ref
        from pdf2zh_next.desktop.native_engine import Core

        assign = Core.assign_layouts

        def compare(self, page):
            global matched
            rows = assign(self, page)
            if rows is None:
                return None
            tree, regions = ref.build_layout_index(page)
            for c, pair in zip(page.pdf_character, rows, strict=True):
                if pair is None:
                    continue
                label = ref.get_character_layout(c, tree, regions)
                formula = ref.is_character_in_formula_layout(c, page, tree, regions)
                assert getattr(pair[0], "id", None) == getattr(label, "id", None)
                assert getattr(pair[0], "name", None) == getattr(label, "name", None)
                assert pair[1] == formula
                matched += 1
            return rows

        Core.assign_layouts = compare

    orders = {
        sys.argv[1]: [(sys.argv[2], k) for k in sys.argv[3:]] if isolated else [],
        "fill": [("fill", key) for key in ("0209272", "0302270", "9902004")],
        "pair": [
            ("repeat", "0209272"),
            ("bypass", "0209272"),
            ("bypass", "0302270"),
            ("repeat", "0302270"),
        ],
        "original": [("original", key) for key in ("0209272", "0302270", "9902004")],
    }
    for group, source in orders[sys.argv[1]]:
        out = ROOT / "outputs" / group
        out.mkdir(exist_ok=True, parents=True)
        path = ROOT / "papers" / (source + ".pdf")
        before = time.perf_counter()
        timers.clear()
        if isolated:
            matched = 0
            model.cache.clear()
            model.log = out / (source + ".jsonl")
            if model.log.exists() or (out / (source + ".json")).exists():
                raise RuntimeError("Use a new output group")
            if replay:
                log = Path(os.environ["PDFMATH_REPLAY_FROM"]) / (source + ".jsonl")
                for row in log.read_text(encoding="utf8").splitlines():
                    key, value = json.loads(row)
                    model.cache[key] = value
        calls, hits, cpu = model.calls, model.hits, model.time
        print("file", group, source, flush=True)

        cfg = TranslationConfig(
            translator=model,
            input_file=path,
            lang_in="en",
            lang_out="zh-CN",
            doc_layout_model=layout,
            output_dir=out,
            watermark_output_mode=WatermarkOutputMode.NoWatermark,
            no_dual=True,
            qps=4,
            pool_max_workers=4,
            auto_extract_glossary=False,
            use_rich_pbar=False,
            disable_rich_text_translate=True,
        )
        core = (
            attach(cfg, ignore_cache=group == "bypass") if group != "original" else None
        )
        assert (
            group == "original"
            or core
            and (group == "bypass" or cfg.doc_layout_model is not layout)
        )
        result = translate(cfg)
        if group == "original":
            from types import SimpleNamespace

            core = SimpleNamespace(hits=0, misses=0, protected=0)
        target = Path(result.mono_pdf_path)
        with pymupdf.open(target) as doc:
            cjk = [sum("\u4e00" <= ch <= "\u9fff" for ch in p.get_text()) for p in doc]
        info = {
            "layout_hits": core.hits,
            "layout_misses": core.misses,
            "protected": core.protected,
            "assigned": getattr(core, "assigned", 0),
            "enclosed": getattr(core, "enclosed", 0),
            "rectangular": getattr(core, "rectangular", 0),
            "terms": getattr(core, "terms", 0),
            "streams": getattr(core, "streams", 0),
            "operations": getattr(core, "operations", 0),
            "fallback_streams": getattr(core, "fallback_streams", 0),
            "layouts": getattr(core, "layouts", 0),
            "placed": getattr(core, "placed", 0),
            "glyphs": getattr(core, "glyphs", 0),
            **{
                field: getattr(core, field, 0)
                for field in (
                    "line_blocks",
                    "line_glyphs",
                    "dense_blocks",
                    "column_blocks",
                    "joined_words",
                    "hard_hyphens",
                    "corrected",
                    "vector_pages",
                    "word_gaps",
                )
            },
            "fallback_runs": getattr(core, "fallback_runs", 0),
            "fallback_layouts": getattr(core, "fallback_layouts", 0),
            "file": path.name,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "result": target.name,
            "pages": len(cjk),
            "cjk": cjk,
            "hits": model.hits - hits,
            "requests": model.calls - calls,
            "elapsed": time.perf_counter() - before,
            "stage": timers.copy(),
            "mt_thread_seconds": model.time - cpu,
        }
        if sys.argv[1] == "cold" and (
            core.hits or core.misses != len(cjk) or not info["requests"]
        ):
            raise RuntimeError("Expected uncached layout and fresh translation")
        if replay:
            assert matched and matched == core.assigned and not info["requests"]
            info["geometry_verified"] = matched
            info["pdf_verified"] = verify_pdf.finish(core)
        if sys.argv[1] == "pair" and info["requests"]:
            raise RuntimeError("MT cache incomplete. Run fill first.")
        (out / (source + ".json")).write_text(
            json.dumps(info, indent=2), encoding="utf8"
        )
        print("done", source, info["elapsed"], sum(cjk), flush=True)
