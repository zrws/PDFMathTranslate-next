"""Issue #18. Run with the same arguments as paragraph_replay.py."""
import sys
import tempfile
from pathlib import Path

from paragraph_replay import FIRST, FIXED, FRACTION, TITLE, fixture, inspect_output, replay


def check(controller, font, target, mode, recover):
    def respond(text, batch):
        if text == FIRST or (recover and not batch):
            return FIXED[text]
        return "" if target == TITLE else "  \t "

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        source = root / "input.pdf"
        fixture(source, font, target)
        previous = root / "previous" / "result"
        previous.mkdir(parents=True)
        saved = previous / "mono.pdf"
        saved.write_bytes(source.read_bytes())
        output = root / "job"
        proc, calls = replay(controller, source, output, target, mode, respond)
        result = output / "result"
        if (target, True) not in calls or (target, False) not in calls:
            raise AssertionError(("retry not exercised", calls))
        if saved.read_bytes() != source.read_bytes():
            raise AssertionError("previous output was modified")
        if recover:
            if proc.returncode:
                raise AssertionError(proc.stderr)
            for kind in (["mono", "dual"] if mode == "both" else [mode]):
                inspect_output(result / (kind + ".pdf"), target)
        else:
            if not proc.returncode or result.exists():
                raise AssertionError("published an incomplete translation")
            if "P1-T2" not in proc.stderr:
                raise AssertionError(("missing original page/paragraph ID", proc.stderr))


if __name__ == "__main__":
    controller, font = [Path(p).resolve() for p in sys.argv[1:]]
    failures = []
    for target in (TITLE, FRACTION):
        for recover in (False, True):
            for mode in ("mono", "dual", "both"):
                try:
                    check(controller, font, target, mode, recover)
                except AssertionError as error:
                    failures.append((target, recover, mode, str(error)))
    if failures:
        raise AssertionError(failures)
    print("12 cases passed: blank replies rejected and valid retries published")
