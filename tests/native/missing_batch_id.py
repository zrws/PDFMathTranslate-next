"""Issue #19. Simulate a reversed partial batch and inspect request counts."""
import sys
import tempfile
from pathlib import Path

from paragraph_replay import FIRST, FIXED, TITLE, pdf, replay


def check(controller, recover):
    translations = {
        FIRST: FIXED[FIRST],
        TITLE: FIXED[TITLE],
        "Discussion": "讨论",
    }
    batches = []

    def partial(rows):
        batches.append([row["id"] for row in rows])
        if len(batches) == 1:
            return [row for row in reversed(rows) if row["id"] != 1]
        return rows if recover else []

    def respond(text, batch):
        if not batch and text == TITLE and not recover:
            return ""
        return translations[text]

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "input.pdf"
        output = root / "job"
        with pdf.open() as doc:
            page = doc.new_page()
            for i, line in enumerate(translations):
                page.insert_text((40, 100 + 120 * i), line, fontsize=13)
            doc.save(source, no_new_id=True)
        proc, calls = replay(controller, source, output, TITLE, "mono", respond,
                             segments=translations, transform=partial)
        if not batches or batches[0] != [0, 1, 2] or calls[:3] != [(t, True) for t in translations]:
            raise AssertionError(("unexpected initial batch", batches, calls))
        if not calls[3:] or any(text != TITLE for text, _ in calls[3:]):
            raise AssertionError(("expected only missing paragraph to retry", calls))
        result = output / "result"
        if recover:
            if proc.returncode:
                raise AssertionError(proc.stderr)
            with pdf.open(result / "mono.pdf") as doc:
                words = doc[0].get_text("words", sort=True)
                if [w[4] for w in words] != list(translations.values()):
                    raise AssertionError(("misplaced replies", words))
        elif not proc.returncode or result.exists() or "P1-T2" not in proc.stderr:
            raise AssertionError(("missing ID not reported", proc.stderr))


if __name__ == "__main__":
    for recover in (True, False):
        check(Path(sys.argv[1]).resolve(), recover)
    print("Partial batch recovered in order; permanent omission blocked")
