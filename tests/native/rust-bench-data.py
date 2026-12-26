"""Check the public benchmark data. Only --fetch connects to external sites.

Downloads the unmodified three papers and the four inference files on request.
Use a dedicated, trusted, writable staging directory. The optional home check
uses the historical asset lock, since both engines run against the same cache.
"""

import argparse
import hashlib
import json
import runpy
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REV = "046f55aec303cdee3e0318604406d4df20f1e8ea"
MODEL = f"https://huggingface.co/Xenova/opus-mt-en-zh/resolve/{REV}/"
FILES = {
    "onnx/encoder_model_quantized.onnx": (
        52899742,
        "d3b7912bf6a9bd27e4c074c2df91d4ff3d5b4bc5f7f6c8d7cc9c805c98fbafee",
    ),
    "onnx/decoder_model_merged_quantized.onnx": (
        60212804,
        "023be4f841f4c47cd65fffcbaa81c0d99d7f7e0138f7ba0e03fa220a4e688aff",
    ),
    "vocab.json": (
        1747795,
        "22c957348eed495ee925afc40a36da3e387c8a34a734c8486967c2dca271613e",
    ),
    "source.spm": (
        806435,
        "5775ddc9e3ff2fae91554da56468ad35ff56edaba870fea74447bc7234bfdaa8",
    ),
}
PAPERS = {"0209272": 157541, "0302270": 229101, "9902004": 767885}


def check(path, size, digest, alg="sha256"):
    if path.stat().st_size == size:
        with path.open("rb") as stream:
            if hashlib.file_digest(stream, alg).hexdigest() == digest:
                return
    raise ValueError(f"Length or {alg} mismatch on {path.name}")


def prepare(path, url, size, digest, fetch):
    if not path.exists() and fetch:
        path.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
            part = Path(tmp) / path.name
            with (
                urllib.request.urlopen(url, timeout=180) as response,
                part.open("xb") as f,
            ):
                while buf := response.read(1024 * 256):
                    f.write(buf)
                    if f.tell() > size:
                        raise ValueError(f"Excess data for {path.name}")
            check(part, size, digest)
            path.hardlink_to(part)
    check(path, size, digest)
    print(f"{digest}  {path.name}")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path, help="PDFMATH_BENCH_ROOT")
    p.add_argument("--home", type=Path, help="Also verify all old desktop resources")
    p.add_argument(
        "--fetch", action="store_true", help="Download missing papers and OPUS files"
    )
    args = p.parse_args()
    cases = runpy.run_path(str(HERE / "legacy-pdf-audit.py"))["CASES"]
    for ident, size in PAPERS.items():
        prepare(
            args.root / "papers" / f"{ident}.pdf",
            f"https://arxiv.org/pdf/math/{ident}",
            size,
            cases[ident][0],
            args.fetch,
        )
    for name, (size, digest) in FILES.items():
        prepare(
            args.root / "models" / Path(name).name,
            MODEL + name,
            size,
            digest,
            args.fetch,
        )
    if args.home:
        lock = HERE.parents[1] / "source/pdf2zh_next/desktop/assets.lock.json"
        assets = json.loads(lock.read_bytes())
        for row in assets:
            path = args.home / ".cache/babeldoc" / row["path"]
            check(path, row["bytes"], row["sha3_256"], "sha3_256")
        print(f"Verified {len(assets)} shared desktop assets.")


if __name__ == "__main__":
    main()
