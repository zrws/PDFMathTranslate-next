"""Exercise the native distribution with independently authored and parsed PDFs.

The test harness needs PyMuPDF. All model calls stay on a loopback mock.
Run with a disposable home containing pinned resources, or a new home when
the product has been staged with --assets and --ocr.
"""

import argparse
import asyncio
import json
import os
import re
import struct
import subprocess
import sys
import threading
import time
from contextlib import aclosing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

KEY = "fixture-only-no-live-credentials"
PLACEHOLDER = re.compile(r"(\{v\d+\}|</?(?:style|s\d+)[^>]*>|\{\{\d+\}\})")


def fixture(root):
    import pymupdf as pdf

    path = root / "排版与选页.pdf"
    doc = pdf.open()
    for i, (w, h) in enumerate([(440, 640), (360, 600), (540, 460), (400, 560)]):
        page = doc.new_page(width=w, height=h)
        page.insert_text((32, 52), f"Review of numerical evidence {i + 1}", fontsize=16)
        page.insert_textbox(
            pdf.Rect(32, 90, w - 36, 240),
            "Spectral imaging improves detection in this experiment. "
            "The first measurement gives a numerical estimate for the next experiment. "
            f"The observations are presented in section {i + 1}.",
            fontsize=12,
        )
        page.insert_text((36, 260), "E = m c", fontsize=14, fontname="Tiro")
        page.insert_text((81, 254), "2", fontsize=8, fontname="Tiro")
        if i == 2:
            page.set_cropbox(pdf.Rect(10, 8, w - 15, h - 4))
        if i == 3:
            page.set_rotation(90)
    doc.set_metadata({"title": "数学排版测试", "author": "Local test"})
    doc.set_toc(
        [
            [1, "Chapter one", 1],
            [2, "Omitted", 2],
            [2, "Chapter three", 3],
            [1, "Last", 4],
        ]
    )
    doc[0].insert_link(
        {
            "kind": pdf.LINK_GOTO,
            "from": pdf.Rect(36, 95, 150, 115),
            "page": 2,
            "to": pdf.Point(40, 90),
        }
    )
    doc[0].insert_link(
        {
            "kind": pdf.LINK_GOTO,
            "from": pdf.Rect(36, 125, 150, 140),
            "page": 1,
            "to": pdf.Point(35, 45),
        }
    )
    doc[0].insert_link(
        {
            "kind": pdf.LINK_URI,
            "from": pdf.Rect(36, 155, 150, 175),
            "uri": "https://example.org/paper",
        }
    )
    doc.save(path, deflate=True)
    mixed = pdf.open()
    mixed.insert_pdf(doc, from_page=0, to_page=0)
    pix = doc[1].get_pixmap(matrix=pdf.Matrix(2.5, 2.5))
    page = mixed.new_page(width=360, height=600)
    page.insert_image(page.rect, pixmap=pix)
    mixed.insert_pdf(doc, from_page=2, to_page=3)
    mixed.save(root / "扫描与文字.pdf", deflate=True)
    assert not mixed[1].get_text().strip()
    mixed.close()
    doc.close()

    # One horizontal line needs to be enough evidence to normalize each
    # rotation during detection. Restore the original view before exporting.
    with pdf.open() as rotated:
        for turn in (90, 180, 270, 0):
            page = rotated.new_page(width=400, height=600)
            page.insert_text(
                (30, 70), "This final page is deliberately rotated.", fontsize=13
            )
            page.set_rotation(turn)
        rotated.save(root / "短行旋转.pdf", deflate=True)
    # U+00D7 forces a real formula-layout pass. Plain pages without a math
    # hint deliberately bypass the layout model and cannot test its cache.
    with pdf.open() as hinted:
        page = hinted.new_page(width=440, height=640)
        page.insert_text(
            (30, 60), "The following equation gives the answer.", fontsize=13
        )
        page.insert_text((180, 156), "3 × 4 = 12", fontsize=16, fontname="Tiro")
        hinted.save(root / "缓存.pdf", deflate=True)
    with pdf.open() as notes:
        page = notes.new_page(width=460, height=520)
        page.insert_text((35, 65), "Scientific field observations.", fontsize=13)
        for n, baseline in enumerate((420, 438), start=11):
            page.insert_text((32, baseline - 4), str(n), fontsize=7)
            page.insert_text(
                (40, baseline),
                f"Published in the report from year {2000 + n}.",
                fontsize=10,
            )
        notes.save(root / "脚注上标.pdf", deflate=True)
    with pdf.open() as drawings:
        page = drawings.new_page(width=520, height=560)
        page.insert_text(
            (40, 58), "Review these two scientific observations.", fontsize=14
        )
        # This red rule intersects translated text. The green rule is inside
        # an image, and the blue grid must be retained independently of text.
        page.draw_line((50, 54), (145, 54), color=(1, 0, 0), width=0.8)
        image = pdf.Pixmap(pdf.csRGB, pdf.IRect(0, 0, 120, 28), 0)
        image.clear_with(240)
        page.insert_image(pdf.Rect(43, 95, 163, 123), pixmap=image)
        page.insert_text(
            (40, 113), "This example includes a protected figure.", fontsize=14
        )
        page.draw_line((50, 109), (145, 109), color=(0, 1, 0), width=0.8)
        page.insert_text((40, 172), "A separate underlined sentence.", fontsize=14)
        page.draw_line((40, 173.5), (241, 173.5), color=(0, 0, 0), width=0.8)
        for i in range(4):
            page.draw_line((38, 255 + i * 58), (482, 255 + i * 58), color=(0, 0, 1))
            page.draw_line((38 + i * 148, 255), (38 + i * 148, 429), color=(0, 0, 1))
        for row_index in range(3):
            for col_index in range(3):
                page.insert_text(
                    (48 + 148 * col_index, 288 + 58 * row_index),
                    f"Sample option {row_index * 3 + col_index + 1}",
                    fontsize=12,
                )
        drawings.save(root / "装饰与表格.pdf", deflate=True)
    return path


def cjk(root):
    """Mixed single-byte and multibyte source encodings, with no explicit ToUnicode."""
    import pymupdf as pdf

    path = root / "中日韩混排.pdf"
    rows = [
        ("china-s", "GBK-EUC-H", "gbk", "中文段落包含英文ABC和数学研究成果"),
        ("china-t", "B5pc-H", "big5", "中文說明包含英文ABC與研究論文結果"),
        ("japan", "90ms-RKSJ-H", "shift_jis", "日本語の文章と英語ABCの研究結果です"),
        ("korea", "KSC-EUC-H", "euc_kr", "한국어 문서와 영어ABC 연구 결과입니다"),
        ("china-s", "UniGB-UTF16-H", "utf-16-be", "字符编码兼容性校验ABC与统计检验"),
    ]
    # PyMuPDF's aliases identify different CJK font families. Override the
    # Type0 Encoding and pass its original character bytes directly to Tj.
    with pdf.open() as doc:
        page = doc.new_page(width=540, height=360)
        content = []
        for i, (font, cmap, codec, text) in enumerate(rows):
            ref = page.insert_font(fontname=font)
            if i == 4:
                other = doc.get_new_xref()
                doc.update_object(other, doc.xref_object(ref))
                ref = other
                fonts = int(doc.xref_get_key(page.xref, "Resources")[1].split()[0])
                doc.xref_set_key(fonts, "Font/Uni", f"{ref} 0 R")
                font = "Uni"
            doc.xref_set_key(ref, "Encoding", f"/{cmap}")
            encoded = text.encode(codec).hex()
            content.append(f"BT /{font} 14 Tf 44 {305 - i * 52} Td <{encoded}> Tj ET")
        vertical = doc.get_new_xref()
        doc.update_object(vertical, doc.xref_object(ref))
        doc.xref_set_key(fonts, "Font/Vert", f"{vertical} 0 R")
        doc.xref_set_key(vertical, "Encoding", "/UniGB-UTF16-V")
        note = "資料保留".encode("utf-16-be").hex()
        content.append(f"BT /Vert 14 Tf 495 306 Td <{note}> Tj ET")
        ref = doc.get_new_xref()
        doc.update_object(ref, "<<>>")
        doc.update_stream(ref, "\n".join(content).encode("ascii"))
        page.set_contents(ref)
        doc.save(path)
    return path, [row[3] for row in rows]


