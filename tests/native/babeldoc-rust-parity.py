"""Compare upstream Python and Rust BabelDOC with deterministic offline translations.

Use separate interpreters with BabelDOC 0.6.2 and 0.8.2 respectively.
The real layout model and fonts must be cached for network-free execution.
This does not cover the Windows desktop integration or its legacy patches.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from collections import Counter
from pathlib import Path

import pymupdf

PHRASES = {
    "Layout comparison fixture": "版面对照测试",
    "The left column stays separate.": "左栏内容独立保留。",
    "The right column stays separate.": "右栏内容独立保留。",
    "The figure remains in place.": "图形保留在原处。",
    "A different page size is supported.": "支持不同的页面尺寸。",
    "The original link stays active.": "保留原来的链接。",
}
PAPER_WORDS = {"theorem": "定理", "proof": "证明", "identity": "恒等式"}
PAPER_TOKEN = re.compile(r"\b(theorem|proof|identity)\b", re.IGNORECASE)


def fixture(path):
    with pymupdf.open() as doc:
        first = doc.new_page(width=480, height=420)
        first.insert_text(
            (38, 52), "Layout comparison fixture", fontsize=22, fontname="hebo"
        )
        for x, label in [(38, "left"), (258, "right")]:
            for y in (95, 116, 137, 158):
                first.insert_text(
                    (x, y), f"The {label} column stays separate.", fontsize=11
                )
        first.draw_rect(
            pymupdf.Rect(40, 190, 200, 255), color=(0.1, 0.5, 0.2), fill=(0.8, 0.9, 0.8)
        )
        first.draw_line((50, 242), (185, 207), color=(0.9, 0.1, 0.2), width=3)
        first.insert_text((42, 276), "The figure remains in place.", fontsize=11)
        first.insert_text((42, 322), "f(x) = x", fontname="tiit", fontsize=15)
        first.insert_text((91, 315), "2", fontname="tiit", fontsize=8)
        second = doc.new_page(width=360, height=300)
        for y in (50, 71, 92):
            second.insert_text(
                (30, y), "A different page size is supported.", fontsize=12
            )
        second.insert_text((30, 150), "The original link stays active.", fontsize=12)
        second.insert_link(
            {
                "kind": pymupdf.LINK_URI,
                "from": pymupdf.Rect(30, 138, 200, 154),
                "uri": "https://example.org/",
            }
        )
        doc.set_toc([[1, "Layout fixture", 1], [1, "Second page", 2]])
        doc.save(path)


def run_engine(source, directory, expected_version, mode):
    import babeldoc
    from babeldoc.format.pdf.high_level import translate
    from babeldoc.format.pdf.translation_config import (
        TranslationConfig,
        WatermarkOutputMode,
    )
    from babeldoc.translator.translator import BaseTranslator

    if babeldoc.__version__ != expected_version:
        raise RuntimeError(
            f"expected BabelDOC {expected_version}; got {babeldoc.__version__}"
        )
    extension = None
    if expected_version == "0.8.2":
        from babeldoc import _rust_il

        extension = Path(_rust_il.__file__).name

    class FixtureTranslator(BaseTranslator):
        name = "layout-fixture"
        model = "fixed"
        requests = None

        def do_translate(self, text, rate_limit_params=None):
            self.requests[text] += 1
            if mode == "paper":
                return PAPER_TOKEN.sub(
                    lambda match: PAPER_WORDS[match[0].lower()], text
                )
            for original, translated in PHRASES.items():
                text = text.replace(original, translated)
            return text

        def do_llm_translate(self, text, rate_limit_params=None):
            raise NotImplementedError

    translator = FixtureTranslator("en", "zh-CN", ignore_cache=True)
    translator.requests = Counter()
    config = TranslationConfig(
        translator=translator,
        input_file=source,
        lang_in="en",
        lang_out="zh-CN",
        doc_layout_model=None,
        output_dir=directory,
        working_dir=directory / "working",
        watermark_output_mode=WatermarkOutputMode.NoWatermark,
        auto_extract_glossary=False,
        disable_rich_text_translate=True,
        qps=100,
        pool_max_workers=1,
    )
    result = translate(config)
    outputs = {
        kind: str(Path(getattr(result, f"{kind}_pdf_path")).resolve())
        for kind in ("mono", "dual")
    }
    if not translator.requests:
        raise RuntimeError("the deterministic translator was not exercised")
    (directory / "engine.json").write_text(
        json.dumps(
            {
                "version": expected_version,
                "rust_extension": extension,
                "outputs": outputs,
                "requests": sorted(
                    [hashlib.sha256(text.encode()).hexdigest(), n]
                    for text, n in translator.requests.items()
                ),
            },
            indent=2,
        ),
        encoding="utf-8",
    )


def compare(reference, candidate):
    def links(page):
        return sorted(
            (
                link["kind"],
                tuple(link["from"]),
                link.get("uri", ""),
                link.get("page", -1),
                tuple(link["to"]) if isinstance(link.get("to"), pymupdf.Point) else (),
            )
            for link in page.get_links()
        )

    checks, encoding_only = {}, []
    with pymupdf.open(reference) as old, pymupdf.open(candidate) as new:
        if not len(old) or not len(new):
            raise ValueError("empty output PDF")
        if len(old) != len(new):
            checks["page_count"] = [len(old), len(new)]
        if old.get_toc() != new.get_toc():
            checks["outline"] = "different"
        for number, (a, b) in enumerate(zip(old, new), 1):
            differences = []
            if a.rect != b.rect or a.rotation != b.rotation:
                differences.append("page geometry")
            a_text, b_text = a.get_text(), b.get_text()
            if a_text != b_text:
                # The legacy PDF maps its virtual blank glyph to U+0001.
                if a_text.replace("\x01", " ") == b_text:
                    encoding_only.append(number)
                else:
                    differences.append("text or reading order")
            if links(a) != links(b):
                differences.append("links")
            if a.get_pixmap(dpi=144).samples != b.get_pixmap(dpi=144).samples:
                differences.append("render")
            if differences:
                checks[str(number)] = differences
    return checks, encoding_only


def verify_translation(output, mode):
    with pymupdf.open(output) as doc:
        content = "".join("".join(page.get_text().split()) for page in doc)
    expected = PHRASES if mode == "fixture" else PAPER_WORDS
    return [phrase for phrase in expected.values() if phrase not in content]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference_python", type=Path)
    parser.add_argument("rust_python", type=Path)
    parser.add_argument("output", type=Path, help="new directory for all test evidence")
    parser.add_argument(
        "--source", type=Path, help="optional math paper (no external translator)"
    )
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    mode = "paper" if args.source else "fixture"
    source = output / ("paper.pdf" if args.source else "layout-fixture.pdf")
    if args.source:
        shutil.copyfile(args.source, source)
    else:
        fixture(source)
    engines = {}
    profiles = (
        ("python", args.reference_python, "0.6.2"),
        ("rust", args.rust_python, "0.8.2"),
    )
    for label, python, version in profiles:
        directory = output / label
        directory.mkdir()
        with (directory / "engine.log").open("wb") as log:
            subprocess.run(
                [
                    str(python.absolute()),
                    str(Path(__file__).resolve()),
                    "--engine",
                    str(source),
                    str(directory),
                    version,
                    mode,
                ],
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
                env={**os.environ, "OMP_NUM_THREADS": "2", "OPENBLAS_NUM_THREADS": "2"},
                timeout=600,
            )
        engines[label] = json.loads(
            (directory / "engine.json").read_text(encoding="utf-8")
        )
    ref, rust = engines["python"], engines["rust"]
    comparisons = {
        kind: compare(ref["outputs"][kind], rust["outputs"][kind])
        for kind in ("mono", "dual")
    }
    checks = {
        "input_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        "rust_extension": rust["rust_extension"],
        "same_translation_requests": ref["requests"] == rust["requests"],
        "translation_request_counts": [
            sum(n for _, n in obj["requests"]) for obj in (ref, rust)
        ],
        "missing_reference_phrases": verify_translation(ref["outputs"]["mono"], mode),
        "missing_rust_phrases": verify_translation(rust["outputs"]["mono"], mode),
        "differences": {
            kind: comparison[0] for kind, comparison in comparisons.items()
        },
        "legacy_virtual_spaces_only": {
            kind: comparison[1] for kind, comparison in comparisons.items()
        },
    }
    print(json.dumps(checks, ensure_ascii=False, indent=2))
    (output / "comparison.json").write_text(
        json.dumps(checks, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return int(
        bool(
            not checks["same_translation_requests"]
            or checks["missing_reference_phrases"]
            or checks["missing_rust_phrases"]
            or any(checks["differences"].values())
        )
    )


if __name__ == "__main__":
    if sys.argv[1:2] == ["--engine"]:
        run_engine(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], sys.argv[5])
    else:
        sys.exit(main())
