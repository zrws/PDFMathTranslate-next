"""Measure and validate cold PDF previews with scans or a dense vector plot.

Read Linux VmHWM after rendering and before draining the PNG. wait4 can also
count the driver's pre-exec memory, which is much larger than small previews.
Use --vector-only --bin NEW --compare OLD to measure nested vector streams
without generating the scan suite. No OCR, model inference or networking.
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


MONOCHROME = {"ccitt", "mono-flate", "stencil"}


def monochrome(encoding):
    # Use the same 1-bit checkerboard for a scanned fax, an inverted Flate
    # image and a stencil painted with the default black fill on white.
    size = COUNT * SIDE
    inv = int(encoding == "mono-flate")
    packed = b"".join(
        b"".join(bytes([255 * ((x + y + inv) % 2)]) * (SIDE // 8) for x in range(COUNT))
        * SIDE
        for y in range(COUNT)
    )
    if encoding == "ccitt":
        from PIL import Image

        out = io.BytesIO()
        with Image.frombytes("1", (size, size), packed) as image:
            image.save(out, "TIFF", compression="group4", tiffinfo={278: size, 262: 1})
        with Image.open(out) as tiff:
            (offset,) = tiff.tag_v2[273]
            (length,) = tiff.tag_v2[279]
        return out.getvalue()[offset : offset + length], (
            "/Filter /CCITTFaxDecode /DecodeParms << /K -1 "
            f"/Columns {size} /Rows {size} /BlackIs1 true >> "
        )
    decode = "/Decode [1 0] " if inv else ""
    return zlib.compress(packed), "/Filter /FlateDecode " + decode


def encoded_samples(encoding):
    if encoding in MONOCHROME:
        return monochrome(encoding)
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
    if encoding in ("flate", "flate-png", "flate-tiff"):
        predictor = {"flate": 1, "flate-tiff": 2, "flate-png": 12}[encoding]
        width = COUNT * SIDE
        previous = bytes(3 * width)
        compressor = zlib.compressobj()
        data = bytearray()
        for y in range(COUNT):
            row = b"".join(color(x, y) * SIDE for x in range(COUNT))
            if predictor == 2:
                # TIFF horizontal difference, with separate color components.
                row = row[:3] + bytes((a - b) & 255 for a, b in zip(row[3:], row))
            elif predictor == 12:
                # PNG Up. Rows after the first one in a block have zero residual.
                data.extend(
                    compressor.compress(
                        b"\x02" + bytes((a - b) & 255 for a, b in zip(row, previous))
                    )
                )
                previous = row
                row = b"\x02" + bytes(3 * width)
            for _ in range(SIDE - int(predictor == 12)):
                data.extend(compressor.compress(row))
        data.extend(compressor.flush())
        params = ""
        if predictor > 1:
            params = (
                f"/DecodeParms << /Columns {width} /Colors 3 "
                f"/BitsPerComponent 8 /Predictor {predictor} >> "
            )
        return data, "/Filter /FlateDecode " + params
    return None, ""


def create(path, encoding):
    tiled = encoding == "tiled"
    encoded, filters = encoded_samples(encoding.removeprefix("rotated-"))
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
        if encoding.startswith("rotated-"):
            body = "q 0 640 -640 0 640 0 cm /Img0 Do Q\n"
        start()
        write(f"<< /Length {len(body)} >>\nstream\n{body}endstream\nendobj\n")
        size_bytes = len(encoded) if encoded else size * size * 3
        image_type = "/ColorSpace /DeviceRGB /BitsPerComponent 8"
        if encoding in MONOCHROME:
            image_type = (
                "/ImageMask true /BitsPerComponent 1"
                if encoding == "stencil"
                else "/ColorSpace /DeviceGray /BitsPerComponent 1"
            )
        for i in range(n * n):
            start()
            write(
                f"<< /Type /XObject /Subtype /Image {image_type} "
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


def vector_page(path):
    """A 100,000-node plot with one panel nested in a PDF Form."""
    import math

    def panel(offset):
        wave = bytearray(b"0.8 w 0 0 0 RG\n")
        for j in range(10):
            for i in range(5000):
                t = i / 4999
                x = 24 + 592 * t
                y = 46 + offset + 26 * j + 10 * math.sin(math.tau * (j + 1) * t)
                wave.extend(f"{x:.2f} {y:.2f} {'l' if i else 'm'}\n".encode())
            wave.extend(b"S\n")
        return wave

    with pdf.open() as doc:
        page = doc.new_page(width=640, height=640)
        page.insert_text((24, 32), "Harmonics of a periodic signal", fontsize=16)

        def stream(data, dictionary="<<>>"):
            ref = doc.get_new_xref()
            doc.update_object(ref, dictionary)
            doc.update_stream(ref, bytes(data))
            return f"{ref} 0 R"

        form = stream(
            panel(300) + b"0 1 0 rg 620 620 8 8 re f\n",
            "<< /Type /XObject /Subtype /Form /BBox [0 300 640 640] >>",
        )
        resources = int(doc.xref_get_key(page.xref, "Resources")[1].split()[0])
        doc.xref_set_key(resources, "XObject", f"<< /Chart {form} >>")
        data = page.read_contents() + (
            b"q 8 0 0 8 12 620 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID \0\0\xff EI Q\n"
            b"/Chart Do\n"
        )
        data += panel(0) + b"1 0 0 rg 620 12 8 8 re f\n"
        doc.xref_set_key(page.xref, "Contents", stream(data))
        doc.save(path, garbage=3, deflate=True, no_new_id=True)


def check_vector(pix):
    # Three sentinels, then the path ink in both the Form and the outer stream.
    assert pix.pixel(32, 32) == (0, 0, 255)
    assert pix.pixel(1248, 32) == (0, 255, 0)
    assert pix.pixel(1248, 1248) == (255, 0, 0)
    for panel in (0, 300):
        for j in range(10):
            y = WIDTH - (46 + panel + 26 * j) * 2
            assert (
                min(pix.pixel(WIDTH // 2, row)[0] for row in range(y - 2, y + 3)) < 100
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
    if path.stem == "vector":
        check_vector(pix)
    else:
        check_scans(path, pix, raw, block)
    return {
        "input_bytes": path.stat().st_size,
        "peak_bytes": peak,
        "elapsed_seconds": round(seconds, 3),
        "pixels_sha256": hashlib.sha256(raw).hexdigest(),
    }


def check_scans(path, pix, raw, block):
    for y in range(COUNT):
        if path.stem in MONOCHROME:
            row = b"".join(
                bytes([255 * ((x + y) % 2)]) * (block * 3) for x in range(COUNT)
            )
            assert raw[y * block * len(row) : (y + 1) * block * len(row)] == row * block
            continue
        if path.stem.startswith("jpeg"):
            for x in range(COUNT):
                sample = pix.pixel(block * x + block // 2, block * y + block // 2)
                assert (
                    max(abs(a - b) for a, b in zip(sample, color(x, y), strict=True))
                    <= 4
                ), sample
            continue
        row = b"".join(
            (
                color(COUNT - 1 - y, x)
                if path.stem.startswith("rotated-")
                else color(x, y)
            )
            * block
            for x in range(COUNT)
        )
        assert raw[y * block * len(row) : (y + 1) * block * len(row)] == row * block


def digest(binary):
    sha = hashlib.sha256()
    with binary.open("rb") as f:
        while block := f.read(1024 * 1024):
            sha.update(block)
    return sha.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument(
        "--compare", type=Path, help="Prior binary, for an exact pixel comparison"
    )
    parser.add_argument(
        "--vector-only", action="store_true", help="Only test a 100,000-node plot"
    )
    parser.add_argument(
        "--save-vector", type=Path, help="Retain the same PDF for a translation test"
    )
    args = parser.parse_args()
    if args.save_vector and not args.vector_only:
        parser.error("--save-vector requires --vector-only")
    binary = args.bin.resolve(strict=True)
    with tempfile.TemporaryDirectory() as d:
        results = {"worker_sha256": digest(binary)}
        if args.compare:
            other = args.compare.resolve(strict=True)
            results["prior_sha256"] = digest(other)
        cases = [
            "tiled",
            "single",
            "flate",
            "flate-png",
            "flate-tiff",
            "rotated-flate-png",
            *sorted(MONOCHROME),
            "jpeg",
            "jpeg-sequential",
            "jpeg-progressive-420",
        ]
        for name in ["vector"] if args.vector_only else cases:
            path = Path(d) / f"{name}.pdf"
            if name == "vector":
                vector_page(path)
                if args.save_vector:
                    with args.save_vector.open("xb") as saved:
                        saved.write(path.read_bytes())
            else:
                create(path, name)
            results[name] = measure(binary, path)
            if args.compare:
                before = measure(other, path)
                assert before["pixels_sha256"] == results[name]["pixels_sha256"], name
                results[name]["prior"] = before
        if not args.vector_only:
            assert (
                results["tiled"]["pixels_sha256"] == results["single"]["pixels_sha256"]
            )
            for name in ["flate", "flate-png", "flate-tiff"]:
                assert (
                    results[name]["pixels_sha256"] == results["single"]["pixels_sha256"]
                )
            assert len({results[k]["pixels_sha256"] for k in MONOCHROME}) == 1
        print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