# Exercise shaping and fallback independently of any vendor's API coverage.
SCRIPTS = {
    "ar": "تشير النتائج إلى تحسن القياسات.",
    "he": "התוצאות מראות שיפור במדידות.",
    "hi": "परिणाम माप में सुधार दिखाते हैं।",
    "th": "ผลการวัดมีความแม่นยำเพิ่มขึ้น",
    "ja": "測定の精度が向上しました。",
    "ko": "측정 결과가 개선되었습니다.",
    "zh-TW": "實驗結果顯示測量精度有所提升。",
    "ru": "Результаты измерений улучшились.",
    "el": "Τα αποτελέσματα δείχνουν βελτίωση.",
    "vi": "Kết quả đo lường đã được cải thiện.",
    "fr": "Résultats améliorés pour ℝⁿ ⊆ ℂⁿ.",
}


class Adapter(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path == "/title-layout/inference":
            assert not self.headers.get("Authorization")
            self.rfile.read(int(self.headers["Content-Length"]))
            # MessagePack prediction for title [0, 0, 1024, 200].
            answer = bytes.fromhex(
                "91 82 a5 6e616d6573 81 a131 a5 7469746c65 a5 626f786573 91 83 "
                "a4 78797879 94 00 00 cd0400 ccc8 a4 636f6e66 "
                "cb3feeb851eb851eb8 a3 636c73 01"
            )
            self.send_response(200)
            self.send_header("Content-Type", "application/msgpack")
            self.send_header("Content-Length", str(len(answer)))
            self.end_headers()
            self.wfile.write(answer)
            return
        if self.path == "/table-layout/inference":
            assert not self.headers.get("Authorization")
            self.rfile.read(int(self.headers["Content-Length"]))
            # MessagePack prediction for table [0, 160, 1024, 700], confidence
            # 0.96. No external layout service or Python msgpack dependency.
            answer = bytes.fromhex(
                "91 82 a5 6e616d6573 81 a131 a5 7461626c65 a5 626f786573 91 83 "
                "a4 78797879 94 00 cca0 cd0400 cd02bc a4 636f6e66 "
                "cb3feeb851eb851eb8 a3 636c73 01"
            )
            self.send_response(200)
            self.send_header("Content-Type", "application/msgpack")
            self.send_header("Content-Length", str(len(answer)))
            self.end_headers()
            self.wfile.write(answer)
            return
        if self.path == "/bad-layout/inference":
            assert not self.headers.get("Authorization")
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_error(503, "Unavailable " + KEY)
            return
        assert self.headers["Authorization"] == "Bearer " + KEY
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = body["messages"][-1]["content"]
        self.server.requests.append((self.path, prompt))
        if self.path.startswith("/slow/"):
            self.server.reached.set()
            self.server.release.wait(timeout=90)
        if self.path.startswith("/denied/"):
            self.send_error(401, "Bad key " + KEY)
            return

        def translate(text):
            if self.path.startswith("/suspect/"):
                self.server.suspect.append(text)
                if text.startswith("Evaluation"):
                    return text.rstrip(".") + "!"
                if text.startswith("Several"):
                    return "Oui."
                return text
            if self.path.startswith("/reference/"):
                self.server.fragments.append(text)
                return self.server.reference.get(text, text)
            if self.path.startswith("/script/"):
                return SCRIPTS[self.path.split("/")[2]]
            return "".join(
                part
                if i % 2 or not part.strip()
                else "Research findings."
                if self.path.startswith("/latin/")
                else (
                    "光谱成像提高检测能力，本节介绍实验观测和数值结果。"
                    if len(part) > 36
                    else "数学实验"
                )
                for i, part in enumerate(PLACEHOLDER.split(text))
            )

        marker = "## Here is the input:"
        if "expert multilingual terminologist" in prompt:
            terms = [{"src": "spectral imaging", "tgt": "光谱成像"}]
            if self.path.startswith("/picture-terms/"):
                terms = (
                    [{"src": "observations", "tgt": "图中观测"}]
                    if "observations" in prompt.lower()
                    else []
                )
            text = json.dumps(terms, ensure_ascii=False)
        elif marker in prompt:
            items = json.loads(prompt.rsplit(marker, 1)[1])
            text = json.dumps(
                [
                    {"id": item["id"], "output": translate(item["input"])}
                    for item in items
                ],
                ensure_ascii=False,
            )
        else:
            text = translate(prompt.split("\n\n")[-1])
        response = json.dumps(
            {
                "id": "local",
                "model": body["model"],
                "choices": [
                    {
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {"role": "assistant", "content": text},
                    }
                ],
                "usage": {
                    "prompt_tokens": 23,
                    "completion_tokens": 13,
                    "total_tokens": 36,
                    "prompt_tokens_details": {"cached_tokens": 5},
                },
            }
        ).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except (BrokenPipeError, ConnectionResetError):
            pass


def provider(port, endpoint="ok"):
    return {
        "translate_engine_type": "OpenAICompatible",
        "openai_compatible_api_key": KEY,
        "openai_compatible_model": "test-" + endpoint,
        "openai_compatible_base_url": f"http://127.0.0.1:{port}/{endpoint}/v1",
    }


def client_test(root, port):
    from pdf2zh_next import (
        OpenAICompatibleSettings,
        SettingsModel,
        do_translate_async_stream,
        do_translate_file,
    )

    opts = OpenAICompatibleSettings(**provider(port))
    settings = SettingsModel(translate_engine_settings=opts)
    settings.translation.output = str(root / "client")
    settings.translation.lang_out = "zh-CN"
    settings.translation.no_auto_extract_glossary = True
    settings.pdf.pages = "1"
    settings.pdf.only_include_translated_page = True
    settings.pdf.watermark_output_mode = "no_watermark"
    path = root / "排版与选页.pdf"
    settings.basic.input_files = {str(path)}

    async def translate():
        reports = 0
        async with aclosing(do_translate_async_stream(settings, path)) as events:
            async for event in events:
                assert event["type"] != "error", event
                if event["type"].startswith("progress_"):
                    reports += 1
                    assert 0 <= event["stage_progress"] <= 100
                if event["type"] == "finish":
                    result = event["translate_result"]
                    assert result.original_pdf_path == path
                    assert (
                        result.dual_pdf_path.is_file()
                        and result.mono_pdf_path.is_file()
                    )
                    assert result.no_watermark_dual_pdf_path == result.dual_pdf_path
                    assert result.no_watermark_mono_pdf_path == result.mono_pdf_path
                    assert result.total_valid_character_count > 120
                    assert (
                        20
                        < result.total_valid_text_token_count
                        < result.total_valid_character_count
                    )
                    assert result.peak_memory_usage > 1 and result.total_seconds > 0
                    break
            else:
                raise AssertionError("no finish event")
        assert reports > 2

    asyncio.run(translate())
    assert do_translate_file(settings) == 0
    assert len(list((root / "client").glob("*.pdf"))) == 4
    assert not any(
        name in sys.modules for name in ["babeldoc", "pymupdf", "onnxruntime", "gradio"]
    )


class Validate:
    def __init__(self, args, server):
        self.server = server
        self.home = args.home.resolve()
        self.root = args.out.resolve()
        self.exe = args.bin.resolve(strict=True)
        self.prefix = [str(args.wine.resolve())] if args.wine else []
        self.root.mkdir(parents=True)
        self.home.mkdir(parents=True, exist_ok=True)
        self.path = fixture(self.root)
        self.env = dict(
            os.environ,
            PDF2ZH_HOME=self.native(self.home),
            PDF2ZH_NATIVE_EXE=str(self.exe),
            NO_PROXY="localhost,127.0.0.1,::1",
            HTTP_PROXY="http://127.0.0.1:9",
            HTTPS_PROXY="http://127.0.0.1:9",
            ALL_PROXY="http://127.0.0.1:9",
        )
        if self.prefix:
            self.env.pop("PDF2ZH_ORT_DYLIB", None)
        else:
            self.env["HOME"] = str(self.home)
        # A clean cache distinguishes first-load telemetry from artifacts
        # left in a reused asset home by an older runtime or the test driver.
        if not self.prefix and sys.platform.startswith("linux"):
            self.env["XDG_CACHE_HOME"] = str(self.root / "xdg-cache")
            self.env.pop("ORT_DISABLE_TELEMETRY", None)
        self.env.pop("PYTHONPATH", None)
        self.report = []

    def native(self, path):
        return "Z:" + str(path).replace("/", "\\") if self.prefix else str(path)

    def local(self, raw):
        return (
            Path(raw.removeprefix("\\\\?\\")[2:].replace("\\", "/"))
            if self.prefix
            else Path(raw)
        )

    def boot(
        self,
        name,
        file=None,
        endpoint="ok",
        pdf=None,
        terms=False,
        cache=False,
        debug=False,
        languages=("en", "zh-CN"),
        translation=None,
    ):
        settings = {
            "basic": {"debug": debug},
            "translate_engine_settings": provider(self.server.server_port, endpoint),
            "translation": {
                "lang_in": languages[0],
                "lang_out": languages[1],
                "qps": 6,
                "output": self.native(self.root / name),
                "no_auto_extract_glossary": not terms,
                "save_auto_extracted_glossary": terms,
                "ignore_cache": not cache,
                **(translation or {}),
            },
            "pdf": {
                "watermark_output_mode": "no_watermark",
                "max_pages_per_part": 1,
                **(pdf or {}),
            },
        }
        return (
            json.dumps(
                {
                    "file": self.native(file or self.path),
                    "settings": settings,
                    "resource_tier": "balanced",
                }
            )
            + "\n"
        )

    def run(self, name, *, error=None, **kwargs):
        start = time.monotonic()
        before = len(self.server.requests)
        proc = subprocess.run(
            [*self.prefix, self.exe, "translate-json"],
            check=False,
            input=self.boot(name, **kwargs),
            capture_output=True,
            env=self.env,
            timeout=480,
            encoding="utf-8",
            cwd=self.root,
        )
        assert KEY not in proc.stdout + proc.stderr
        ort_state = self.root / "xdg-cache" / "Microsoft/DeveloperTools/.onnxruntime"
        assert not ort_state.exists(), "ONNX telemetry initialized before opt-out"
        events = [json.loads(row) for row in proc.stdout.splitlines()]
        (self.root / f"{name}.json").write_text(
            json.dumps(events, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        terminal = [ev for ev in events if ev["type"] in ("finish", "error")]
        assert len(terminal) == 1, (
            name,
            proc.returncode,
            events[-3:],
            proc.stderr[-360:],
        )
        end = terminal[0]
        if error:
            assert (
                proc.returncode != 0
                and end["type"] == "error"
                and error in end["error"]
            ), end
            assert not list((self.root / name).glob("*.pdf"))
            return
        assert proc.returncode == 0 and end["type"] == "finish", (
            end,
            proc.stderr[-200:],
        )
        if name == "rotation":
            # Each page contains exactly one text run in drawing order.
            # tiktoken.encoding_for_model("gpt-4o") counts seven tokens.
            assert end["total_valid_character_count"] == 4 * 40, end
            assert end["total_valid_text_token_count"] == 4 * 7, end
        if kwargs.get("debug"):
            import pymupdf as pdf

            folder = self.local(end["debug_dir"])
            log = (folder / "progress.jsonl").read_text(encoding="utf-8")
            assert KEY not in log and "127.0.0.1" not in log
            assert all(
                json.loads(line)["type"].startswith("progress_")
                for line in log.splitlines()
            )
            assert json.loads(log.splitlines()[-1])["overall_progress"] == 100
            with pdf.open(folder / "part-00001.pdf") as doc:
                assert len(doc) == 1 and "实验" in doc[0].get_text()
        else:
            assert end.get("debug_dir") is None
        progress = [ev for ev in events if ev["type"].startswith("progress_")]
        assert (
            progress[0]["overall_progress"] == 0
            and progress[-1]["overall_progress"] == 100
        )
        for ev in progress:
            assert (
                0 <= ev["stage_progress"] <= 100 and 0 <= ev["overall_progress"] <= 100
            ), ev
            assert 1 <= ev["part_index"] <= ev["total_parts"], ev
        n = len(self.server.requests) - before
        token_sum = sum(v["total"] for v in end["token_usage"].values())
        assert token_sum == n * 36, (n, token_sum)
        row = {
            "test": name,
            "seconds": round(time.monotonic() - start, 3),
            "requests": n,
            "peak_rss_bytes": end["peak_rss_bytes"],
            "unplaced": end["unplaced_lines"],
            "skipped_scans": end["skipped_scans"],
            "layout_cache_hits": end["layout_cache_hits"],
        }
        self.report.append(row)
        print(row, flush=True)
        return {kind: self.local(value) for kind, value in end["outputs"].items()}

    def handout(self, source):
        """Check the real LaTeX fixture, including independent table rows."""
        from collections import Counter

        import pymupdf as pdf

        mapping = Path(__file__).with_name("handout") / "zh.json"
        self.server.reference = json.loads(mapping.read_text(encoding="utf-8"))
        self.server.fragments = []
        source = source.resolve(strict=True)
        paths = self.run(
            "handout",
            file=source,
            endpoint="reference",
            pdf={"translate_table_text": True},
        )
        expected = Counter(self.server.reference.keys())
        actual = Counter(self.server.fragments)
        assert actual == expected, (expected - actual, actual - expected)
        assert self.report[-1]["unplaced"] == 0
        with pdf.open(source) as original, pdf.open(paths["mono"]) as translated:
            text = translated[0].get_text()
            assert all(
                s in text for s in ["测量科学", "测量次数", "标准误", "确定样本量"]
            ), text
            regions = json.loads(mapping.with_name("areas.json").read_bytes())
            for region, box in regions.items():
                opts = {"clip": pdf.Rect(box), "matrix": pdf.Matrix(2, 2)}
                before = original[0].get_pixmap(**opts).samples
                after = translated[0].get_pixmap(**opts).samples
                assert min(before) < 128 and before == after, region
        print("Verified all source fragments and six unchanged regions at 144 dpi.")

    def preview(self):
        for page, width in ((0, 0), (999, 270), (1, 9999)):
            raw = subprocess.check_output(
                [
                    *self.prefix,
                    self.exe,
                    "preview",
                    self.native(self.path),
                    str(page),
                    str(width),
                ],
                env=self.env,
                timeout=120,
            )
            head, body = raw.split(b"\n", 1)
            assert json.loads(head) == {
                "page_count": 4,
                "page_index": min(4, max(1, page)),
            }
            if width == 0:
                assert not body
            else:
                assert body.startswith(b"\x89PNG\r\n\x1a\n")
                w, h = struct.unpack(">II", body[16:24])
                assert abs(w - min(width, 1600)) <= 1 and 0 < h <= 2401, (w, h)

    def title_context(self):
        import pymupdf as pdf

        path = self.root / "分章标题.pdf"
        title = "Spectral imaging under pressure"
        section = "Optical sensor calibration"
        with pdf.open() as doc:
            for heading, body in [
                (title, "The initial setup records the ambient conditions."),
                ("", "The chamber remains stable over the loading range."),
                (section, "Measurements use the specified sampling frequency."),
                ("", "The second series confirms these earlier findings."),
            ]:
                page = doc.new_page(width=512, height=512)
                if heading:
                    page.insert_text((35, 51), heading, fontsize=19)
                page.insert_text((35, 178), body, fontsize=12)
            doc.save(path, deflate=True)

        def prompts(name, pages="", custom=""):
            before = len(self.server.requests)
            self.run(
                name,
                file=path,
                cache=True,
                pdf={"max_pages_per_part": 1, "pages": pages, "no_dual": True},
                translation={
                    "rpc_doclayout": f"http://127.0.0.1:{self.server.server_port}/title-layout",
                    "custom_system_prompt": custom,
                },
            )
            return [p for _, p in self.server.requests[before:]]

        def context(sent, words):
            prompt = next(p for p in sent if words in p)
            return prompt.split("## Here is the input:", 1)[0]

        first = prompts("title-context")
        p2 = context(first, "chamber remains")
        p4 = context(first, "second series")
        assert title in p2 and section not in p2, p2
        assert title in p4 and section in p4, p4
        # Same body and same engine, different user context and cache key.
        sparse = prompts("title-sparse", pages="2,4")
        custom = prompts("title-custom", custom="Use a formal register.")
        for sent in [sparse, custom]:
            for text in ["chamber remains", "second series"]:
                hint = context(sent, text)
                assert title not in hint and section not in hint, hint
        assert not prompts("title-repeat")

    def semantic_cells(self):
        """Protect a tagged cell even when the layout service missed the table."""
        import pymupdf as pdf

        source = self.root / "结构树单元格.pdf"
        cell = "Calcium concentration was hidden in the laboratory cell."
        prose = "Visible prose outside the laboratory table."
        with pdf.open() as doc:
            page = doc.new_page(width=512, height=512)
            # No grid lines or neighboring cells. Both runs fall below the
            # title box so the existing mock contributes no table geometry.
            for mcid, (text, y) in enumerate([(cell, 177), (prose, 355)]):
                page.insert_text((35, y), text, fontsize=12)
                stream = page.get_contents()[-1]
                doc.update_stream(
                    stream,
                    b"/Span << /MCID %d >> BDC\n" % mcid
                    + doc.xref_stream(stream)
                    + b"\nEMC",
                )
            tree, table, row, td, p, parents = [doc.get_new_xref() for _ in range(6)]
            doc.xref_set_key(doc.pdf_catalog(), "MarkInfo", "<< /Marked true >>")
            doc.xref_set_key(doc.pdf_catalog(), "StructTreeRoot", f"{tree} 0 R")
            doc.xref_set_key(page.xref, "StructParents", "0")
            doc.update_object(
                tree,
                f"<< /Type /StructTreeRoot /K [{table} 0 R {p} 0 R] "
                f"/ParentTree {parents} 0 R /ParentTreeNextKey 1 >>",
            )
            doc.update_object(parents, f"<< /Nums [0 [{td} 0 R {p} 0 R]] >>")
            for ref, tag, parent, child in [
                (table, "Table", tree, f"{row} 0 R"),
                (row, "TR", table, f"{td} 0 R"),
                (td, "TD", row, "0"),
                (p, "P", tree, "1"),
            ]:
                doc.update_object(
                    ref,
                    f"<< /Type /StructElem /S /{tag} /P {parent} 0 R "
                    f"/Pg {page.xref} 0 R /K {child} >>",
                )
            doc.save(source, deflate=True)

        for enabled in (False, True):
            before = len(self.server.requests)
            out = self.run(
                "tagged-cell-on" if enabled else "tagged-cell-off",
                file=source,
                terms=True,
                pdf={"translate_table_text": enabled, "no_dual": True},
                translation={
                    "rpc_doclayout": f"http://127.0.0.1:{self.server.server_port}/title-layout"
                },
            )
            # Check each channel independently, including all retries.
            # The outside paragraph verifies that the channel really ran.
            prompts = [p for _, p in self.server.requests[before:]]
            expert = "expert multilingual terminologist"
            for terms in (True, False):
                sent = "\n".join(p for p in prompts if (expert in p) == terms).lower()
                assert "visible prose outside" in sent, sent
                assert ("calcium" in sent) == enabled, sent

            with pdf.open(out["mono"]) as result:
                upper = result[0].get_text(clip=pdf.Rect(0, 0, 512, 256)).strip()
                lower = result[0].get_text(clip=pdf.Rect(0, 256, 512, 512))
                assert "实验" in lower and "Visible prose" not in lower, lower
                if enabled:
                    assert "实验" in upper and "Calcium" not in upper, upper
                else:
                    assert upper == cell, upper

    def layout_failures(self):
        # The override points to an ordinary text file. Test an actual loader
        # failure without touching the distributed library or exposing paths.
        invalid = self.root / f"{KEY}.dll"
        invalid.write_bytes(b"not a dynamic library")
        original = self.env
        self.env = {**original, "PDF2ZH_ORT_DYLIB": self.native(invalid)}
        before = len(self.server.requests)
        try:
            self.run(
                "bad-runtime",
                # The multiplication sign triggers local layout inference.
                file=self.root / "缓存.pdf",
                error="Visual C++ x64"
                if self.prefix or os.name == "nt"
                else "ONNX Runtime",
                pdf={"pages": "1"},
            )
        finally:
            self.env = original
        self.run(
            "bad-layout",
            error="远程版面分析失败",
            pdf={"pages": "1"},
            translation={
                "rpc_doclayout": f"http://127.0.0.1:{self.server.server_port}/bad-layout"
            },
        )
        assert len(self.server.requests) == before

    def documents(self):
        import pymupdf as pdf

        files = self.run(
            "selected",
            terms=True,
            pdf={
                "pages": "1,3",
                "only_include_translated_page": True,
                "watermark_output_mode": "both",
                "dual_translate_first": True,
            },
        )
        assert set(files) == {
            "dual",
            "mono",
            "mono_no_watermark",
            "dual_no_watermark",
            "glossary",
        }, files
        assert "光谱成像" in files.pop("glossary").read_text(encoding="utf-8-sig")
        for kind, path in files.items():
            dual = kind.startswith("dual")
            with pdf.open(path) as doc:
                assert len(doc) == 2
                assert doc.metadata["title"] == "数学排版测试"
                assert [row[1:] for row in doc.get_toc()] == [
                    ["Chapter one", 1],
                    ["Chapter three", 2],
                ], doc.get_toc()
                links = doc[0].get_links()
                assert len(links) == (4 if dual else 2), links
                assert all(
                    item.get("page") == 1
                    or item.get("uri") == "https://example.org/paper"
                    for item in links
                ), links
                assert ("Translated by PDFMathTranslate" in doc[0].get_text()) == (
                    "no_watermark" not in kind
                )
                for page, width in zip(doc, [440, 515]):
                    assert abs(page.rect.width - width * (2 if dual else 1)) < 0.01
                    left = page.get_text(clip=pdf.Rect(0, 0, width, page.rect.height))
                    assert "实验" in left and not PLACEHOLDER.search(left), left[:150]
                    if dual:
                        right = page.get_text(
                            clip=pdf.Rect(width, 0, 2 * width, page.rect.height)
                        )
                        assert "evidence" in right
                    assert page.get_pixmap(matrix=pdf.Matrix(0.5, 0.5)).width > 80
        files = self.run(
            "alternate",
            pdf={"pages": "1,3", "use_alternating_pages_dual": True, "no_mono": True},
        )
        assert set(files) == {"dual"}
        with pdf.open(files["dual"]) as doc:
            assert len(doc) == 8
            assert [i for i, p in enumerate(doc) if "实验" in p.get_text()] == [1, 5]
            assert doc[0].get_links()[0]["page"] == 4
            assert doc[1].get_links()[0]["page"] == 5
            assert [row[2] for row in doc.get_toc()] == [1, 3, 5, 7]
        files = self.run(
            "mixed",
            file=self.root / "扫描与文字.pdf",
            pdf={"auto_enable_ocr_workaround": True},
        )
        with pdf.open(files["mono"]) as doc:
            assert len(doc) == 4
            for i, p in enumerate(doc):
                text = p.get_text()
                assert "实验" in text and not PLACEHOLDER.search(text), (i, text[:160])
        files = self.run(
            "rotation",
            file=self.root / "短行旋转.pdf",
            pdf={"no_dual": False, "max_pages_per_part": 2},
        )
        with pdf.open(files["mono"]) as mono, pdf.open(files["dual"]) as dual:
            assert len(mono) == len(dual) == 4
            for i, turn in enumerate((90, 180, 270, 0)):
                w, h = (600, 400) if turn in (90, 270) else (400, 600)
                assert mono[i].rect == pdf.Rect(0, 0, w, h)
                assert dual[i].rect == pdf.Rect(0, 0, w * 2, h)
                assert "实验" in mono[i].get_text(), (turn, mono[i].get_text())
                assert (
                    "实验" in dual[i].get_text()
                    and "deliberately" in dual[i].get_text()
                )
        before = len(self.server.requests)
        files = self.run(
            "scan-terms",
            terms=True,
            file=self.root / "扫描与文字.pdf",
            pdf={
                "pages": "2",
                "only_include_translated_page": True,
                "auto_enable_ocr_workaround": True,
                "no_dual": True,
            },
        )
        assert set(files) == {"glossary", "mono"}
        assert "光谱成像" in files["glossary"].read_text(encoding="utf-8-sig")
        assert any(
            "expert multilingual terminologist" in p
            for _, p in self.server.requests[before:]
        )
        with pdf.open(files["mono"]) as mono:
            assert len(mono) == 1 and "实验" in mono[0].get_text()
        self.run("bad-key", endpoint="denied", error="密钥", pdf={"pages": "1"})
        self.run("bad-page", error="页码", pdf={"pages": "8"})
        self.run(
            "cold",
            file=self.root / "缓存.pdf",
            endpoint="cache-check",
            cache=True,
            pdf={"pages": "1", "no_dual": True},
        )
        before = len(self.server.requests)
        assert self.report[-1]["requests"] > 0
        self.run(
            "warm",
            file=self.root / "缓存.pdf",
            endpoint="cache-check",
            cache=True,
            pdf={"pages": "1", "no_dual": True},
        )
        assert len(self.server.requests) == before
        assert self.report[-1]["layout_cache_hits"] == 1
        assert all(
            row["peak_rss_bytes"] and row["peak_rss_bytes"] > 0 for row in self.report
        )

    def equations(self):
        """Display math stays pixel-identical, inline radicals move without prose."""
        import pymupdf as pdf

        source = (
            Path(__file__).resolve().parents[2]
            / "desktop/RustHost/vendor/brayer/tests/fixtures/math-page.pdf"
        )
        files = self.run("equations", file=source)
        with pdf.open(source) as original, pdf.open(files["mono"]) as mono:
            before, after = original[0], mono[0]
            text = after.get_text()
            assert "实验" in text and not PLACEHOLDER.search(text), text
            # "every" in the first line sits above a tall inline square root.
            # Carrying even its suffix along in the XObject produces stray text.
            assert "every" in before.get_text() and "very" not in text, text
            assert text.count("√") == before.get_text().count("√") == 2, text
            assert text.count("α") == before.get_text().count("α") == 2, text
            for region in [(196, 149, 415, 183), (251, 248, 358, 294)]:
                crops = [
                    page.get_pixmap(
                        matrix=pdf.Matrix(2, 2),
                        clip=pdf.Rect(*region),
                        colorspace=pdf.csGRAY,
                    ).samples
                    for page in (before, after)
                ]
                assert sum(p < 240 for p in crops[0]) > 500, region
                assert crops[0] == crops[1], region

    def logical_parts(self):
        """Exercise a sparse selection across three logical parts, with bounded groups."""
        import pymupdf as pdf

        path = self.root / "大文档分段.pdf"
        with pdf.open() as doc:
            for n in range(101):
                page = doc.new_page(width=400 + n, height=300)
                page.insert_text(
                    (32, 50), "Here are the findings of this study.", fontsize=14
                )
            doc.save(path, deflate=True)
        selected = (1, 2, 3, 4, 5, 50, 51, 100, 101)
        for width, total, groups in [
            (50, 3, {(1, 1), (1, 2), (2, 1), (3, 1)}),
            (0, 1, {(1, 1), (1, 2), (1, 3)}),
        ]:
            tag = f"parts-{width}"
            out = self.run(
                tag,
                file=path,
                pdf={
                    "no_dual": True,
                    "only_include_translated_page": True,
                    "pages": "1-5,50-51,100-101",
                    "max_pages_per_part": width,
                },
            )
            with pdf.open(out["mono"]) as mono:
                assert len(mono) == len(selected)
                for number, page in zip(selected, mono):
                    assert abs(page.rect.width - (399 + number)) < 0.1, (
                        number,
                        page.rect,
                    )
                    assert "实验" in page.get_text(), number
            events = json.loads((self.root / f"{tag}.json").read_text(encoding="utf8"))
            seen = set()
            for ev in events:
                if not ev["type"].startswith("progress_"):
                    continue
                assert ev["total_parts"] == total, ev
                if "group_index" in ev:
                    seen.add((ev["part_index"], ev["group_index"]))
            assert seen == groups, (seen, groups)

    def missing_ocr(self):
        """A text paper with a scanned insert works without optional OCR resources."""
        import pymupdf as pdf

        source = self.root / "含扫描封面.pdf"
        with pdf.open(self.root / "扫描与文字.pdf") as mixed, pdf.open() as combined:
            for _ in range(4):
                combined.insert_pdf(mixed, from_page=1, to_page=1)
            combined.insert_pdf(mixed, from_page=0, to_page=0)
            combined.save(source, deflate=True)
        before = len(self.server.requests)
        self.run(
            "scanned-80-percent",
            file=source,
            pdf={"pages": "-", "max_pages_per_part": 0},
            error="OCR",
        )
        assert len(self.server.requests) == before
        for tag, pages, skip, n in (
            ("cover", "1-3,5-99", False, 3),
            ("force-skip", "1-99", True, 4),
        ):
            out = self.run(
                tag,
                file=source,
                pdf={
                    "pages": pages,
                    "max_pages_per_part": 50,
                    "skip_scanned_detection": skip,
                    "only_include_translated_page": True,
                    "no_dual": True,
                },
            )
            assert self.report[-1]["skipped_scans"] == n, self.report[-1]
            with pdf.open(out["mono"]) as mono, pdf.open(source) as src:
                assert len(mono) == n + 1
                for i in range(n):
                    assert (
                        mono[i].get_pixmap().samples == src[i].get_pixmap().samples
                    ), i
                assert "实验" in mono[n].get_text()

    def picture_memory(self):
        """A large scientific poster has one captioned panel and 19 plain images."""
        import pymupdf as pdf

        source = self.root / "多图海报.pdf"
        panels = []
        with pdf.open() as doc, pdf.open() as tiles:
            page = doc.new_page(width=3460, height=3020)
            page.insert_text(
                (40, 78),
                "Scientific observations from repeated experiments",
                fontsize=36,
            )
            for index in range(20):
                left = 20 + 860 * (index % 4)
                top = 112 + 580 * (index // 4)
                rect = pdf.Rect(left, top, left + 840, top + 560)
                panels.append(rect)
                if index == 0:
                    tile = tiles.new_page(width=840, height=560)
                    for i, line in enumerate(
                        [
                            "These observations improve the data",
                            "these measurements show the effect",
                            "A laboratory compares the samples",
                            "Images show the effect of averaging",
                        ]
                    ):
                        tile.insert_text((45, 76 + 68 * i), line, fontsize=33)
                    pix = tile.get_pixmap(dpi=144)
                else:
                    rgb = bytes([index * 11, 225 - index * 4, 161 + 3 * index])
                    pix = pdf.Pixmap(pdf.csRGB, 84, 56, rgb * (84 * 56), False)
                page.insert_image(rect, pixmap=pix)
            doc.save(source, deflate=True)
        before = len(self.server.requests)
        out = self.run(
            "panels",
            file=source,
            pdf={"auto_enable_ocr_workaround": True, "no_dual": True},
        )
        with pdf.open(out["mono"]) as mono, pdf.open(source) as src:
            assert len(mono) == 1
            assert len(src[0].get_images()) == 20
            assert len(mono[0].get_image_info()) == 20
            for box in panels[1:]:
                sample = pdf.Rect(box.x0 + 40, box.y0 + 40, box.x0 + 72, box.y0 + 72)
                assert (
                    src[0].get_pixmap(clip=sample).samples
                    == mono[0].get_pixmap(clip=sample).samples
                )
            sent = " ".join(q for _, q in self.server.requests[before:]).lower()
            assert (
                "observations" in sent
                and "measurements" in sent
                and "laboratory" in sent
            ), sent
            assert self.report[-1]["unplaced"] == 0
            assert "实验" in mono[0].get_text(clip=panels[0]), mono[0].get_text()
            assert "实验" in mono[0].get_text(clip=pdf.Rect(0, 0, 3400, 110))

    def ocr_options(self):
        """Check OCR of pictures in native text, and CJK source on an image-only page."""
        import pymupdf as pdf

        path = self.root / "图中说明.pdf"
        with pdf.open() as doc, pdf.open() as labels:
            image = labels.new_page(width=320, height=100)
            image.insert_text(
                (18, 41), "These observations improve the data", fontsize=14
            )
            image.insert_text(
                (18, 57), "these measurements show the effect", fontsize=14
            )
            page = doc.new_page(width=440, height=640)
            page.insert_text(
                (32, 50),
                "This heading provides context for the experiment.",
                fontsize=13,
            )
            page.insert_image(
                pdf.Rect(36, 150, 356, 250), pixmap=image.get_pixmap(dpi=216)
            )
            doc.save(path, deflate=True)

        for tag, min_length, split in (
            ("joined", 1, 0.2),
            ("split", 1, 1.5),
            ("skip", 1000, 0.2),
        ):
            before = len(self.server.requests)
            out = self.run(
                f"label-{tag}",
                file=path,
                translation={"min_text_length": min_length},
                pdf={
                    "auto_enable_ocr_workaround": True,
                    "split_short_lines": True,
                    "short_line_split_factor": split,
                },
            )
            prompts = [p for _, p in self.server.requests[before:]]
            with pdf.open(out["mono"]) as mono:
                text = mono[0].get_text()
            if tag == "skip":
                assert not prompts, prompts
                assert "This heading" in text and "实验" not in text, text
                continue
            parts = []
            for prompt in prompts:
                for item in json.loads(prompt.rsplit("## Here is the input:", 1)[1]):
                    if "This heading" not in item["input"]:
                        parts.append(item["input"])
            assert len(parts) == (1 if tag == "joined" else 2), parts
            source_text = " ".join(parts).lower()
            assert "observations" in source_text and "measurements" in source_text, (
                source_text
            )
            assert text.count("实验") >= 2 and "This heading" not in text, text
        # The native warmup sees the two headings. Only OCR sees the label
        # on the second page, after the first logical part has been released.
        mixed = self.root / "分段图中术语.pdf"
        with pdf.open() as doc, pdf.open(path) as picture:
            intro = doc.new_page(width=440, height=640)
            intro.insert_text(
                (32, 50),
                "Our preliminary research confirms this hypothesis.",
                fontsize=13,
            )
            doc.insert_pdf(picture)
            doc.save(mixed, deflate=True)
        before = len(self.server.requests)
        out = self.run(
            "picture-terms",
            endpoint="picture-terms",
            file=mixed,
            terms=True,
            pdf={"auto_enable_ocr_workaround": True, "no_dual": True},
        )
        prompts = [p for _, p in self.server.requests[before:]]
        expert = "expert multilingual terminologist"
        sources = "\n".join(
            p.rsplit("Input Text:", 1)[-1] for p in prompts if expert in p
        ).lower()
        assert sources.count("preliminary research") == 1, sources
        assert sources.count("this heading") == 1, sources
        assert sources.count("observations") == 1, sources
        assert any("图中观测" in p and expert not in p for p in prompts), prompts
        rows = out["glossary"].read_text(encoding="utf-8-sig")
        assert rows.count("图中观测") == 1, rows
        # A table extending over both a native row and an embedded picture
        # must leave those strings out of *both* language-model endpoints.
        blocked = self.root / "排除图表.pdf"
        with pdf.open(mixed) as doc:
            doc[1].insert_text(
                (32, 320), "Confidential register inside the table.", fontsize=12
            )
            doc.save(blocked, deflate=True)
        before = len(self.server.requests)
        out = self.run(
            "filtered-terms",
            terms=True,
            file=blocked,
            pdf={
                "auto_enable_ocr_workaround": True,
                "translate_table_text": False,
                "no_dual": True,
            },
            translation={
                "rpc_doclayout": f"http://127.0.0.1:{self.server.server_port}/table-layout"
            },
        )
        prompts = [p for _, p in self.server.requests[before:]]
        for terms in (True, False):
            sent = "\n".join(p for p in prompts if (expert in p) == terms).lower()
            assert "preliminary research" in sent and "this heading" in sent, sent
            for protected in ("confidential", "observations", "measurements"):
                assert protected not in sent, sent
        with pdf.open(out["mono"]) as translated:
            assert "Confidential register" in translated[1].get_text()
        path = self.root / "中文扫描.pdf"
        with pdf.open() as doc, pdf.open() as original:
            image = original.new_page(width=440, height=300)
            image.insert_text(
                (40, 68),
                "本研究介绍实验结果和观察方法",
                fontname="china-s",
                fontsize=18,
            )
            image.insert_text(
                (40, 96), "研究人员使用光谱成像技术", fontname="china-s", fontsize=18
            )
            page = doc.new_page(width=440, height=300)
            page.insert_image(page.rect, pixmap=image.get_pixmap(dpi=216))
            doc.save(path, deflate=True)
        before = len(self.server.requests)
        out = self.run(
            "ocr-chinese",
            file=path,
            endpoint="latin",
            languages=("zh", "en"),
            pdf={"auto_enable_ocr_workaround": True},
        )
        sent = "".join(prompt for _, prompt in self.server.requests[before:])
        with pdf.open(out["mono"]) as mono:
            text = mono[0].get_text()
        assert "研究" in sent and "实验" in sent, sent
        assert "Research" in text and "findings" in text, text

    def custom_symbols(self):
        """The anchored character override applies inside a longer text run."""
        import pymupdf as pdf

        path = self.root / "公式字符规则.pdf"
        with pdf.open() as source:
            page = source.new_page(width=440, height=300)
            page.insert_text(
                (36, 42),
                "The first @ marker is part of a longer sentence.",
                fontsize=13,
            )
            page.insert_text(
                (36, 95), "The second @@ pair must stay together.", fontsize=13
            )
            page.insert_text(
                (36, 134), "Diagnostic sample.", fontname="cour", fontsize=12
            )
            source.save(path, deflate=True)

        for name, char, font in [
            ("custom-symbols", "^@$", "^Courier$"),
            ("custom-advanced", r"^(?=@).\Z", r"(?i)^(?!.*bold)Cou(?<=ou)rier$"),
            (
                "custom-backref",
                r"(?<!A)@(?!B)",
                r"(?i)^(?!CourierNew)Cou(?P<r>r)ie(?P=r)$",
            ),
        ]:
            before = len(self.server.requests)
            out = self.run(
                name,
                file=path,
                terms=True,
                pdf={"formular_char_pattern": char, "formular_font_pattern": font},
            )
            sent = "".join(prompt for _, prompt in self.server.requests[before:])
            assert "marker" in sent and "pair" in sent and "Diagnostic" not in sent, (
                sent
            )
            with pdf.open(out["mono"]) as mono:
                text = mono[0].get_text()
                assert "实验" in text and "marker" not in text and "pair" not in text, (
                    text
                )
                assert text.count("@") == 3 and "Diagnostic sample." in text, text
                assert not PLACEHOLDER.search(text), text

    def covered_prose(self):
        """Only visible text can be translated or sent to the terminology model."""
        import pymupdf as pdf

        path = self.root / "覆盖与高亮.pdf"
        visible = [
            "Spectral imaging is the topic of this document.",
            "The highlighted measurements remain available.",
            "The replacement describes an ordinary result.",
            "The bottom paragraph remains visible.",
        ]
        with pdf.open() as source:
            page = source.new_page(width=480, height=390)

            def put(y, text):
                page.insert_text((36, y), text, fontsize=13)

            put(50, visible[0])
            put(110, "The hidden evidence contains the word pistachio.")
            blank = pdf.Rect(20, 82, 450, 126)
            page.draw_rect(blank, color=None, fill=(1, 1, 1))
            put(174, visible[1])
            page.draw_rect(
                (20, 152, 440, 190), color=None, fill=(1, 1, 0), fill_opacity=0.25
            )
            put(240, "Previous version contains the word marigold.")
            page.draw_rect((20, 209, 470, 264), color=None, fill=(0.95, 0.95, 0.95))
            put(240, visible[2])
            put(330, visible[3])
            source.save(path, deflate=True)
        before = len(self.server.requests)
        out = self.run(
            "covered-prose",
            terms=True,
            file=path,
            pdf={"no_dual": True},
        )
        prompts = [p for _, p in self.server.requests[before:]]
        for extraction in [False, True]:
            data = " ".join(
                p.lower()
                for p in prompts
                if ("expert multilingual terminologist" in p) == extraction
            )
            assert "pistachio" not in data and "marigold" not in data, data
            assert "highlighted" in data and "replacement" in data, data
        end = json.loads((self.root / "covered-prose.json").read_bytes())[-1]
        assert end["total_valid_character_count"] == sum(map(len, visible)), end
        assert end["unplaced_lines"] == 0
        with pdf.open(out["mono"]) as mono:
            page = mono[0]
            assert min(page.get_pixmap(clip=blank).samples) == 255
            for y in [50, 174, 240, 330]:
                assert "实验" in page.get_text(clip=pdf.Rect(5, y - 24, 475, y + 22)), (
                    page.get_text()
                )

    def inline_math(self):
        """A generic font supplies prose, Greek, math and literal protocol tags."""
        import pymupdf as pdf

        cases = [
            ("signal", "α = β + γ"),
            ("level", "μ ± σ"),
            ("threshold", "θ ≤ 0.05"),
            ("sum", "x² + y² = z²"),
            ("scale", "−1.5 × 10³"),
            ("probability", "p ≥ 0.9"),
            ("result", "x^2+y^2=z^2"),
        ]
        lines = [f"The {noun} {expr} was confirmed." for noun, expr in cases]
        lines += [
            "The signal {v0} was tested [17].",
            "See also {v0} and www.example.com.",
            "The level <s1>parameter</s1> is positive.",
        ]
        path = self.root / "正文与行内公式.pdf"
        with pdf.open() as doc:
            page = doc.new_page(width=540, height=60 + 44 * len(lines))
            page.insert_font(fontname="Prose", fontbuffer=pdf.Font("helv").buffer)
            for i, line in enumerate(lines):
                page.insert_text((36, 44 + 44 * i), line, fontname="Prose", fontsize=14)
            assert page.get_text().splitlines() == lines
            doc.save(path, deflate=True)

        before = len(self.server.requests)
        out = self.run("inline-math", file=path, pdf={"no_dual": True})
        prompts = [p for _, p in self.server.requests[before:]]
        # The fixture replaces *all* prose with Chinese, including anything
        # incorrectly sent outside a formula or identifier placeholder.
        data = "\n".join(p.rsplit("## Here is the input:", 1)[-1] for p in prompts)
        assert all(noun in data for noun, _ in cases) and "parameter" in data, data
        for _, expr in cases:
            assert expr not in data, data
        assert not any(c in data for c in "αβγμ±σθ≤²−×³≥^"), data
        assert "www.example.com" not in data and "[17]" not in data, data
        assert self.report[-1]["unplaced"] == 0
        with pdf.open(out["mono"]) as doc:
            page = doc[0]
            texts = [
                "".join(
                    page.get_text(
                        clip=pdf.Rect(0, 18 + 44 * i, 540, 62 + 44 * i)
                    ).split()
                )
                for i in range(len(lines))
            ]
            for i, (_, expr) in enumerate(cases):
                expected = "".join(expr.split())
                assert texts[i].count(expected) == 1 and "实验" in texts[i], texts
            for text, markers in zip(
                texts[len(cases) :],
                [("{v0}", "[17]"), ("{v0}", "www.example.com"), ("<s1>", "</s1>")],
                strict=True,
            ):
                assert "实验" in text and all(text.count(m) == 1 for m in markers), (
                    texts
                )

    def footnotes(self):
        """Superscript numbers must survive translation, in their original position."""
        import pymupdf as pdf

        source = self.root / "脚注上标.pdf"
        files = self.run("footnotes", file=source)
        with pdf.open(source) as original, pdf.open(files["mono"]) as mono:
            for n, y in enumerate((420, 438), start=11):
                rect = pdf.Rect(30, y - 13, 40, y)
                matrix = pdf.Matrix(3, 3)
                before = original[0].get_pixmap(clip=rect, matrix=matrix).samples
                after = mono[0].get_pixmap(clip=rect, matrix=matrix).samples
                assert min(before) < 80 and before == after, n
                text = mono[0].get_text(clip=pdf.Rect(28, y - 14, 445, y + 3))
                assert str(n) in text and "实验" in text and "report" not in text, text

    def cjk(self):
        import pymupdf as pdf

        path, strings = cjk(self.root)
        before = len(self.server.requests)
        outputs = self.run("cjk", file=path, endpoint="latin", languages=("zh", "en"))
        sent = "".join(
            "".join(prompt.split()) for _, prompt in self.server.requests[before:]
        )
        with (
            pdf.open(path) as src,
            pdf.open(outputs["dual"]) as pair,
            pdf.open(outputs["mono"]) as mono,
        ):
            left = "".join(pair[0].get_text(clip=src[0].rect).split())
            translated = "".join(mono[0].get_text().split())
            for s in strings:
                stripped = "".join(s.split())
                assert stripped in left, left
                assert stripped[:4] in sent, (stripped, sent[-1200:])
                assert stripped[:4] not in translated, translated
            assert translated.count("Researchfindings.") >= len(strings), translated
            assert "資料保留" in translated and "資料保留" not in sent
            note = pdf.Rect(478, 46, 514, 120)
            a = src[0].get_pixmap(clip=note, matrix=pdf.Matrix(2, 2))
            b = mono[0].get_pixmap(clip=note, matrix=pdf.Matrix(2, 2))
            assert min(a.samples) < 80 and a.samples == b.samples

    def scripts(self):
        import pymupdf as pdf

        path = self.root / "languages.pdf"
        with pdf.open() as src:
            page = src.new_page(width=520, height=140)
            page.insert_text(
                (32, 70),
                "The results show an improvement in the measurements.",
                fontsize=17,
            )
            src.save(path)
        for lang, answer in SCRIPTS.items():
            outputs = self.run(
                "script-" + lang,
                file=path,
                endpoint="script/" + lang,
                languages=("en", lang),
                pdf={"no_dual": True},
            )
            with pdf.open(outputs["mono"]) as doc:
                page = doc[0]
                text = page.get_text().strip()
                expected = {answer}
                # MuPDF 1.25 reports the final RTL full stop in visual order.
                # The letters must remain in logical order and copy intact.
                if lang in {"ar", "he"}:
                    expected.add("." + answer.removesuffix("."))
                assert text in expected, (lang, text)
                pix = page.get_pixmap(matrix=pdf.Matrix(2, 2))
                assert min(pix.samples) < 80
                pix.save(self.root / f"script-{lang}.png")

    def graphics(self):
        import pymupdf as pdf

        for keep in [True, False]:
            files = self.run(
                "retain" if keep else "clean",
                file=self.root / "装饰与表格.pdf",
                debug=keep,
                pdf={
                    "no_remove_non_formula_lines": keep,
                    "translate_table_text": not keep,
                    "enhance_compatibility": keep,
                    "use_alternating_pages_dual": True,
                },
            )
            with pdf.open(files["mono"]) as mono, pdf.open(files["dual"]) as dual:
                text = mono[0].get_text()
                assert "实验" in text
                assert len(dual) == 2
                assert "实验" in dual[int(not keep)].get_text()
                assert "Review these" in dual[int(keep)].get_text()
                assert ("Sample option" in text) == keep, text
                lines = mono[0].get_drawings()

                def count(rgb, lines=lines):
                    return sum(line["color"] == rgb for line in lines)

                assert count((1, 0, 0)) == int(keep), lines
                assert count((0, 1, 0)) == 1, lines
                assert count((0, 0, 1)) == 8, lines
                # Legacy lines are stroked segments. The typesetter emits a
                # filled rectangle, narrowed to the length of the Chinese text.
                (underline,) = [
                    mark
                    for mark in lines
                    if (mark["color"] or mark["fill"]) == (0, 0, 0)
                ]
                rect = underline["rect"]
                assert abs((rect.y0 + rect.y1) / 2 - 173.5) < 0.1, rect
                assert abs(rect.x0 - 40) < 0.1, rect
                if keep:
                    assert underline["type"] == "s" and abs(rect.x1 - 241) < 0.1
                else:
                    assert underline["type"] == "f" and abs(rect.height - 0.8) < 0.1
                    (word,) = mono[0].get_text(
                        "words", clip=pdf.Rect(30, 149, 250, 187)
                    )
                    assert "实验" in word[4] and abs(rect.x1 - word[2]) < 0.1, word
                assert len(mono[0].get_image_info()) == 1

    def parent_exit(self):
        """A killed supervisor cannot run its normal process-tree cleanup."""
        if self.prefix or not hasattr(os, "pidfd_open"):
            return
        import select
        import shlex
        from contextlib import ExitStack

        # Keep a grandchild alive even if the translator itself is killed.
        # Both sleepers have a finite fallback lifetime on a regression.
        provider = self.root / "translator.py"
        provider.write_text(
            "from pathlib import Path\n"
            "import os, subprocess, sys\n"
            "child = subprocess.Popen(['/bin/sleep', '30'])\n"
            "result = Path(sys.argv[1])\n"
            "tmp = result.with_suffix('.tmp')\n"
            "tmp.write_text(f'{os.getppid()} {os.getpid()} {child.pid}')\n"
            "tmp.replace(result)\n"
            "child.wait()\n"
        )
        ready = self.root / "translator.pids"
        data = json.loads(self.boot("parent-exit", pdf={"pages": "1"}))
        data["settings"]["translation"]["pool_max_workers"] = 1
        data["settings"]["translate_engine_settings"] = {
            "translate_engine_type": "CLITranslator",
            "clitranslator_command": shlex.join(
                [sys.executable, str(provider), str(ready)]
            ),
        }
        with (
            subprocess.Popen(
                [self.exe, "translate-json"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                encoding="utf-8",
                env=self.env,
                cwd=self.root,
            ) as parent,
            ExitStack() as stack,
        ):
            try:
                parent.stdin.write(json.dumps(data) + "\n")
                parent.stdin.flush()
                deadline = time.monotonic() + 150
                while not ready.exists():
                    if parent.poll() is not None:
                        raise AssertionError(parent.communicate())
                    assert time.monotonic() < deadline, "translator never started"
                    time.sleep(0.1)
                pids = [int(pid) for pid in ready.read_text().split()]
                assert len(pids) == 3 and all(os.getpgid(p) == pids[0] for p in pids)
                fds = []
                for pid in pids:
                    fd = os.pidfd_open(pid)
                    stack.callback(os.close, fd)
                    fds.append(fd)
                parent.kill()
                parent.wait(timeout=5)
                for pid, fd in zip(pids, fds, strict=True):
                    assert select.select([fd], [], [], 5)[0], ("orphaned process", pid)
                assert not list((self.root / "parent-exit").glob("*.pdf"))
                print("Verified abrupt parent exit reaps worker and translator tree.")
            finally:
                if parent.poll() is None:
                    parent.kill()

    def suspect_responses(self):
        """Do not persist prose echoes or truncated answers as good translations."""
        import pymupdf as pdf

        self.server.suspect = []
        texts = [
            f"Our {subject} demonstrate that {item} yields a substantial increase "
            "in the accuracy of the predicted experimental outcomes."
            for subject, item in (
                ("results", "the method"),
                ("results", "the new method"),
                ("results", "{v0}"),
                ("<s1>results</s1>", "the method"),
            )
        ] + [
            "相关实验结果表明这种处理方法可以显著改善数据的质量并降低测量误差。",
            (
                "Evaluation of these experimental observations confirms that the proposed "
                "treatment substantially improves the quality of the measurements."
            ),
            (
                "Several independent experiments confirmed that adding a small amount of salt "
                "to the mixture changes the initial speed of the chemical reaction."
            ),
        ]
        source = self.root / "错误响应.pdf"
        with pdf.open() as doc:
            page = doc.new_page(width=780, height=320)
            for i, content in enumerate(texts[-3:]):
                page.insert_text(
                    (42, 72 + 77 * i),
                    content,
                    fontname="helv" if i else "china-s",
                    fontsize=10,
                )
            doc.save(source)
        options = {
            "file": source,
            "languages": ("auto", "fr"),
            "endpoint": "suspect",
            "cache": True,
            "pdf": {
                "disable_rich_text_translate": True,
                "no_dual": True,
                "skip_scanned_detection": True,
                "translate_table_text": False,
            },
            "translation": {"pool_max_workers": 1},
        }
        # Raw prompts intentionally return the unfiltered reply to the caller.
        # Even identical repeats must reach the upstream when it is invalid.
        settings = json.loads(self.boot("bad-response", **options))["settings"]
        frames = [{"settings": settings}]
        for i, content in enumerate([*texts, texts[-1]]):
            structured = i < len(texts)
            if structured:
                prompt = "## Here is the input:\n\n" + json.dumps(
                    [{"id": 0, "input": content}]
                )
            else:
                prompt = (
                    "Translate into French. Output the translation only.\n\n" + content
                )
            for _ in range(2):
                frames.append(
                    {
                        "id": len(frames),
                        "text": prompt,
                        "kind": "prompt",
                        "json_mode": structured,
                    }
                )
        proc = subprocess.run(
            [*self.prefix, self.exe, "provider-json"],
            input="".join(json.dumps(f) + "\n" for f in frames),
            capture_output=True,
            encoding="utf-8",
            check=True,
            timeout=150,
            env=self.env,
            cwd=self.root,
        )
        results = [json.loads(row) for row in proc.stdout.splitlines()[1:]]
        assert len(results) == len(frames) - 1
        assert all(
            not r.get("error") and r["cache_hit"] is False and not r.get("coalesced")
            for r in results
        ), results
        assert [self.server.suspect.count(t) for t in texts] == [2] * 6 + [4]
        self.server.suspect.clear()
        # On the document path the same replies should trigger retries and
        # a task error, without making a broken PDF available to the user.
        self.run("bad-response", error="有效译文", **options)
        assert self.server.suspect.count(texts[-1]) >= 2, self.server.suspect
        assert self.server.suspect.count(texts[-2]) >= 2
        print(
            "Rejected echoed and truncated replies without caching or publishing.",
            flush=True,
        )

    def cancel(self):
        with subprocess.Popen(
            [*self.prefix, self.exe, "translate-json"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            encoding="utf-8",
            env=self.env,
            cwd=self.root,
        ) as child:
            try:
                child.stdin.write(
                    self.boot("cancel", endpoint="slow", pdf={"pages": "1"})
                )
                child.stdin.flush()
                assert self.server.reached.wait(150), (
                    "request did not reach the slow provider"
                )
                out, err = child.communicate(input="cancel\n", timeout=16)
                assert (
                    child.returncode != 0
                    and '"finish"' not in out
                    and KEY not in out + err
                )
                assert not list((self.root / "cancel").glob("*.pdf"))
            finally:
                self.server.release.set()
                if child.poll() is None:
                    child.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--client",
        type=Path,
        help="Python interpreter with only the optional wheel installed",
    )
    parser.add_argument("--wine", type=Path)
    parser.add_argument(
        "--handout",
        type=Path,
        help="Only typeset the PDF from handout/averaging.tex with the local Chinese reference",
    )
    parser.add_argument(
        "--pictures",
        action="store_true",
        help="Also check peak memory and pixel preservation on a 20-panel poster",
    )
    parser.add_argument(
        "--without-ocr",
        action="store_true",
        help="Only test mixed content with the 35 basic resources and no OCR models",
    )
    parser.add_argument(
        "--scripts",
        action="store_true",
        help="Also check eleven writing-system and font fallbacks",
    )
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Adapter) as server:
        server.requests = []
        server.reached = threading.Event()
        server.release = threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            test = Validate(args, server)
            if args.handout:
                test.handout(args.handout)
                (test.root / "results.json").write_text(
                    json.dumps(test.report, indent=2)
                )
                return
            if args.without_ocr:
                test.missing_ocr()
                (test.root / "results.json").write_text(
                    json.dumps(test.report, indent=2)
                )
                print(
                    "Verified mixed and image-only page handling without OCR models.",
                    flush=True,
                )
                return
            test.preview()
            test.layout_failures()
            test.title_context()
            test.semantic_cells()
            if args.client:
                subprocess.run(
                    [
                        args.client.absolute(),
                        Path(__file__).resolve(),
                        "--client-test",
                        str(test.root),
                        str(server.server_port),
                    ],
                    cwd=test.root,
                    env=test.env,
                    check=True,
                    timeout=360,
                )
            test.documents()
            test.equations()
            test.custom_symbols()
            test.inline_math()
            test.covered_prose()
            test.logical_parts()
            test.ocr_options()
            if args.pictures:
                test.picture_memory()
            test.footnotes()
            test.graphics()
            test.cjk()
            if args.scripts:
                test.scripts()
            test.suspect_responses()
            test.parent_exit()
            test.cancel()
            (test.root / "results.json").write_text(json.dumps(test.report, indent=2))
        finally:
            server.release.set()
            server.shutdown()
    print(
        "Verified document composition, navigation, OCR, cache, cancellation and errors.",
        flush=True,
    )


if __name__ == "__main__":
    if sys.argv[1:2] == ["--client-test"]:
        client_test(Path(sys.argv[2]), int(sys.argv[3]))
    else:
        main()
