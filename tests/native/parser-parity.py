"""Run with unpatched BabelDOC 0.6.2, a built core library and optional PDFs."""
import ctypes as ct
import random
import statistics
import sys
from pathlib import Path
from types import SimpleNamespace

from babeldoc.format.pdf.new_parser.tokenizer import ContentStreamTokenizer

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "source/pdf2zh_next/desktop"))
import native_pdf

dll = ct.CDLL(str(Path(sys.argv[1]).resolve()))
dll.math_stream_v2.argtypes = (ct.c_char_p, ct.c_size_t, ct.c_void_p, ct.c_void_p, ct.c_size_t)
dll.math_font_mode_v1.argtypes = (ct.c_void_p, ct.c_size_t)
dll.math_font_mode_v1.restype = ct.c_double
core = SimpleNamespace(dll=dll, streams=0, operations=0, fallback_streams=0)


def compare(data, required=False):
    with native_pdf.parsing(core):
        result = native_pdf.content_operations(data)
    if result is None:
        assert not required
        return
    expected = ContentStreamTokenizer(data).iter_operations()
    if result != expected:
        for i, (a, b) in enumerate(zip(result, expected)):
            if a != b:
                raise AssertionError((i, a, b))
        raise AssertionError((len(result), len(expected)))


rng = random.Random(42)
for _ in range(1000):
    sizes = rng.choices([11., 10., 9.5, 12., 7.25], k=rng.randrange(1, 100))
    buf = (ct.c_double * len(sizes))(*sizes)
    assert dll.math_font_mode_v1(buf, len(buf)) == statistics.mode(sorted(sizes))
    value = rng.choice([b"/Name", b"<FEFF0041>", b"(A\\(B\\))", b"-1.25", b"[]", b"<<>>"])
    for _ in range(rng.randrange(8)):
        value = rng.choice([b"[ %item\n %s ]".replace(b"%s", value), b"<</Key " + value + b">>"])
    compare(b"/Span <</MCID 1 /ActualText " + value + b">> BDC EMC", True)

with native_pdf.parsing(core):
    for bad in (b"q /P <</A >> BDC", b"[>> TJ", b"/P << /X true >> DP"):
        assert native_pdf.content_operations(bad) is None

for path in sys.argv[2:]:
    import fitz
    before = core.streams, core.fallback_streams
    with fitz.open(path) as doc:
        for page in doc:
            compare(page.read_contents())
        print(Path(path).name, len(doc), "pages,", core.streams - before[0],
              "native,", core.fallback_streams - before[1], "fallback")
