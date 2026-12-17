"""Small offline replay for M0. Pass a native controller and Matplotlib cmmi10.ttf."""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import threading
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pymupdf as pdf

FIRST = "The experiment compares two numerical methods used in science."
TITLE = "Conclusion"
FRACTION = "Measured {v0} is positive."
FIXED = {
    FIRST: "实验比较两种科学计算方法。",
    TITLE: "结论",
    FRACTION: "测量值 {v0} 为正。",
}
MARKER = "## Here is the input:\n\n"


def fixture(path, font, target):
    with pdf.open() as doc:
        page = doc.new_page(width=600, height=800)
        page.insert_text((40, 100), FIRST, fontsize=13)
        if target == TITLE:
            page.insert_text((40, 340), TITLE, fontsize=13)
        elif target == FRACTION:
            ref = page.insert_font(fontname="F1", fontfile=str(font), set_simple=True)
            page.insert_text((40, 340), "Measured", fontsize=13)
            page.insert_text((110, 334), "x", fontsize=12, fontname="F1")
            page.draw_line((107, 337), (120, 337), width=0.7)
            page.insert_text((110, 347), "y", fontsize=12, fontname="F1")
            page.insert_text((128, 340), " is positive.", fontsize=13)
            doc.xref_set_key(ref, "ToUnicode", "null")
        else:
            raise ValueError(target)
        doc.save(path, no_new_id=True)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = payload["messages"][-1]["content"]
        if MARKER in prompt:
            items = json.loads(prompt.rsplit(MARKER, 1)[1])
            if getattr(self.server, "batches", None) is not None:
                self.server.batches.append(items)
            reply = json.dumps([
                {"id": i["id"], "output": self.server.answer(i["input"], True)}
                for i in items
            ], ensure_ascii=False)
            if self.server.transform:
                reply = json.dumps(self.server.transform(json.loads(reply)), ensure_ascii=False)
        elif prompt.rstrip().endswith("Hello"):
            reply = "你好"
        else:
            reply = self.server.answer(prompt.strip().splitlines()[-1], False)
        data = json.dumps({
            "id": "replay", "model": "fixture", "object": "chat.completion",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": reply}}],
        }).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def replay(controller, source, output, target, mode, respond, *, segments=None, transform=None, options=None, batches=None):
    expected = set(segments) if segments is not None else {FIRST, target}
    calls = []
    unexpected = []

    def answer(text, batch):
        if text not in expected:
            unexpected.append(text)
            return ""
        calls.append((text, batch))
        return respond(text, batch)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.answer = answer
        server.transform = transform
        server.batches = batches
        thread = threading.Thread(target=server.serve_forever, args=(0.05,))
        thread.start()
        try:
            request = dict(input=str(source), output=str(output), mode=mode,
                           api_key="offline", model="fixture",
                           base_url=f"http://127.0.0.1:{server.server_port}/v1")
            if options:
                request.update(options)
            proc = subprocess.run(
                [str(controller), "--native"], input=json.dumps(request) + "\n",
                text=True, encoding="utf8", capture_output=True, timeout=90,
                env=dict(os.environ, PATH="", NO_PROXY="127.0.0.1", PDF2ZH_NO_BRIEF="1"),
            )
        finally:
            server.shutdown()
            thread.join()
    if unexpected or {t for t, _ in calls} != expected:
        raise AssertionError(("segment mismatch", unexpected, calls, proc.stderr[-500:]))
    return proc, calls


def validate(words, bars, target):
    expected = [FIXED[FIRST], FIXED[TITLE]] if target == TITLE else [
        FIXED[FIRST], "测量值", "为正。", "x", "y"
    ]
    if Counter(w[4] for w in words) != Counter(expected):
        raise AssertionError(("wrong translated content", words))
    if target == FRACTION:
        boxes = {w[4]: pdf.Rect(w[:4]) for w in words}
        if len(bars) != 1:
            raise AssertionError(("fraction rule count", bars))
        bar = bars[0]
        if not (boxes["x"].y1 < bar.y0 <= bar.y1 < boxes["y"].y0
                and boxes["测量值"].x1 < bar.x0 < bar.x1 < boxes["为正。"].x0
                and all(bar.x0 <= boxes[k].x0 < boxes[k].x1 <= bar.x1 for k in ("x", "y"))):
            raise AssertionError(("fraction geometry", boxes, bar))


def inspect_output(path, target):
    with pdf.open(path) as result:
        dual = path.name == "dual.pdf"
        if len(result) != 1 or result[0].rect != pdf.Rect(0, 0, 1200 if dual else 600, 800):
            raise AssertionError("unexpected page count or size")
        page = result[0]
        clip = pdf.Rect(600 if dual else 0, 0, page.rect.width, 800)
        words = page.get_text("words", clip=clip)
        bars = [d["rect"] for d in page.get_drawings() if d["rect"].x0 >= clip.x0]
        validate(words, bars, target)
        return words, bars


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main(controller, font):
    worker = controller.with_name("pdfmath-brayer" + controller.suffix)
    report = {"pymupdf": pdf.VersionBind, "controller": digest(controller),
              "worker": digest(worker), "cmmi10": digest(font), "cases": {}}
    fonts = Path.home() / ".cache/babeldoc/fonts"
    report["fonts"] = {
        name: digest(fonts / name)
        for family in ("Sans", "Serif") for face in ("Regular", "Bold")
        for name in [f"SourceHan{family}CN-{face}.ttf"]
    }
    with tempfile.TemporaryDirectory() as tmp:
        for name, target in [("title", TITLE), ("fraction", FRACTION)]:
            source = Path(tmp) / (name + ".pdf")
            output = Path(tmp) / name
            fixture(source, font, target)
            proc, calls = replay(controller, source, output, target, "both",
                                 lambda text, batch: FIXED[text])
            if proc.returncode or Counter(t for t, _ in calls) != Counter([FIRST, target]):
                raise AssertionError((proc.stderr, calls))
            for mode in ("dual", "mono"):
                words, bars = inspect_output(output / "result" / (mode + ".pdf"), target)
            # Negative controls operate on the observed output, not synthetic expectations.
            for removed in ([FIXED[FIRST], "x"] if target == FRACTION else [FIXED[TITLE]]):
                try:
                    validate([w for w in words if w[4] != removed], bars, target)
                except AssertionError:
                    continue
                raise AssertionError("undetected removal: " + removed)
            report["cases"][name] = dict(source=digest(source), segments=calls, words=words,
                                         bars=[list(b) for b in bars])
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main(*[Path(arg).resolve() for arg in sys.argv[1:]])
