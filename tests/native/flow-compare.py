"""Compare complete translations, not just selected formula crops."""
import argparse
import json
import runpy
from pathlib import Path

import pymupdf

legacy = runpy.run_path(str(Path(__file__).with_name("legacy-pdf-audit.py")))


def compare(before, after, name):
    ref, new = [json.loads((root / f"{name}.json").read_text()) for root in (before, after)]
    if ref["sha256"] != new["sha256"] or ref["requests"] != new["requests"] or ref["hits"] != new["hits"]:
        raise ValueError("input or translation cache differs")
    if not new["native"] or not all(new["native"].values()) or ref["native"]:
        raise ValueError("native coverage not established")
    with pymupdf.open(before / ref["result"]) as left, pymupdf.open(after / new["result"]) as right:
        if len(left) != len(right) or len(right) != new["native"]["pages"]:
            raise ValueError("incomplete page coverage")
        pixels, text = [], []
        for i, (a, b) in enumerate(zip(left, right, strict=True), 1):
            if a.rect != b.rect or a.get_pixmap().samples != b.get_pixmap().samples:
                pixels.append(i)
            if a.get_text() != b.get_text():
                text.append(i)
        return dict(id=name, pixels=pixels, text=text, native=new["native"],
                    seconds=[ref["elapsed"], new["elapsed"]], requests=new["requests"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for key in ("papers", "before", "after"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    results = [compare(args.before, args.after, k) for k in legacy["CASES"]]
    checks = legacy["audit"](args.papers, args.after)
    print(json.dumps(dict(comparison=results, original=checks), indent=2))
    if any(r["pixels"] or r["text"] for r in results) or any(
        r["missing"] or r["extra"] or r["cjk_pages"] != r["pages"]
        or r["bold_norms"]["mismatched_pages"]
        or any(c["pixels"] for c in r["pixel_differences"]) for r in checks
    ):
        raise SystemExit(1)
