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
        self.server.calls = getattr(self.server, "calls", 0) + 1
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        text = payload["messages"][-1]["content"]
        marker = "## Here is the input:\n\n"
        reply = "实验结果表明，科学观察与预期一致，所有数学符号都应该保留。"
        if hasattr(self.server, "scenario"):
            self.server.prompts.append(text)
            mode = self.server.scenario
            if mode == "repair" and "Preserve exactly these formula tokens" in text:
                mode = "valid"
            reply = {
                "valid": "测量值 {v0} 为正。",
                "repair": "测量值为正。",
                "missing": "测量值为正。",
                "duplicate": "测量值 {v0} {v0} 为正。",
                "invented": "测量值 {v99} 为正。",
            }[mode]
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
                page.insert_text((55, 410), "x + y = 12", fontsize=16, fontname="tiit")
                page.insert_text((61, 402), "2", fontsize=8, fontname="tiit")
                page.draw_rect((50, 500, 200, 600), fill=(0.1, 0.4, 0.3))
            doc[0].insert_link(
                dict(
                    kind=pdf.LINK_URI,
                    uri="https://example.org/",
                    **{"from": pdf.Rect(50, 100, 140, 125)},
                )
            )
            doc[1].insert_link(
                dict(
                    kind=pdf.LINK_GOTO,
                    page=10,
                    to=pdf.Point(42, 100),
                    **{"from": pdf.Rect(55, 115, 120, 130)},
                )
            )
            doc.set_toc(
                [[1, "Introduction", 1], [2, "Detail", 2], [1, "Conclusion", 11]]
            )
            doc.save(source)

        def run(mode, ok=True, folder_name=None):
            output = root / (folder_name or mode)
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

            def links(page):
                return [
                    {key: value for key, value in link.items() if key != "xref"}
                    for link in page.get_links()
                ]

            with pdf.open(source) as original:
                for result in (paired, single, single_only, paired_only):
                    assert result.get_toc() == original.get_toc()
                    assert [links(page) for page in result] == [
                        links(page) for page in original
                    ]
                    assert Path(result.name).stat().st_nlink == 1
            for i, (a, b, c, d) in enumerate(
                zip(paired, single, single_only, paired_only, strict=True)
            ):
                with pdf.open(source) as ref:
                    for clip in [(45, 380, 210, 435), (40, 490, 210, 610)]:
                        assert (
                            ref[i].get_pixmap(dpi=144, clip=clip).samples
                            == b.get_pixmap(dpi=144, clip=clip).samples
                        ), (i, clip, b.get_text())
                assert "实验结果" in b.get_text() and "experiment" not in b.get_text()
                assert "experiment" in a.get_text()
                assert b.rect.width == 600 + i * 2 and a.rect.width == 2 * b.rect.width
                clip = (b.rect.width, 0, a.rect.width, a.rect.height)
                expected = b.get_pixmap(dpi=144).samples
                assert expected == a.get_pixmap(dpi=144, clip=clip).samples
                assert expected == c.get_pixmap(dpi=144).samples
                assert expected == d.get_pixmap(dpi=144, clip=clip).samples
        # Unsupported annotations must stop before any provider request.
        annotated = root / "annotated.pdf"
        with pdf.open(source) as doc:
            doc[0].add_text_annot((70, 70), "Important")
            doc.save(annotated)
        source = annotated
        server.calls = 0
        # Use a fresh output directory rather than the previous existing-path rejection.
        assert not run("both", False, "unsupported").exists()
        assert server.calls == 0
        print("11 pages, three modes, 144 dpi parity, navigation and preflight passed")
        if len(sys.argv) > 2:
            source = root / "fraction.pdf"
            with pdf.open() as doc:
                page = doc.new_page()
                ref = page.insert_font(fontname="F1", fontfile=sys.argv[2], set_simple=True)
                page.insert_text((40, 100), "The measured quantity", fontsize=13)
                page.insert_text((190, 94), "x", fontsize=12, fontname="F1")
                page.draw_line((187, 97), (200, 97), color=(0, 0, 0), width=0.7)
                page.insert_text((190, 107), "y", fontsize=12, fontname="F1")
                page.insert_text((208, 100), " is positive.", fontsize=13)
                doc.xref_set_key(ref, "ToUnicode", "null")
                doc.save(source)

            for scenario in ("valid", "repair", "missing", "duplicate", "invented"):
                server.scenario = scenario
                server.prompts = []
                ok = scenario in ("valid", "repair")
                result = run("mono", ok, scenario)
                requests = server.prompts
                batch = next(q for q in requests if "## Here is the input:" in q)
                items = json.loads(batch.rsplit("## Here is the input:", 1)[1])
                assert [i["input"] for i in items] == [
                    "The measured quantity {v0} is positive."
                ]
                repairs = [q for q in requests if "Preserve exactly these formula tokens" in q]
                assert len(repairs) == int(scenario != "valid"), (scenario, requests)
                if not ok:
                    assert not result.exists()
                    continue
                with pdf.open(result / "mono.pdf") as doc:
                    page = doc[0]
                    words = page.get_text("words")
                    assert sorted(w[4] for w in words) == sorted(["测量值", "为正。", "x", "y"])
                    boxes = {w[4]: pdf.Rect(w[:4]) for w in words}
                    (bar,) = [d["rect"] for d in page.get_drawings()]
                    assert boxes["测量值"].x1 < bar.x0 < bar.x1 < boxes["为正。"].x0
                    assert boxes["x"].y1 < bar.y0 <= bar.y1 < boxes["y"].y0
                    for name in ("x", "y"):
                        assert abs(boxes[name].x0 - bar.x0 - 3) < 0.05
                    assert abs(bar.width - 13) < 0.05
            print("Inline fraction relocation, bounded repair and rejection passed")
finally:
    server.shutdown()
    server.server_close()
