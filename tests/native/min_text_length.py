"""Issue #20. Verify what reaches the provider and what survives in the PDF."""
import sys
import tempfile
from collections import Counter
from pathlib import Path

from paragraph_replay import FIRST, FIXED, pdf, replay

TEXT = {"AB": "字母", "Cat": "猫", "Dog": "狗", "Book": "书本", "Apple": "苹果",
        FIRST: FIXED[FIRST]}


def check(controller, threshold, pages):
    limit = 5 if threshold is None else threshold
    options = {} if threshold is None else {"min_text_length": threshold}
    expected = {s for s in TEXT if len(s) >= limit}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "input.pdf"
        output = root / "job"
        with pdf.open() as doc:
            for _ in range(pages):
                page = doc.new_page()
                for i, text in enumerate(TEXT):
                    page.insert_text((40, 70 + 110 * i), text, fontsize=13)
            doc.save(source, no_new_id=True)
        proc, calls = replay(controller, source, output, FIRST, "mono",
                             lambda text, _: TEXT[text], segments=expected, options=options)
        if proc.returncode:
            raise AssertionError(proc.stderr)
        if Counter(t for t, _ in calls) != Counter({s: pages for s in expected}):
            raise AssertionError(calls)
        with pdf.open(output / "result" / "mono.pdf") as doc:
            if len(doc) != pages:
                raise AssertionError("page count")
            for page in doc:
                words = [w[4] for w in page.get_text("words", sort=True)]
                if words != [TEXT[t] if t in expected else t for t in TEXT]:
                    raise AssertionError((threshold, words))


if __name__ == "__main__":
    for pages in (1, 2):
        for threshold in (None, 5, 4, 0):
            check(Path(sys.argv[1]).resolve(), threshold, pages)
    print("Minimum length: default, 5, 4 and 0 passed for single and prefetched pages")
