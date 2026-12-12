"""Paired CPU layout timing on the same pages, without reading or writing predictions."""

import hashlib
import json
import os
import time
from pathlib import Path

import numpy as np
import pymupdf
from babeldoc.docvision.doclayout import OnnxModel
from babeldoc.format.pdf.document_il.utils.mupdf_helper import get_no_rotation_img
from pdf2zh_next.desktop.native_engine import _MODEL_SHA, Core, _load


def main():
    root = Path(os.environ["PDFMATH_BENCH_ROOT"])
    path = next((Path.home() / ".cache/babeldoc/models").glob("*.onnx"))
    with path.open("rb") as f:
        assert hashlib.file_digest(f, "sha256").hexdigest() == _MODEL_SHA
    model = OnnxModel(str(path))
    assert model.model.get_providers() == ["CPUExecutionProvider"]
    core = Core(_load())
    run = {"square": model.predict, "native": lambda im: core._infer(model, im)}
    samples = []
    for name, pages in (
        ("0209272", (5, 7)),
        ("0302270", (8, 10)),
        ("9902004", (9, 26)),
    ):
        with pymupdf.open(root / "papers" / (name + ".pdf")) as doc:
            for page in pages:
                pix = get_no_rotation_img(doc[page - 1])
                image = np.frombuffer(pix.samples, np.uint8).reshape(
                    pix.height, pix.width, 3
                )[:, :, ::-1]
                if not samples:
                    for method in run.values():
                        method(image)
                row = {"paper": name, "page": page}
                for key in ("square", "native", "native", "square"):
                    start = time.perf_counter()
                    boxes = run[key](image)[0].boxes
                    elapsed = time.perf_counter() - start
                    row.setdefault(key, []).append(elapsed)
                    row[key + "_boxes"] = len(boxes)
                samples.append(row)
    print(
        json.dumps(
            {
                "pages": samples,
                "seconds": {k: sum(sum(r[k]) for r in samples) for k in run},
                "rectangular_calls_including_warmup": core.rectangular,
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
