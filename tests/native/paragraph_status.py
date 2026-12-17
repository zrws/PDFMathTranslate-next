"""#24: verify source IDs, dispositions and persisted diagnostics."""
import json
import sys
import tempfile
from pathlib import Path

from paragraph_replay import FIRST, FIXED, TITLE, pdf, replay


def check(worker, fail):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "source.pdf"
        with pdf.open() as doc:
            page = doc.new_page(width=600, height=800)
            for y, text in enumerate(["x + y = 12", "ABC", FIRST, TITLE]):
                page.insert_text((50, 75 + y * 90), text, fontsize=12)
            doc.save(source, no_new_id=True)
        out = root / "job"
        proc, _ = replay(worker, source, out, TITLE, "mono",
                         lambda text, batch: "" if fail and text == TITLE else FIXED[text],
                         options={"min_text_length": 5})
        if bool(proc.returncode) != fail or (out / "result").exists() == fail:
            raise AssertionError((fail, proc.returncode, proc.stderr))
        prefix = "PDF2ZH_EVENT native "
        events = [json.loads(s[len(prefix):]) for s in proc.stdout.splitlines()
                  if s.startswith(prefix)]
        reports = [e["paragraphs"] for e in events if e["type"] == "paragraph_status"]
        expected = {
            "P1-S1": dict(status="kept", reason="formula", target=None),
            "P1-S2": dict(status="kept", reason="below_minimum", target=None),
            "P1-S3": dict(status="translated", reason="reply_received" if fail else "placed",
                           target="P1-T1"),
            "P1-S4": dict(status="failed" if fail else "translated",
                           reason="missing_reply" if fail else "placed", target="P1-T2"),
        }
        if reports != [expected]:
            raise AssertionError(("source ledger", reports))
        path, = out.rglob("*.failed.json" if fail else "*.kept.json")
        saved = json.loads(path.read_text(encoding="utf8"))
        if (saved if fail else saved["paragraph_status"]["1"]) != expected:
            raise AssertionError("saved report does not match worker event")


if __name__ == "__main__":
    for fail in (True, False):
        check(Path(sys.argv[1]).resolve(), fail)
    print("Both source ledgers verified")
