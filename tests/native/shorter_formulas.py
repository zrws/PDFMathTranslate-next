"""#22: force a real second layout pass and check visible formula glyphs."""
import sys
import tempfile
from pathlib import Path

from paragraph_replay import pdf, replay


def shorten(controller, source, output, segment, first, candidate):
    batches = []

    def respond(text, batch):
        if batch and "previous" in batches[-1][0]:
            return candidate
        return first

    proc, calls = replay(controller, source, output, segment, "mono", respond,
                         segments=[segment], batches=batches)
    if len(batches) != 2 or len(calls) != 2 or any(len(b) != 1 for b in batches):
        raise AssertionError(("expected one initial and one shortening request", batches, calls))
    retry = batches[1][0]
    if "previous" in batches[0][0] or retry.get("previous") != first or retry.get("most", 0) < 2:
        raise AssertionError(("did not exercise shortening", batches))
    return proc


def main(controller, font):
    first = "这是一段比较两个数学符号的中文描述，原文中的 {v0} 大于 {v1}。"
    cases = {
        "missing": "{v0}更大",
        "duplicate": "{v0}大于{v1}及{v1}",
        "unknown": "{v0}大于{v99}",
        "alias": "{v00}大于{v1}",
        "reordered": "{v1}小于{v0}",
    }
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "input.pdf"
        with pdf.open() as doc:
            page = doc.new_page(width=162, height=440)
            ref = page.insert_font(fontname="F1", fontfile=str(font), set_simple=True)
            for x, text, face in [(10, "Compare", "helv"), (68, "x", "F1"),
                                  (81, "against", "helv"), (129, "y", "F1")]:
                page.insert_text((x, 80), text, fontsize=13, fontname=face)
            doc.xref_set_key(ref, "ToUnicode", "null")
            doc.save(source, no_new_id=True)

        for name, candidate in cases.items():
            out = root / name
            proc = shorten(controller, source, out, "Compare {v0} against {v1}", first, candidate)
            if proc.returncode:
                raise AssertionError((name, proc.stderr))
            with pdf.open(out / "result/mono.pdf") as result:
                words = result[0].get_text("words")
                symbols = sorted((w[0], w[4]) for w in words if w[4] in ("x", "y"))
                prose = "".join(w[4] for w in words if w[4] not in ("x", "y"))
                expected = ("yx", "小于") if name == "reordered" else (
                    "xy", first.replace(" {v0} ", "").replace(" {v1}", "")
                )
                if ("".join(s for _, s in symbols), prose) != expected:
                    raise AssertionError((name, expected, words))
                print(name, "passed")


if __name__ == "__main__":
    main(*(Path(p).resolve() for p in sys.argv[1:]))
