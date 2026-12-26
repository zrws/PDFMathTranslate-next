"""Exercise the shipped native CLI from a clean, disposable profile.

The default suite uses the Python standard library and does not start a
translation. Add --compare-python from an environment with the legacy source
dependencies to compare all argparse fields. --assets additionally translates
a generated PDF using an in-process loopback service and requires PyMuPDF.
"""

import argparse
import ast
import hashlib
import importlib
import io
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import zipfile
from http.server import ThreadingHTTPServer
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SECRET = "cli-test-private-value"
SIGNATURE = "4be2d476bb100717d50e89c6d198443a4e3c408f84ff2b493f340b53ea743d51"


def compare_python(help_text):
    sys.path.insert(0, str(REPO / "source"))
    from pdf2zh_next.config.cli_env_model import CLIEnvSettingsModel
    from pdf2zh_next.config.main import build_args_parser

    # The Rust schema shares one detail object between body and term
    # providers. Expand the latter using the same public TOML names as Python.
    source = REPO / "desktop/RustHost/service/src/settings/defaults.json"
    stored = json.loads(source.read_text(encoding="utf-8"))
    for engine in stored.pop("engines"):
        name = engine["translate_engine_type"].lower()
        stored[name] = False
        if len(engine) > 1:
            stored[f"{name}_detail"] = engine
        if engine.get("support_llm") == "yes":
            stored[f"term_{name}"] = False
            stored[f"term_{name}_detail"] = {
                k if k in ("translate_engine_type", "support_llm") else "term_" + k: v
                for k, v in engine.items()
            }
    original = CLIEnvSettingsModel().model_dump(mode="json")
    assert stored == original, "Rust defaults differ from CLIEnvSettingsModel"

    parser, _ = build_args_parser()
    kinds = {}
    for action in parser._actions:
        if action.dest == "help":
            continue
        name = action.dest.replace("-", "_")
        if action.nargs == "*":
            assert name == "input_files"
            kinds[name] = "set"
            continue
        kinds[name] = (
            action.type.__name__ if action.type else "+" if action.const else "-"
        )
        (flag,) = action.option_strings
        assert re.search(re.escape(flag) + r"(?=\s|$)", help_text), flag
        if not action.type:
            assert (flag + " (=false)" in help_text) == (kinds[name] == "-"), flag
    rows = "".join(f"{name}:{kinds[name]}\n" for name in sorted(kinds))
    actual = hashlib.sha256(rows.encode()).hexdigest()
    assert actual == SIGNATURE, (len(kinds), actual)
    tree = ast.parse((REPO / "source/pdf2zh_next/gui.py").read_text(encoding="utf-8"))
    labels = next(
        ast.literal_eval(node.value)
        for node in tree.body
        if isinstance(node, ast.Assign)
        and any(getattr(t, "id", "") == "lang_map" for t in node.targets)
    )
    stored = REPO / "desktop/RustHost/service/src/settings/languages.json"
    assert json.loads(stored.read_text(encoding="utf-8")) == {
        k.lower(): v for k, v in labels.items()
    }
    print(
        f"Matched all Python defaults, {len(kinds)} CLI fields and {len(labels)} language names",
        flush=True,
    )


def create_long_pdf(path):
    """A real 10,001-page document with only the last page containing text."""
    import pymupdf

    with pymupdf.open() as doc:
        last = doc.new_page()
        last.insert_text(
            (48, 72), "This final page describes the spectral imaging method."
        )
        real = last.xref
        parent = int(doc.xref_get_key(real, "Parent")[1].split()[0])
        # Appending pages through the high-level API repeatedly rebuilds the
        # page tree. Insert the blank objects first, then attach them once.
        kids = []
        blank = f"<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 595 842] >>"
        for _ in range(10_000):
            xref = doc.get_new_xref()
            doc.update_object(xref, blank)
            kids.append(f"{xref} 0 R")
        kids.append(f"{real} 0 R")
        doc.xref_set_key(parent, "Kids", "[" + " ".join(kids) + "]")
        doc.xref_set_key(parent, "Count", str(len(kids)))
        doc.save(path)
    with pymupdf.open(path) as doc:
        assert len(doc) == 10_001
        assert not doc[0].get_text()
        assert "spectral imaging" in doc[-1].get_text()


