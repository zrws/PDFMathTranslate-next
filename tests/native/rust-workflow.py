"""Run the Rust dispatcher against packaged Python/BabelDOC with owned fixtures."""
import argparse
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", required=True, type=Path)
    parser.add_argument("--assets", required=True, type=Path)
    parser.add_argument("--test-exe", required=True, type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[2]
    sandbox = repo / ".local" / ("rust-flow-" + uuid.uuid4().hex[:10])
    sandbox.mkdir(parents=True)
    print(sandbox, flush=True)
    home = sandbox / "home"
    shutil.copytree(args.assets, home / ".cache/babeldoc")
    (sandbox / "test.marker").touch()
    (sandbox / "论文").mkdir()
    payload = args.payload.resolve()
    python = next((payload / "uv-python").glob("cpython-*/python.exe"))
    env = os.environ.copy()
    env.update(PYTHONPATH=str(payload / "uv-tools/pdf2zh-next/Lib/site-packages"),
               PYTHONNOUSERSITE="1", PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1",
               HTTP_PROXY="http://127.0.0.1:9", HTTPS_PROXY="http://127.0.0.1:9",
               ALL_PROXY="http://127.0.0.1:9", NO_PROXY="127.0.0.1,localhost,::1")
    for key in ("HOME", "USERPROFILE", "TEMP", "TMP", "APPDATA", "LOCALAPPDATA"):
        env[key] = str(home)
    # Exercise the packaged DLL and the compatibility path with identical inputs.
    subprocess.run([python, Path(__file__).with_name("export-parity.py").resolve()],
                   cwd=sandbox, env=env, check=True)
    names = ["多页论文", "Chen_DSL-FIQA_Assessing_Facial_Image_Quality_via_Dual-Set_Degradation_Learning_and_CVPR_2024_paper", "含术语论文"]
    inputs = [str(sandbox / "论文" / (name + ".pdf")) for name in names]
    (sandbox / "inputs.json").write_text(json.dumps(inputs), encoding="utf8")
    generator = """
import pymupdf,sys
for n, path in enumerate(sys.argv[1:]):
    doc=pymupdf.open()
    for page in range((7,1,1)[n]):
        p=doc.new_page()
        if n == 0:
            p.insert_text((50, 64), f'Experimental evidence - page {page+1}', fontsize=18)
            p.insert_textbox(pymupdf.Rect(50,100,545,650),
                f'This is experimental page {page+1}. The experiment compares a baseline with a bounded resource policy. The scientific observations record the effective configuration. All pages and mathematical notation should survive translation.', fontsize=13)
            p.insert_text((50,723),'E = m c^2',fontsize=14)
            continue
        p.insert_text((52,60),f'Paper {n+1} - page {page+1}',fontsize=16)
        paragraph = f'Unique page {page+1} marker. Scientific evidence must include every page, including page seven. The experiment compares a baseline with a bounded resource policy. Mathematical notation and paragraph order must survive translation.'
        if n == 2:
            paragraph = 'Spectral imaging improves detection. We measured spectral imaging in the experimental group. ' + paragraph
        p.insert_textbox(pymupdf.Rect(52,100,545,650),paragraph+'\\n\\nEach observation records its effective configuration and actual result.',fontsize=12)
        p.insert_text((52,740),'E = m c^2',fontsize=14)
    doc.save(path)
"""
    subprocess.run([python, "-c", generator, *inputs], cwd=sandbox, env=env, check=True)
    calls = []
    terms = [0, 0]
    hints = [0, 0]
    phase = sandbox / "round.txt"

    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, data, status=200):
            body = json.dumps(data).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def valid(self):
            channel = self.path.split("/")[1]
            ok = self.headers.get("Authorization") == "Bearer fixture-" + channel
            calls.append((channel, ok))
            if not ok:
                self.reply({"error": "invalid fixture identity"}, 401)
            return ok

        def do_GET(self):
            if self.valid():
                self.reply({"data": [{"id": "test-" + self.path.split("/")[1]}]})

        def do_POST(self):
            if not self.valid():
                return
            payload = json.loads(self.rfile.read(int(self.headers["Content-length"])))
            prompt = str(payload["messages"])
            probe = "Please reply only OK." in prompt
            response = "OK" if probe else "科学文献翻译实验记录有效配置与分析结果，保留所有公式和页面结构。"
            if phase.exists():
                index = int(phase.read_text())
                if "expert multilingual terminologist" in prompt:
                    terms[index] += 1
                    response = json.dumps([{"src": "spectral imaging", "tgt": "光谱成像"}], ensure_ascii=False)
                elif "光谱成像" in prompt:
                    hints[index] += 1
            self.reply({"id": "test", "object": "chat.completion", "model": payload["model"],
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": response},
                                     "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 12, "completion_tokens": 16, "total_tokens": 28}})

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        env.update(RUST_TEST_DIR=str(sandbox), RUST_TEST_PAYLOAD=str(payload),
                   RUST_TEST_PORT=str(provider.server_port))
        try:
            subprocess.run([args.test_exe.resolve(), "--ignored", "--exact", "workflow::batch", "--nocapture"],
                           cwd=sandbox, env=env, check=True, timeout=1100)
        finally:
            provider.shutdown()
    assert calls and all(ok for _, ok in calls)
    result = json.loads((sandbox / "result.json").read_text())
    assert terms[0] > 0 and terms[1] == 0, terms
    assert sum(hints) > 0, hints
    csvs = list((sandbox / "自定义译文" / "含术语论文").glob("含术语论文_术语表*.csv"))
    assert len(csvs) == 2 and csvs[0].read_bytes() == csvs[1].read_bytes()
    assert "光谱成像" in csvs[0].read_text(encoding="utf-8-sig")
    result.update(extraction_requests=terms, prompts_with_terms=hints, identical_csv_exports=2)
    db = home / "config/model-calls.sqlite3"
    with sqlite3.connect(db.as_uri() + "?mode=ro", uri=True) as connection:
        counts = dict(connection.execute("SELECT kind,COUNT(*) FROM calls GROUP BY kind"))
    assert counts["translation"] > 0 and counts["test"] == counts["discovery"] == 2
    preview = (payload / "uv-tools/pdf2zh-next/Lib/site-packages/pdf2zh_next/desktop/rust-preview/enabled").is_file()
    if preview:
        assert counts.get("terminology") == terms[0], counts
    assert len(calls) == sum(counts.values())
    assert result["rust_preview"] == preview
    if preview:
        assert len(list(home.rglob("brayer-work"))) >= 3, "Rust task or glossary bypassed"
        assert len(list(home.rglob("terms.csv"))) == 1, "expected one Rust extraction across restart"
    audit = """
from pathlib import Path
import pymupdf,json
rows=[]
for path in Path('.').rglob('*_双语对照*.pdf'):
    with pymupdf.open(path) as doc:
        assert len(doc)>=(7 if '多页' in path.stem else 1)
        assert all(any('\\u4e00'<=ch<='\\u9fff' for ch in page.get_text()) for page in doc)
        rows.append({'pages':len(doc),'every_page_chinese':True})
assert len(rows)==EXPECTED,rows
mono = list(Path("自定义译文").rglob("*_译文*.pdf"))
assert len(mono)==2 and any(p.stem.endswith("_译文_第2版") for p in mono),mono
for path in mono:
    with pymupdf.open(path) as doc:
        assert len(doc)==1 and any("\\u4e00"<=ch<="\\u9fff" for ch in doc[0].get_text())
print(json.dumps(rows))
"""
    audit = audit.replace("EXPECTED", str(9 + int(preview)))
    result.update(provider_calls=counts, pdfs=json.loads(subprocess.check_output(
        [python, "-c", audit], cwd=sandbox, env=env)))
    (sandbox / "verified.json").write_text(json.dumps(result, indent=2), encoding="utf8")
    print(result)


if __name__ == "__main__":
    main()
