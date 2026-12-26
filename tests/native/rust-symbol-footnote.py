"""Check the first-page author and funding note in 0209272 or 9902004.

Run with the original and its Rust mono or side-by-side dual PDF. The
reference on the author line can move horizontally with the translated name.
The note marker below the rule should stay in place and remain copyable.
"""

import argparse
import json

import pymupdf as pdf


def glyphs(page, shift):
    data = page.get_text(
        "rawdict",
        flags=pdf.TEXTFLAGS_RAWDICT & ~pdf.TEXT_PRESERVE_IMAGES,
        clip=pdf.Rect(shift, 0, page.rect.width, page.rect.height),
    )
    for block in data["blocks"]:
        for line in block["lines"]:
            for span in line["spans"]:
                for char in span["chars"]:
                    x, y = char["origin"]
                    yield char["c"], x - shift, y, pdf.Rect(char["bbox"])


def ink(page, clip):
    pix = page.get_pixmap(matrix=pdf.Matrix(4, 4), clip=clip, colorspace=pdf.csGRAY)
    return {i for i, sample in enumerate(pix.samples) if sample < 155}


def inspect(source, result):
    shift = result.rect.width - source.rect.width
    assert shift in (0, source.rect.width) and source.rect.height == result.rect.height
    rows = list(glyphs(result, shift))

    def markers(chars):
        found = sorted((c for c in chars if c[0] in "†‡"), key=lambda c: c[2])
        assert len(found) == 2, f"expected two copyable marks, got {found}"
        return found

    author, note = markers(glyphs(source, 0))
    ref, actual = markers(rows)
    assert author[0] == ref[0] and abs(author[2] - ref[2]) < 15
    assert any(
        c.isalpha() and 0 < ref[1] - x < 24 and abs(y - ref[2]) < 10
        for c, x, y, _ in rows
    ), "author reference detached"
    assert note[0] == actual[0]
    assert max(abs(note[j] - actual[j]) for j in (1, 2)) < 0.5, (
        f"note moved from {note[1:3]} to {actual[1:3]}"
    )
    expected = ink(source, note[3])
    rendered = ink(result, note[3] + (shift, 0, shift, 0))
    assert expected and len(expected & rendered) >= 0.9 * len(expected), "note hidden"
    assert any(
        "\u4e00" <= c <= "\u9fff" and 0 < x - actual[1] < 20 and -1 < y - actual[2] < 9
        for c, x, y, _ in rows
    ), "missing Chinese text beside the note marker"
    return {
        "author": ref[1:3],
        "note": actual[1:3],
        "ink_pixels": len(expected & rendered),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source")
    parser.add_argument("result")
    args = parser.parse_args()
    with pdf.open(args.source) as src, pdf.open(args.result) as dst:
        print(json.dumps(inspect(src[0], dst[0])))
