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
    from babeldoc.format.pdf.document_il.midend.il_translator import ILTranslator
    from babeldoc.format.pdf.document_il.midend.layout_parser import LayoutParser
    from babeldoc.format.pdf.document_il.midend.paragraph_finder import ParagraphFinder
    from babeldoc.format.pdf.document_il.midend.styles_and_formulas import (
        StylesAndFormulas,
    )
    from babeldoc.format.pdf.document_il.midend.typesetting import Typesetting
    from babeldoc.format.pdf.high_level import translate
    from babeldoc.format.pdf.translation_config import (
        TranslationConfig,
        WatermarkOutputMode,
    )
    from opus import Opus

    print("imports", round(time.perf_counter() - start, 2), flush=True)
    timers = {}

    def timed(cls, method):
        orig = getattr(cls, method)

        def run(self, *a, **kw):
            before = time.perf_counter()
            try:
                return orig(self, *a, **kw)
            finally:
                key = cls.__name__ + "." + method
                timers[key] = timers.get(key, 0) + time.perf_counter() - before
                print("stage", key, round(timers[key], 3), flush=True)

        setattr(cls, method, run)

    for cls, method in [
        (ILTranslator, "translate"),
        (StylesAndFormulas, "process"),
        (Typesetting, "typesetting_document"),
        (LayoutParser, "process"),
        (ParagraphFinder, "process"),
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
    orders = {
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
        if sys.argv[1] == "pair" and info["requests"]:
            raise RuntimeError("MT cache incomplete. Run fill first.")
        (out / (source + ".json")).write_text(
            json.dumps(info, indent=2), encoding="utf8"
        )
        print("done", source, info["elapsed"], sum(cjk), flush=True)
