"""Issue #21. Check the pinned BabelDOC branch and replay both Rust worker settings."""
import ast
import json
import os
import subprocess
import sys
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from paragraph_replay import FIRST, FIXED, Handler, pdf


def reference(site):
    # Inspect the actual patched files without importing model runtimes.
    metadata = (site / "babeldoc-0.6.2.dist-info/METADATA").read_text(encoding="utf8")
    if "Version: 0.6.2" not in metadata.splitlines():
        raise AssertionError("expected pinned BabelDOC 0.6.2")
    root = site / "babeldoc/format/pdf"
    config = ast.parse((root / "translation_config.py").read_bytes())
    cls, = [n for n in config.body if isinstance(n, ast.ClassDef) and n.name == "TranslationConfig"]
    init, = [n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name == "__init__"]
    assign, = [n for n in ast.walk(init) if isinstance(n, ast.Assign)
               and any(ast.unparse(t) == "self.table_model" for t in n.targets)]
    if assign not in init.body or not isinstance(assign.value, ast.Constant) or assign.value.value is not None:
        raise AssertionError("table_model no longer unconditionally cleared; review baseline")
    pipeline = ast.parse((root / "high_level.py").read_bytes())
    branch, = [n for n in ast.walk(pipeline) if isinstance(n, ast.If)
               and ast.unparse(n.test) == "translation_config.table_model"]
    parsers = [n for n in ast.walk(pipeline) if isinstance(n, ast.Call)
               and ast.unparse(n.func) == "TableParser"]
    if len(parsers) != 1 or parsers[0] not in list(ast.walk(branch)):
        raise AssertionError("TableParser dispatch changed")
    print(f"Reference source: unconditional None at {assign.lineno}, guarded parser at {branch.lineno}")


def run(worker, root, enabled):
    out = root / str(enabled)
    out.mkdir()
    calls = []
    translations = {FIRST: FIXED[FIRST], "Revenue": "收入", "Assets": "资产"}

    def answer(text, batch):
        calls.append(text)
        return translations.get(text, "")

    nonce = "a" * 48
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.answer = answer
        server.transform = None
        boot = dict(
            event_nonce=nonce, file=str(root / "table.pdf"),
            policy=dict(api_qps_cap=4, api_inflight_limit=4),
            settings=dict(
                pdf=dict(no_mono=False, no_dual=True, translate_table_text=enabled),
                translation=dict(output=str(out), lang_in="en", lang_out="zh-CN", qps=4,
                                 min_text_length=5, no_auto_extract_glossary=True, ignore_cache=True),
                translate_engine_settings=dict(
                    translate_engine_type="OpenAICompatible", openai_compatible_model="fixture",
                    openai_compatible_api_key="offline",
                    openai_compatible_base_url=f"http://127.0.0.1:{server.server_port}/v1",
                ),
            ),
        )
        thread = threading.Thread(target=server.serve_forever, args=(0.05,))
        thread.start()
        try:
            with tempfile.TemporaryFile() as log, subprocess.Popen(
                [str(worker)], stdin=subprocess.PIPE, stdout=log,
                env=dict(os.environ, PATH="", NO_PROXY="127.0.0.1", PDF2ZH_NO_BRIEF="1"),
            ) as proc:
                # EOF on stdin signals cancellation for the compatibility protocol.
                try:
                    proc.stdin.write((json.dumps(boot) + "\n").encode())
                    proc.stdin.flush()
                    proc.wait(timeout=90)
                finally:
                    if proc.poll() is None:
                        proc.kill()
                log.seek(0)
                prefix = f"PDF2ZH_EVENT {nonce} "
                events = [json.loads(s[len(prefix):]) for s in log.read().decode().splitlines()
                          if s.startswith(prefix)]
        finally:
            server.shutdown()
            thread.join()
    finish = [e for e in events if e and e.get("type") == "finish"]
    if proc.returncode or len(finish) != 1 or sorted(calls) != sorted(translations):
        raise AssertionError((enabled, calls, events[-2:]))
    with pdf.open(finish[0]["outputs"]["mono"]) as doc:
        words = doc[0].get_text("words", sort=True)
        if [w[4] for w in words] != [FIXED[FIRST], "收入", "123", "资产", "456"]:
            raise AssertionError(words)
        return sorted(calls), words, [list(d["rect"]) for d in doc[0].get_drawings()]


def compare(worker, ruled):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with pdf.open() as doc:
            page = doc.new_page()
            page.insert_text((40, 100), FIRST, fontsize=13)
            for y in ((200, 240, 280) if ruled else ()):
                page.draw_line((40, y), (360, y))
            for x in ((40, 200, 360) if ruled else ()):
                page.draw_line((x, 200), (x, 280))
            page.insert_text((60, 225), "Revenue", fontsize=13)
            page.insert_text((60, 265), "Assets", fontsize=13)
            page.insert_text((220, 225), "123", fontsize=13)
            page.insert_text((220, 265), "456", fontsize=13)
            doc.save(root / "table.pdf")
        disabled = run(worker, root, False)
        if disabled != run(worker, root, True) or (ruled and not disabled[2]):
            raise AssertionError("table setting changed text, positions or rules")
        print(f"ruled={ruled}: identical requests, translated words, coordinates and rules")


def main(site, worker):
    reference(site)
    for ruled in (True, False):
        compare(worker, ruled)


if __name__ == "__main__":
    main(*(Path(p).resolve() for p in sys.argv[1:]))
