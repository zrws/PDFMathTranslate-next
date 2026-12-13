import json
import os
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pymupdf as pdf


class Mock(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        text = payload["messages"][-1]["content"]
        marker = "## Here is the input:\n\n"
        reply = "实验结果表明，科学观察与预期一致，所有数学符号都应该保留。"
        if marker in text:
            reply = json.dumps(
                [
                    dict(id=item["id"], output=reply)
                    for item in json.loads(text.rsplit(marker, 1)[1])
                ],
                ensure_ascii=False,
            )
        data = json.dumps(
            dict(
                id="example",
                model="test",
                object="chat.completion",
                choices=[
                    dict(
                        index=0,
                        message=dict(role="assistant", content=reply),
                        finish_reason="stop",
                    )
                ],
            )
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = ThreadingHTTPServer(("127.0.0.1", 0), Mock)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        source = root / "fixture.pdf"
        with pdf.open() as doc:
            for i in range(11):
                page = doc.new_page(width=600 + i * 2, height=800)
                page.insert_textbox(
                    (50, 100, 550, 450),
                    "The experiment compares a baseline with a bounded resource policy. The scientific observations record the effective configuration. All pages and mathematical notation should survive translation.",
                    fontsize=13,
                )
                page.draw_rect((50, 500, 200, 600), fill=(0.1, 0.4, 0.3))
            doc.save(source)

        def run(mode, ok=True):
            output = root / mode
            request = dict(
                input=str(source),
                output=str(output),
                mode=mode,
                base_url=f"http://127.0.0.1:{server.server_port}/v1",
                model="fixture",
                api_key="local-only",
            )
            env = dict(os.environ, PATH="", NO_PROXY="127.0.0.1", PDF2ZH_NO_BRIEF="1")
            proc = subprocess.run(
                [str(Path(sys.argv[1]).resolve()), "--native"],
                input=json.dumps(request) + "\n",
                text=True,
                encoding="utf8",
                capture_output=True,
                env=env,
                timeout=120,
            )
            assert (proc.returncode == 0) == ok, (
                proc.stdout[-500:],
                proc.stderr[-500:],
            )
            if ok:
                names = {p.name for p in (output / "result").iterdir()}
                assert names == (
                    {"mono.pdf", "dual.pdf"} if mode == "both" else {mode + ".pdf"}
                )
            return output / "result"

        both = run("both")
        run("both", False)
        mono = run("mono")
        dual = run("dual")
        with (
            pdf.open(both / "dual.pdf") as paired,
            pdf.open(both / "mono.pdf") as single,
            pdf.open(mono / "mono.pdf") as single_only,
            pdf.open(dual / "dual.pdf") as paired_only,
        ):
            assert (
                len(paired) == len(single) == len(single_only) == len(paired_only) == 11
            )
            for i, (a, b, c, d) in enumerate(
                zip(paired, single, single_only, paired_only, strict=True)
            ):
                assert "实验结果" in b.get_text() and "experiment" not in b.get_text()
                assert "experiment" in a.get_text()
                assert b.rect.width == 600 + i * 2 and a.rect.width == 2 * b.rect.width
                clip = (b.rect.width, 0, a.rect.width, a.rect.height)
                expected = b.get_pixmap(dpi=144).samples
                assert expected == a.get_pixmap(dpi=144, clip=clip).samples
                assert expected == c.get_pixmap(dpi=144).samples
                assert expected == d.get_pixmap(dpi=144, clip=clip).samples
        print("11 pages, three output modes, exact 144 dpi parity")
finally:
    server.shutdown()
    server.server_close()
