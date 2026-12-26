"""Regenerate the embedded Adobe CMaps, no network or compiler required.

Usage: python3 build/rust-cmaps.py /usr/share/poppler/cMap
Source: poppler-data 0.4.12, cMap/Adobe-* only. No cidToUnicode/ files.
Normal builds use the checked-in archive. Rust inflates individual maps on use.
"""

import argparse
import itertools
import json
import re
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "desktop/RustHost/vendor/brayer"
FAMILIES = ("GB1", "CNS1", "Korea1", "Japan1", "KR")


def blocks(text):
    pat = r"(\d+)\s+begin(cidrange|cidchar|codespacerange|bfchar|bfrange)\b(.*?)end\2"
    for count, kind, body in re.findall(pat, text, re.DOTALL):
        lines = [s.strip() for s in body.splitlines() if s.strip()]
        if len(lines) != int(count):
            raise ValueError(f"unexpected {kind} record count")
        for line in lines:
            fields = re.findall(r"<([a-fA-F0-9]+)>", line)
            yield kind, fields, line.split()[-1]


def unicode_table(text):
    # One NUL-delimited UTF-8 sequence per CID, including ligatures/IVSes.
    table = {}
    for kind, fields, _ in blocks(text):
        if kind == "codespacerange":
            continue
        first = int(fields[0], 16)
        last = first if kind == "bfchar" else int(fields[1], 16)
        raw = bytes.fromhex(fields[-1])
        for cid in range(first, last + 1):
            seq = (int.from_bytes(raw, "big") + cid - first).to_bytes(len(raw), "big")
            table[cid] = seq.decode("utf-16-be").replace("\0", "")
    return "\0".join(table.get(cid, "") for cid in range(max(table) + 1)).encode()


def encoding(text, family):
    base = re.search(r"/([A-Za-z0-9-]+)\s+usecmap", text)
    spaces = []
    ranges = [[], [], [], []]
    for kind, fields, last in blocks(text):
        lo, hi = int(fields[0], 16), int(fields[-1], 16)
        width = len(fields[0]) // 2
        if kind == "codespacerange":
            spaces.append([width, lo, hi])
        else:
            ranges[width - 1].append([lo, hi, int(last)])
    for group in ranges:
        group.sort()
        for a, b in itertools.pairwise(group):
            if a[1] >= b[0]:
                raise ValueError(f"overlapping character ranges {a} and {b}")
    return json.dumps(
        {
            "collection": family,
            "base": base[1] if base else "",
            "vertical": bool(re.search(r"/WMode\s+1\s+def", text)),
            "spaces": sorted(spaces),
            "ranges": ranges,
        },
        separators=(",", ":"),
    ).encode()


def generate(root):
    lock = json.loads(
        (ROOT / "source/pdf2zh_next/desktop/assets.lock.json").read_bytes()
    )
    wanted = {Path(row["path"]).stem for row in lock if row["path"].startswith("cmap/")}
    # ISO 32000 Identity-H / Identity-V are already implemented in Rust.
    wanted -= {"Identity-H", "Identity-V"}
    wanted.update(f"Adobe-{f}-UCS2" for f in FAMILIES)
    inputs = {p.name: p for p in root.glob("Adobe-*/*") if p.name in wanted}
    if inputs.keys() != wanted:
        raise ValueError(f"Missing maps {wanted - inputs.keys()}")
    archive = bytearray()
    notices, licenses = set(), set()
    for name, path in sorted(inputs.items()):
        text = path.read_text(encoding="latin-1")
        notice = [
            s[len("%%Copyright:") :].strip()
            for s in text.splitlines()
            if s.startswith("%%Copyright:") and "----------" not in s
        ]
        notices.add(notice[0])
        licenses.add("\n".join(notice[1:]).strip())
        family = path.parent.name.removeprefix("Adobe-")
        data = unicode_table(text) if name.endswith("-UCS2") else encoding(text, family)
        packed = zlib.compress(data, 9)
        archive.extend(
            name.encode("ascii") + b"\0" + struct.pack("<I", len(packed)) + packed
        )
    if len({" ".join(s.split()) for s in licenses}) != 1 or "Redistribution" not in min(
        licenses
    ):
        raise ValueError("Review the Adobe license changes")
    notice = (
        "Adobe CMap resources\n\n" + "\n".join(sorted(notices)) + "\n\n" + min(licenses)
    )
    (DEST / "LICENSE-ADOBE-CMAP").write_text(
        notice + "\n", encoding="utf-8", newline="\n"
    )
    (DEST / "resources/adobe-cmaps.bin").write_bytes(archive)
    print(f"{len(wanted)} maps, {len(archive)} bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    generate(parser.parse_args().root)