class CLI:
    def __init__(self, root, binary, ort):
        self.root = root
        self.binary = binary.resolve(strict=True)
        self.home = root / "home"
        self.home.mkdir()
        self.env = {
            k: v
            for k, v in os.environ.items()
            if not k.upper().replace("-", "_").startswith("PDF2ZH_")
        }
        self.env["PDF2ZH_HOME"] = str(self.home)
        self.env["NO_PROXY"] = self.env["no_proxy"] = "localhost,127.0.0.1"
        for key in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"):
            self.env[key] = self.env[key.lower()] = "http://127.0.0.1:9"
        if ort:
            self.env["PDF2ZH_ORT_DYLIB"] = str(ort.resolve(strict=True))

    def run(self, *args, extra=None, success=True, timeout=20):
        call = subprocess.run(
            [self.binary, *args],
            cwd=self.root,
            capture_output=True,
            check=False,
            env=self.env | (extra or {}),
            timeout=timeout,
            encoding="utf-8",
        )
        logs = call.stdout + call.stderr
        assert SECRET not in logs and "fixture-only-no-live-credentials" not in logs
        assert "panicked at" not in logs
        assert (call.returncode == 0) == success, (
            args[:1],
            call.returncode,
            logs[-280:],
        )
        return call

    def disconnected(self, *args, status=0, close_stderr=False, timeout=20):
        # Closing the reader before spawn is deterministic even when all of
        # --help fits in a pipe buffer. Rust's println! aborts a release build.
        read, write = os.pipe()
        os.close(read)
        try:
            call = subprocess.run(
                [self.binary, *args],
                cwd=self.root,
                stdout=subprocess.PIPE if close_stderr else write,
                stderr=write if close_stderr else subprocess.PIPE,
                input=b"{}\\n",
                env=self.env,
                check=False,
                timeout=timeout,
            )
        finally:
            os.close(write)
        logs = (call.stdout or b"") + (call.stderr or b"")
        assert call.returncode == status, (call.returncode, logs[-180:])
        assert b"panicked" not in logs and b"Broken pipe" not in logs
        # Translation may already have reported asset verification to
        # stderr before the first progress event reaches the broken pipe.
        if status == 0 and "--json" not in args:
            assert not logs, logs[-180:]

    def baseline(self, compare):
        result = self.run("--help", extra={"PDF2ZH_QPS": "bad"})
        assert "--report-interval" in result.stdout and "--webui" in result.stdout
        assert self.run("-h").stdout == result.stdout
        self.disconnected("--help")
        self.disconnected("-V")
        self.disconnected("--unsupported", close_stderr=True, status=1)
        self.disconnected("translate-json", status=1)
        if compare:
            compare_python(result.stdout)
        version = self.run("-V").stdout
        assert self.run("--version").stdout == version and "Rust" in version
        paper = self.root / "not-a-real-document.pdf"
        paper.write_bytes(b"%PDF-1.7\n%%EOF\n")
        invalid = self.root / "invalid.toml"
        invalid.write_text(
            f"openai=true\n[openai_detail]\nopenai_api_key='{SECRET}", encoding="utf-8"
        )
        failures = [
            ["--unsupported-option=" + SECRET],
            ["--config-file", invalid],
            ["--config-file", "missing.toml"],
            ["--api"],
            ["--lang", "ja"],
            ["--qps=0"],
            ["--term-qps=0"],
            ["--report-interval=0.049"],
            ["--report-interval=NaN"],
            ["--pool-max-workers=-3"],
            ["--term-pool-max-workers=-1"],
            ["--no-mono", "--no-dual"],
            ["--max-pages-per-part=-1"],
            ["--non-formula-line-iou-threshold=-0.2"],
            ["--figure-table-protection-threshold=1.1"],
            ["--split-short-lines", "--short-line-split-factor=0.05"],
            ["--watermark-output-mode=bad"],
            ["--primary-font-family=bad"],
            ["--formular-char-pattern=["],
            ["--min-text-length=-10"],
            ["--share"],
            ["--gui", "--server-port=65536"],
            ["--generate-offline-assets=one", "--restore-offline-assets=two"],
            ["--resource-tier=unknown"],
            ["--rpc-doclayout=https://user:" + SECRET + "@invalid.test"],
            ["--json=wrong"],
            [
                "--clitranslator",
                "--clitranslator-command=",
                "--clitranslator-timeout=0",
            ],
            ["--openai", "--openai-base-url=https://user:" + SECRET + "@invalid.test"],
            ["--term-deepseek", "--term-deepseek-thinking-mode=invalid"],
            ["--pages=2-1"],
            ["--pages=1,,2"],
            ["--pages=0"],
        ]
        env = {"PDF2ZH_OPENAI_API_KEY": SECRET, "PDF2ZH_TERM_DEEPSEEK_API_KEY": SECRET}
        for args in failures:
            call = self.run(*args, paper, success=False, extra=env)
            assert call.stderr.strip(), args[:1]
            assert not any(self.home.rglob("*")), args[0].split("=")[0]
        self.run(paper, extra={"pdf2zh-qps": "bad"}, success=False)
        self.run("--gui", extra={"PDF2ZH_SHARE": "true"}, success=False)
        assert not any(self.home.rglob("*")), "failed commands created persistent state"
        offline = self.root / "离线资源"
        offline.mkdir()
        invalid = offline / "offline_assets_old.zip"
        with zipfile.ZipFile(invalid, "w") as archive:
            archive.writestr("../unlisted.csv", b"outside")
            archive.writestr("fonts/GoNotoKurrent-Bold.ttf", b"invalid")
        self.run("--restore-offline-assets", invalid, success=False)
        self.run("--restore-offline-assets", offline, success=False)
        assert not any(self.home.rglob("*")), "invalid ZIP changed the asset cache"
        assert not any(self.root.rglob("unlisted.csv"))
        print(
            f"CLI help, version and {len(failures) + 4} failure paths passed",
            flush=True,
        )

    def single_han_labels(self, output):
        import pymupdf

        paper = self.root / "labels.pdf"
        labels = {
            "年": "year",
            "月": "month",
            "日": "day",
            "癌": "cancer",
            "年度": "annual",
        }
        protected = {"x", "A", "3"}
        with pymupdf.open() as doc:
            page = doc.new_page(width=460, height=660)
            for i, text in enumerate([*labels, *sorted(protected)]):
                font = "helv" if text.isascii() else "china-s"
                page.insert_text((60, 72 + i * 70), text, fontname=font, fontsize=18)
            doc.save(paper)
        log = self.root / "prompts.txt"
        adapter = self.root / "local-labels.py"
        adapter.write_text(
            "import pathlib, sys\n"
            "text = sys.stdin.buffer.read().decode('utf-8').strip()\n"
            "with pathlib.Path(__file__).with_name('prompts.txt').open('a', encoding='utf-8') as f:\n"
            "    print(text, file=f)\n"
            f"print({labels!a}.get(text, 'unexpected'))\n",
            encoding="ascii",
        )
        for minimum in (2, 1):
            log.write_text("", encoding="utf-8")
            call = self.run(
                "--json",
                "--output",
                output,
                "--clitranslator",
                "--clitranslator-command",
                shlex.join([sys.executable, str(adapter)]),
                "--pool-max-workers=1",
                "--lang-in=zh",
                "--lang-out=en",
                f"--min-text-length={minimum}",
                "--no-dual",
                "--no-auto-extract-glossary",
                "--ignore-cache",
                "--watermark-output-mode=no_watermark",
                paper,
                timeout=240,
            )
            expected = {s for s in labels if len(s) >= minimum}
            sent = set(log.read_text(encoding="utf-8").splitlines())
            assert sent == expected, (minimum, sent)
            events = map(json.loads, call.stdout.splitlines())
            path = next(e["outputs"]["mono"] for e in events if e["type"] == "finish")
            with pymupdf.open(path) as result:
                words = set(result[0].get_text().split())
                assert protected <= words, words
                for src, dst in labels.items():
                    assert (src in words) == (src not in expected), words
                    assert (dst in words) == (src in expected), words

    def translation(self, source):
        import pymupdf

        documents = importlib.import_module("rust-documents")
        # Copy only the fixed, verified fixture assets. No credentials, user
        # caches, or mutable files from the source profile are exposed.
        lock = REPO / "source/pdf2zh_next/desktop/assets.lock.json"
        for row in json.loads(lock.read_text(encoding="utf-8")):
            name = row["path"]
            if not name.startswith(("fonts/", "models/")):
                continue
            old = source / name
            assert old.is_file() and old.stat().st_size == row["bytes"], name
            new = self.home / ".cache" / "babeldoc" / name
            new.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(old, new)
        paper = documents.fixture(self.root)
        output = self.root / "结果"
        output.mkdir()
        self.single_han_labels(output)
        # The output names must be versioned if an unowned file already exists.
        previous = output / (paper.stem + ".zh-CN.mono.pdf")
        previous.write_bytes(b"previous")
        cfg = self.root / "cli.toml"
        cfg.write_text(
            "google=true\n[translation]\nqps=1\nlang_out='ja'\n"
            "[pdf]\nno_dual=true\npages='2'\nmax_pages_per_part=1\n",
            encoding="utf-8",
        )
        before = cfg.read_bytes()

        class Adapter(documents.Adapter):
            def do_POST(self):
                stream = self.rfile
                body = stream.read(int(self.headers["Content-Length"]))
                self.server.frames.append((self.path, json.loads(body)))
                self.rfile = io.BytesIO(body)
                try:
                    super().do_POST()
                finally:
                    self.rfile = stream

        with ThreadingHTTPServer(("127.0.0.1", 0), Adapter) as server:
            server.requests = []
            server.frames = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                origin = f"http://127.0.0.1:{server.server_port}"
                # The preview/import limit is deliberately lower than the
                # standalone translation limit. Check the real last page, not
                # just acceptance of a high page number by the parser.
                long_pdf = self.root / "long.pdf"
                create_long_pdf(long_pdf)
                sparse = self.run(
                    "--json",
                    "--output",
                    output,
                    "--openai-compatible",
                    "--openai-compatible-base-url",
                    origin + "/sparse/v1",
                    "--openai-compatible-model=loopback",
                    "--lang-out=zh-Hant-TW",
                    "--pages=10001",
                    "--only-include-translated-page",
                    "--no-dual",
                    "--no-auto-extract-glossary",
                    "--ignore-cache",
                    long_pdf,
                    extra={"PDF2ZH_OPENAI_COMPATIBLE_API_KEY": documents.KEY},
                    timeout=480,
                )
                events = map(json.loads, sparse.stdout.splitlines())
                terminal = [event for event in events if event["type"] == "finish"]
                assert len(terminal) == 1
                sparse_mono = Path(terminal[0]["outputs"]["mono"])
                assert sparse_mono.name.endswith(".zh-Hant-TW.mono.pdf"), sparse_mono
                with pymupdf.open(sparse_mono) as translated:
                    assert len(translated) == 1
                    assert re.search(r"[\u4e00-\u9fff]", translated[0].get_text())
                assert len(server.requests) == 1
                path, prompt = server.requests[0]
                assert path.startswith("/sparse/") and "spectral imaging" in prompt
                print("Verified selection of page 10,001", flush=True)
                server.frames.clear()
                server.requests.clear()
                base = origin + "/cli/v1"
                abandoned = self.root / "unpublished"
                # A consumer that closes its progress pipe must also cancel
                # the active worker and remove the temporary staging folder.
                self.disconnected(
                    "--json",
                    "--output",
                    abandoned,
                    "--pages=1",
                    "--openai-compatible",
                    "--openai-compatible-api-key=dummy",
                    "--openai-compatible-base-url=http://127.0.0.1:9/v1",
                    "--resource-tier=eco",
                    paper,
                    timeout=180,
                )
                assert abandoned.is_dir() and not any(abandoned.iterdir())
                call = self.run(
                    "--config-file",
                    cfg,
                    "--openai-compatible",
                    "--openai-compatible-base-url",
                    base,
                    "--lang-out",
                    "zh",
                    "--pages=1",
                    "--max-pages-per-part=0",
                    "--only-include-translated-page",
                    "--pool-max-worker=2",
                    "--ignore-cache",
                    "--openai-compatible-send-temperature=true",
                    "--openai-compatible-temperature=0.25",
                    "--openai-compatible-reasoning-effort=low",
                    "--openai-compatible-send-reasoning-effort=true",
                    "--openai-compatible-enable-json-mode=true",
                    "--custom-system-prompt=CLI parity role",
                    "--term-openai",
                    "--term-openai-base-url",
                    origin + "/terms/v1",
                    "--term-openai-model=terms-only",
                    "--term-openai-send-temperature=true",
                    "--term-openai-temperature=0.5",
                    "--term-openai-enable-json-mode=true",
                    "--save-auto-extracted-glossary",
                    "--output",
                    output,
                    "--debug",
                    "--json",
                    "--resource-tier=eco",
                    paper,
                    paper,
                    extra={
                        "PDF2ZH_OPENAI_COMPATIBLE_API_KEY": documents.KEY,
                        "pdf2zh-openai-compatible-model": "loopback",
                        "PDF2ZH_TERM_OPENAI_API_KEY": documents.KEY,
                        "PDF2ZH_BING": "true",
                        "PDF2ZH_QPS": "2",
                        "PDF2ZH_LANG_OUT": "es",
                    },
                    timeout=480,
                )
            finally:
                server.shutdown()
        events = [json.loads(line) for line in call.stdout.splitlines()]
        assert all(ev["type"] != "heartbeat" for ev in events)
        assert all(
            ev["total_parts"] == 1 and ev["part_index"] == 1
            for ev in events
            if ev["type"].startswith("progress_")
        )
        terminal = [ev for ev in events if ev["type"] in ("error", "finish")]
        assert len(terminal) == 1 and terminal[0]["type"] == "finish"
        debug_dir = Path(terminal[0]["debug_dir"])
        assert debug_dir.parent == self.home / ".cache/babeldoc/working"
        assert str(debug_dir) in call.stderr
        assert any(debug_dir.glob("part-*.pdf"))
        trace = (debug_dir / "progress.jsonl").read_text(encoding="utf-8")
        assert trace and documents.KEY not in trace and "CLI parity role" not in trace
        assert any(ev["type"] == "progress_start" for ev in events)
        assert any(ev["type"] == "progress_end" for ev in events)
        # Verify that provider-specific fields reach the actual HTTP
        # requests even with a different term provider and a custom role.
        assert {p for p, _ in server.frames} == {
            "/cli/v1/chat/completions",
            "/terms/v1/chat/completions",
        }
        for path, frame in server.frames:
            if path.startswith("/cli/"):
                assert frame["model"] == "loopback"
                assert frame["temperature"] == 0.25
                assert frame["reasoning_effort"] == "low"
                assert "CLI parity role" in frame["messages"][0]["content"]
            else:
                assert frame["model"] == "terms-only"
                assert frame["temperature"] == 0.5
                assert "CLI parity role" not in str(frame["messages"])
                assert frame["response_format"] == {"type": "json_object"}
        assert cfg.read_bytes() == before and previous.read_bytes() == b"previous"
        outputs = terminal[0]["outputs"]
        assert set(outputs) == {"mono", "glossary"}
        terms = Path(outputs["glossary"])
        assert terms.parent == output and "光谱成像" in terms.read_text(
            encoding="utf-8-sig"
        )
        path = Path(outputs["mono"])
        assert path.parent == output and path.name.endswith(" (2).zh-CN.mono.pdf")
        with pymupdf.open(path) as result:
            assert len(result) == 1
            assert re.search(r"[\u4e00-\u9fff]", result[0].get_text())
        print(
            f"Translated and verified one page (loopback requests = {len(server.requests)})",
            flush=True,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    parser.add_argument("--compare-python", action="store_true")
    parser.add_argument(
        "--assets", type=Path, help="verified fonts/ and models/ directory"
    )
    parser.add_argument("--ort", type=Path, help="explicit ONNX Runtime shared library")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        tests = CLI(Path(temporary), args.bin, args.ort)
        tests.baseline(args.compare_python)
        if args.assets:
            tests.translation(args.assets)


if __name__ == "__main__":
    main()
