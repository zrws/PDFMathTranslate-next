"""#23: inspect the actual published quantity after a shortening request."""
import sys
import tempfile
from pathlib import Path

from paragraph_replay import pdf
from shorter_formulas import shorten


def main(controller):
    first = "样本质量为 12.5 mg"
    cases = {
        "value": "125 mg",
        "unit": "12.5 g",
        "omitted": "质量",
        "sign": "−12.5 mg",
        "valid": "12.5 mg",
        "overflow": "125 mg",
    }
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for name, candidate in cases.items():
            tiny = name == "overflow"
            source = root / (name + ".pdf")
            with pdf.open() as doc:
                page = doc.new_page(width=92, height=28 if tiny else 320)
                page.insert_text((10, 16 if tiny else 80), "Sample", fontsize=13)
                doc.save(source, no_new_id=True)
            out = root / name
            proc = shorten(controller, source, out, "Sample", first, candidate)
            if tiny:
                if (not proc.returncode or (out / "result").exists()
                        or "无法排入" not in proc.stderr):
                    raise AssertionError((name, proc.returncode, proc.stderr))
            else:
                if proc.returncode:
                    raise AssertionError((name, proc.stderr))
                with pdf.open(out / "result/mono.pdf") as result:
                    actual = "".join(result[0].get_text().split())
                    expected = candidate if name == "valid" else first
                    if actual != "".join(expected.split()):
                        raise AssertionError((name, actual, expected))
            print(name, "passed")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
