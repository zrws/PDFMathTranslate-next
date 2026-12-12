"""Check the production RGB path against the 2.10.0 layout pipeline on three papers.

Use the packaged Python, the new native core and a test home containing the
pinned ONNX file. No translation provider, network request or cache hit.
"""

import hashlib
import json
import os
import statistics
import time
from pathlib import Path
from unittest.mock import patch

import cv2
import numpy as np
import pymupdf
from babeldoc.docvision.doclayout import OnnxModel
from babeldoc.format.pdf.document_il.utils.mupdf_helper import get_no_rotation_img
from pdf2zh_next.desktop.native_engine import Core, _load, _MODEL_SHA


def reference(core, model, image):
    h, w = image.shape[:2]
    gain = 1024 / max(h, w)
    rh, rw = round(h * gain), round(w * gain)
    pix = model.resize_and_pad_image(image, new_shape=1024)
    tensor = np.empty(3 * 1024**2, dtype=np.float32)
    crop = core.dll.math_tensor_v1(pix.ctypes.data, tensor.ctypes.data, rw, rh)
    assert crop >= 0
    dy, dx = (crop, 0) if h < w else (0, crop)
    height, width = 1024 - 2 * dy, 1024 - 2 * dx
    return tensor[: 3 * height * width].reshape(1, 3, height, width), dx, dy


def reference_boxes(prediction, dx, dy, model, shape):
    rows = prediction[prediction[:, 4] > 0.25]
    rows[:, :4] += (dx, dy, dx, dy)
    model.scale_boxes((1024, 1024), rows[:, :4], shape)
    return rows[np.argsort(-rows[:, 4], kind="stable")]


class Recorder:
    """Capture the actual model input and opt into real CPU inference."""

    def __init__(self, session):
        self.session = session
        self.run_model = False
        self.calls = 0
        self.rows = None

    def run(self, outputs, inputs):
        self.started = time.perf_counter_ns()
        self.calls += 1
        self.tensor = inputs["images"]
        if self.run_model:
            self.rows = self.session.run(outputs, inputs)[0][0]
        return [self.rows[None, :, :]]


def main():
    root = Path(os.environ["PDFMATH_BENCH_ROOT"])
    path = next((Path.home() / ".cache/babeldoc/models").glob("*.onnx"))
    with path.open("rb") as stream:
        assert hashlib.file_digest(stream, "sha256").hexdigest() == _MODEL_SHA
    model = OnnxModel(str(path))
    assert model.model.get_providers() == ["CPUExecutionProvider"]
    recorder = Recorder(model.model)
    model.model = recorder
    dll = _load()
    assert dll is not None
    core = Core(dll)
    rng = np.random.default_rng(2100)
    rows = rng.uniform(0, 500, (300, 6)).astype(np.float32)
    rows[:, 2:4] += rows[:, :2]
    rows[:, 4] = rng.random(len(rows))
    rows[:3, 4] = [0, 0.25, 0.25001]
    rows[:, 5] = rng.integers(0, len(model._names), len(rows))
    before, after, sizes, real = [], [], [], []

    def check(image, run, swapped, measure):
        recorder.rows = rows.copy()
        recorder.run_model = run
        old_calls = recorder.calls
        for step in (("new", "old") if swapped else ("old", "new")):
            start = time.perf_counter_ns()
            if step == "old":
                tensor, dx, dy = reference(core, model, image)
                elapsed = time.perf_counter_ns() - start
                if measure:
                    before.append(elapsed / 1e6)
            else:
                boxes = core._infer(model, image)[0].boxes
                if measure:
                    after.append((recorder.started - start) / 1e6)
        assert recorder.calls == old_calls + 1
        assert np.array_equal(recorder.tensor, tensor)
        expected = reference_boxes(recorder.rows, dx, dy, model, image.shape[:2])
        actual = np.array(
            [(*box.xyxy, box.conf, box.cls) for box in boxes], dtype=np.float32
        ).reshape(-1, 6)
        assert np.array_equal(expected, actual), (expected.shape, actual.shape)
        if measure:
            sizes.append(recorder.tensor.nbytes)
        return len(boxes)

    synthetic = [(725, 1024), (1024, 753), (1024, 1024), (9, 1024), (1281, 958)]
    with patch.object(model, "predict", side_effect=AssertionError("unexpected fallback")):
        for w, h in synthetic:
            rgb = rng.integers(0, 256, (h, w, 3), dtype=np.uint8)
            check(rgb[:, :, ::-1], False, False, False)
        for name, pages in (
            ("0209272", (5, 7)),
            ("0302270", (8, 10)),
            ("9902004", (9, 26)),
        ):
            with pymupdf.open(root / "papers" / (name + ".pdf")) as doc:
                for i, page in enumerate(doc, 1):
                    pix = get_no_rotation_img(page)
                    image = np.frombuffer(pix.samples, np.uint8).reshape(
                        pix.height, pix.width, 3
                    )[:, :, ::-1]
                    run = i in pages
                    count = check(image, run, len(before) % 2, True)
                    if run:
                        real.append([name, i, count])

    assert len(real) == 6 and all(r[-1] > 0 for r in real)
    print(json.dumps({
        "opencv": cv2.__version__,
        "pages": len(before),
        "synthetic_shapes": len(synthetic),
        "actual_onnx": real,
        "median_input_ms": [statistics.median(v) for v in (before, after)],
        "mean_input_ms": [statistics.mean(v) for v in (before, after)],
        "tensor_bytes_mean": [3 * 1024**2 * 4, statistics.mean(sizes)],
    }, indent=2))


if __name__ == "__main__":
    main()
