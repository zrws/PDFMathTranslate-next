"""Measure and validate cold PDF previews with a large RGB scan or equivalent tiles.

Read Linux VmHWM after rendering and before draining the PNG. wait4 can also
count the driver's pre-exec memory, which is much larger than small previews.
"""

import argparse
import fcntl
import hashlib
import io
import json
import os
import subprocess
import tempfile
import time
import zlib
from pathlib import Path

import pymupdf as pdf

COUNT = 5
SIDE = 1024
WIDTH = 1280


def color(x, y):
    return bytes((35 + 42 * x, 23 + 49 * y, 242 - x * 23 - y * 19))


def encoded_samples(encoding):
    if encoding in ("jpeg-sequential", "jpeg-progressive-420"):
        from PIL import Image

        size = COUNT * SIDE
        with Image.new("RGB", (size, size)) as image:
            for y in range(COUNT):
                for x in range(COUNT):
                    image.paste(
                        tuple(color(x, y)),
                        (x * SIDE, y * SIDE, (x + 1) * SIDE, (y + 1) * SIDE),
                    )
            out = io.BytesIO()
            image.save(
                out,
                "JPEG",
                quality=94,
                subsampling=2,
                progressive=encoding == "jpeg-progressive-420",
            )
            return out.getvalue(), "/Filter /DCTDecode "
    if encoding == "jpeg":
        # PyMuPDF 1.25.2 writes a progressive image without chroma subsampling.
        size = COUNT * SIDE
        samples = b"".join(
            b"".join(color(x, y) * SIDE for x in range(COUNT)) * SIDE
            for y in range(COUNT)
        )
        image = pdf.Pixmap(pdf.csRGB, size, size, samples, False)
        return image.tobytes("jpg", jpg_quality=94), "/Filter /DCTDecode "
    if encoding == "flate":
        compressor = zlib.compressobj()
        data = bytearray()
        for y in range(COUNT):
            row = b"".join(color(x, y) * SIDE for x in range(COUNT))
            for _ in range(SIDE):
                data.extend(compressor.compress(row))
        data.extend(compressor.flush())
        return data, "/Filter /FlateDecode "
    return None, ""


def create(path, encoding):
    tiled = encoding == "tiled"
    encoded, filters = encoded_samples(encoding)
    # Same artwork, different PDF structures. Write uncompressed scan lines so
    # the generator need not hold an extra 75 MiB bitmap.
    offsets = [0]
    with path.open("xb") as dest:

        def write(text):
            dest.write(text.encode("ascii"))

        def start():
            write_id = len(offsets)
            offsets.append(dest.tell())
            write(f"{write_id} 0 obj\n")

        write("%PDF-1.7\n")
        start()
        write("<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        start()
        write("<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n")
        n = COUNT if tiled else 1
        size = SIDE * COUNT // n
        step = 640 // n
        names = " ".join(f"/Img{i} {i + 5} 0 R" for i in range(n * n))
        start()
        write(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 640 640] "
            f"/Resources << /XObject << {names} >> >> /Contents 4 0 R >>\nendobj\n"
        )
        body = "".join(
            f"q {step} 0 0 {step} {(i % n) * step} {640 - (i // n + 1) * step} cm /Img{i} Do Q\n"
            for i in range(n * n)
        )
        start()
        write(f"<< /Length {len(body)} >>\nstream\n{body}endstream\nendobj\n")
        size_bytes = len(encoded) if encoded else size * size * 3
        for i in range(n * n):
            start()
            write(
                "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /BitsPerComponent 8 "
                f"/Width {size} /Height {size} {filters}/Length {size_bytes} >>\nstream\n"
            )
            if encoded:
                dest.write(encoded)
            elif tiled:
                row = color(i % n, i // n) * SIDE
                for _ in range(SIDE):
                    dest.write(row)
            else:
                for y in range(COUNT):
                    row = b"".join(color(x, y) * SIDE for x in range(COUNT))
                    for _ in range(SIDE):
                        dest.write(row)
            write("\nendstream\nendobj\n")
        startxref = dest.tell()
        write(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n")
        for off in offsets[1:]:
            write(f"{off:010} 00000 n \n")
        write(
            f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{startxref}\n%%EOF\n"
        )


def measure(binary, path):
    # The CLI prepares the entire PNG before emitting the JSON header.
    # A bounded pipe keeps its address space alive for the measurement.
    start = time.monotonic()
    with subprocess.Popen(
        [binary, "preview", path, "1", str(WIDTH)],
        stdout=subprocess.PIPE,
        pipesize=4096,
        bufsize=0,
        env=dict(os.environ, PDF2ZH_HOME=str(path.parent)),
    ) as child:
        try:
            capacity = fcntl.fcntl(child.stdout.fileno(), fcntl.F_GETPIPE_SZ)
            assert json.loads(child.stdout.readline(256)) == {
                "page_count": 1,
                "page_index": 1,
            }
            status = Path(f"/proc/{child.pid}/status").read_text()
            peak = next(
                int(s.split()[1]) * 1024
                for s in status.splitlines()
                if s.startswith("VmHWM:")
            )
            png = child.stdout.read()
            assert len(png) > capacity
            assert child.wait(timeout=30) == 0
        finally:
            if child.poll() is None:
                child.kill()
    seconds = time.monotonic() - start
    pix = pdf.Pixmap(png)
    assert pix.width == pix.height == WIDTH and pix.n == 3
    raw = pix.samples
    block = WIDTH // COUNT
    for y in range(COUNT):
        if path.stem.startswith("jpeg"):
            for x in range(COUNT):
                sample = pix.pixel(block * x + block // 2, block * y + block // 2)
                assert (
                    max(abs(a - b) for a, b in zip(sample, color(x, y), strict=True))
                    <= 4
                ), sample
            continue
        row = b"".join(color(x, y) * block for x in range(COUNT))
        assert raw[y * block * len(row) : (y + 1) * block * len(row)] == row * block
    return {
        "input_bytes": path.stat().st_size,
        "peak_bytes": peak,
        "elapsed_seconds": round(seconds, 3),
        "pixels_sha256": hashlib.sha256(raw).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument(
        "--compare", type=Path, help="Prior binary, for an exact pixel comparison"
    )
    args = parser.parse_args()
    binary = args.bin.resolve(strict=True)
    with tempfile.TemporaryDirectory() as d:
        results = {"worker_sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}
        if args.compare:
            other = args.compare.resolve(strict=True)
            results["prior_sha256"] = hashlib.sha256(other.read_bytes()).hexdigest()
        for name in [
            "tiled",
            "single",
            "flate",
            "jpeg",
            "jpeg-sequential",
            "jpeg-progressive-420",
        ]:
            path = Path(d) / f"{name}.pdf"
            create(path, name)
            results[name] = measure(binary, path)
            if args.compare:
                before = measure(other, path)
                assert before["pixels_sha256"] == results[name]["pixels_sha256"], name
                results[name]["prior"] = before
        assert results["tiled"]["pixels_sha256"] == results["single"]["pixels_sha256"]
        assert results["flate"]["pixels_sha256"] == results["single"]["pixels_sha256"]
        print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
