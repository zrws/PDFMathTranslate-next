"""Create an image-heavy PDF without a memory-heavy generator, then verify its output.

For example, generate a 144 MiB input with "--generate input.pdf", run
rust-service-bench.py on that file and pass both paths to "--check".
"""

import argparse
import hashlib
from pathlib import Path


def create(target, pages, repeat=False):
    if not 1 <= pages <= 512:
        raise ValueError("choose 1 to 512 pages")
    # The two-page stress case stores the same 75 MiB RGB data twice
    # in distinct PDF objects. Both streams must compare equal all the way
    # through the last byte to share a single resource in the output.
    side = 5120 if repeat else 1024
    if repeat and pages != 2:
        raise ValueError("use 2 pages with --repeat-image")
    raw_size = side * side * 3
    positions = [0]
    with target.open("xb") as f:

        def start(number):
            assert number == len(positions)
            positions.append(f.tell())
            f.write(f"{number} 0 obj\n".encode())

        f.write(b"%PDF-1.7\n%\xe4\xe3\xe2\xe1\n")
        start(1)
        f.write(b"<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        start(2)
        kids = " ".join(f"{4 + 3 * n} 0 R" for n in range(pages))
        f.write(f"<< /Type /Pages /Kids [{kids}] /Count {pages} >>\nendobj\n".encode())
        start(3)
        f.write(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n")
        for n in range(pages):
            idx = 4 + 3 * n
            start(idx)
            f.write(
                (
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 512 720] "
                    "/Resources << /Font << /F 3 0 R >> "
                    f"/XObject << /I {idx + 2} 0 R >> >> /Contents {idx + 1} 0 R >>\nendobj\n"
                ).encode()
            )
            body = (
                "q 400 0 0 400 56 132 cm /I Do Q\n"
                "BT /F 12 Tf 56 658 Td 18 TL\n"
                f"(The results of the measurement are shown in diagram {n + 1}.) Tj T*\n"
                "(The distribution of colors depends on the local temperature.) Tj T*\n"
                "(The first sample was collected during the summer.) Tj ET\n"
            ).encode()
            start(idx + 1)
            f.write(
                f"<< /Length {len(body)} >>\nstream\n".encode()
                + body
                + b"\nendstream\nendobj\n"
            )
            start(idx + 2)
            f.write(
                (
                    f"<< /Type /XObject /Subtype /Image /Width {side} /Height {side} "
                    f"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {raw_size} >>\nstream\n"
                ).encode()
            )
            # Make compression cheap, so the benchmark mostly measures input.
            phase = 0 if repeat else n
            blocks = [
                b"".join(
                    bytes(((k + phase) % 256, (j * 3 + phase) % 256, (k + j) % 256))
                    * (side // 32)
                    for k in range(32)
                )
                for j in range(32)
            ]
            for row in blocks:
                f.write(row * (side // 32))
            f.write(b"\nendstream\nendobj\n")
        xref = f.tell()
        f.write(f"xref\n0 {len(positions)}\n0000000000 65535 f \n".encode())
        for offset in positions[1:]:
            f.write(f"{offset:010d} 00000 n \n".encode())
        f.write(
            f"trailer\n<< /Size {len(positions)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
        )
    print(f"Generated {target} ({target.stat().st_size / 2**20:.2f} MiB)")


def check(source, output):
    import pymupdf as pdf

    with pdf.open(source) as src, pdf.open(output) as dual:
        assert len(src) == len(dual)
        assert not dual.is_repaired
        embedded = {}
        for i in range(len(dual)):
            page = dual[i]
            assert page.rect == pdf.Rect(0, 0, 1024, 720)
            # Validate the decompressed image on every page and both renders.
            original = src[i].get_images()[0][0]
            digest = hashlib.sha256(src.xref_stream(original)).digest()
            occurrences = page.get_images()
            # Distinct source objects with the same image must converge.
            assert embedded.setdefault(digest, occurrences[0][0]) == occurrences[0][0]
            assert occurrences and len({img[0] for img in occurrences}) == 1, (
                i,
                occurrences,
            )
            assert (
                hashlib.sha256(dual.xref_stream(occurrences[0][0])).digest() == digest
            )
            clip = pdf.Rect(56, 188, 456, 588)
            orig = src[i].get_pixmap(clip=clip).samples
            assert orig == page.get_pixmap(clip=clip).samples
            assert orig == page.get_pixmap(clip=clip + (512, 0, 512, 0)).samples
            assert "measurement" in page.get_text(clip=pdf.Rect(0, 0, 512, 720))
            assert "测试" in page.get_text(clip=pdf.Rect(512, 0, 1024, 720))
        print(
            f"{len(src)} pages verified. Output {output.stat().st_size / 2**20:.2f} MiB"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--generate", type=Path)
    group.add_argument("--check", type=Path, nargs=2, metavar=("SOURCE", "DUAL"))
    parser.add_argument("--pages", type=int)
    parser.add_argument(
        "--repeat-image",
        action="store_true",
        help="Generate two identical large images, one object per page",
    )
    options = parser.parse_args()
    if options.generate:
        pages = (
            options.pages
            if options.pages is not None
            else (2 if options.repeat_image else 48)
        )
        create(options.generate, pages, options.repeat_image)
    else:
        check(*options.check)
