"""Run inside the packaged Windows environment, with a private working directory."""
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import uuid

from pdf2zh_next.desktop import exports, native_engine, storage


def check(root):
    source = root / "源文件-📄.pdf"
    target = root / "输出_双语对照.pdf"
    content = bytes(range(256)) * 8193
    source.write_bytes(content)
    identity = {"size_bytes": len(content), "sha256": hashlib.sha256(content).hexdigest()}
    assert storage.file_identity(source) == identity
    copy = exports.Exports._copy
    for invalid in (dict(identity, sha256="0"*64), dict(identity, size_bytes=0)):
        try:
            copy(source, target, invalid)
        except ValueError:
            pass
        else:
            raise AssertionError("accepted mismatched content")
        assert not target.exists() and not list(root.glob("*.partial"))
    fixed = uuid.uuid4()
    other = root / f".{fixed.hex}.partial"
    other.write_bytes(b"other")
    with patch.object(exports.uuid, "uuid4", return_value=fixed):
        try:
            copy(source, target, identity)
        except FileExistsError:
            pass
        else:
            raise AssertionError("reused another writer's temporary file")
    assert other.read_bytes() == b"other"
    copy(source, target, identity)
    assert target.read_bytes() == content
    source.write_bytes(b"changed")
    try:
        copy(source, target, storage.file_identity(source))
    except ValueError:
        pass
    else:
        raise AssertionError("overwrote saved version")
    assert target.read_bytes() == content


if __name__ == "__main__":
    assert native_engine._transfer() is not None, "missing native export ABI"
    with TemporaryDirectory(dir=".") as folder:
        check(Path(folder))
    with patch.object(native_engine, "_transfer", return_value=None), TemporaryDirectory(dir=".") as folder:
        check(Path(folder))
    print("Verified native and compatibility exports", flush=True)
