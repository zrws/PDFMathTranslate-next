"""Offline CLI ZIP round-trip against a prepared, pinned native asset cache.

Requires Python 3.11+. Use --ocr to test both 35- and 38-entry packages.
One temporary archive and one extracted copy exist at a time. The inputs
are read-only. Run from an account that may access the specified assets.
Use --mode stage to test stage-rust.py. --mode legacy requires the original
BabelDOC package and its complete cache (including tiktoken and cmap).
"""

import argparse
import hashlib
import importlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[2]


def inventory(assets, ocr):
    base = REPO / "source/pdf2zh_next/desktop/assets.lock.json"
    for entry in json.loads(base.read_text(encoding="utf-8")):
        if entry["path"].startswith(("fonts/", "models/")):
            yield assets / entry["path"], entry, "sha3_256"
    if ocr:
        lock = REPO / "desktop/RustHost/service/src/ocr.lock.json"
        for entry in json.loads(lock.read_text(encoding="utf-8")):
            yield ocr / Path(entry["path"]).name, entry, "sha256"


def stage_readonly(source, dest):
    assert source.is_file() and not source.is_symlink(), source
    dest.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.link(source, dest)
    except OSError:
        shutil.copy(source, dest)


def verify(path, row, algorithm):
    assert path.is_file() and not path.is_symlink()
    assert path.stat().st_size == row["bytes"], path
    with path.open("rb") as data:
        assert hashlib.file_digest(data, algorithm).hexdigest() == row[algorithm], path


def verify_tree(target, rows):
    names = {row["path"] for _, row, _ in rows}
    assert {
        p.relative_to(target).as_posix() for p in target.rglob("*") if p.is_file()
    } == names
    for _, row, algorithm in rows:
        verify(target / row["path"], row, algorithm)


def check_stage(root, assets, ocr, rows):
    sys.path.insert(0, str(REPO / "build"))
    try:
        stage = importlib.import_module("stage-rust")
    finally:
        sys.path.pop(0)
    report = stage.stage_assets(root, assets, ocr)
    assert report == {
        "files": len(rows),
        "bytes": sum(row["bytes"] for _, row, _ in rows),
    }
    verify_tree(root / "resources/babeldoc", rows)
    print(
        f"Verified staged copies of {report['files']} files, bytes = {report['bytes']}",
        flush=True,
    )


def generate_legacy(root, assets, folder):
    # The old warmup can download data and modify a profile. Feed its actual
    # ZIP writer the prepared cache instead. It still verifies every digest.
    async def prepared():
        pass

    def locate(name, kind):
        assert kind in ("fonts", "models", "cmap", "tiktoken")
        assert Path(name).name == name
        path = assets / kind / name
        assert path.is_file() and not path.is_symlink(), path
        return path

    with patch.dict(os.environ, HOME=str(root), USERPROFILE=str(root)):
        from babeldoc.assets import assets as legacy

        with (
            patch.object(legacy, "get_cache_file_path", locate),
            patch.object(legacy, "async_warmup", prepared),
        ):
            legacy.generate_offline_assets_package(folder)
    archive = folder / f"offline_assets_{legacy.get_offline_assets_tag()}.zip"
    lock = REPO / "source/pdf2zh_next/desktop/assets.lock.json"
    names = {
        r["path"]: r["bytes"] for r in json.loads(lock.read_text(encoding="utf-8"))
    }
    with zipfile.ZipFile(archive) as zip_file:
        assert len(zip_file.infolist()) == len(names) == 182
        assert {f.filename: f.file_size for f in zip_file.infolist()} == names
    print(
        f"Legacy writer produced {archive.name}, entries = {len(names)}, bytes = {archive.stat().st_size}",
        flush=True,
    )


def check(root, binary, assets, ocr, mode):
    rows = list(inventory(assets, ocr))
    assert len(rows) == (38 if ocr else 35)
    if mode == "stage":
        check_stage(root, assets, ocr, rows)
        return
    # Isolate the executable from any bundled resources so a 35-file test
    # cannot accidentally auto-discover the three optional OCR models.
    exe = root / binary.name
    stage_readonly(binary, exe)
    home = root / "预热 profile"
    destination = root / "还原 profile"
    cache = Path(".cache/babeldoc")
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.upper().replace("-", "_").startswith("PDF2ZH_")
    }
    for key in ("http_proxy", "https_proxy", "all_proxy", "no_proxy"):
        env[key.upper()] = env[key] = "" if key == "no_proxy" else "http://127.0.0.1:9"
    # A Windows build may resolve an app-local VC++ runtime via PATH.
    env["PATH"] = str(binary.parent) + os.pathsep + env.get("PATH", "")

    def run(profile, *arguments):
        command = [str(exe), "--json", *(str(s) for s in arguments)]
        proc = subprocess.run(
            command,
            cwd=root,
            env=dict(env, PDF2ZH_HOME=str(profile)),
            capture_output=True,
            encoding="utf-8",
            timeout=1200,
            check=False,
        )
        assert proc.returncode == 0, (arguments[0], proc.returncode, proc.stderr[-360:])
        return json.loads(proc.stdout)

    folder = root / "离线 ZIP"
    if mode == "legacy":
        generate_legacy(root, assets, folder)
        result = run(destination, "--restore-offline-assets", folder)
        assert result["type"] == "finish" and Path(result["restored"]) == folder
        verify_tree(destination / cache, rows)
        print(
            f"Restored and independently verified exactly {len(rows)} native files",
            flush=True,
        )
        return

    names = {row["path"]: row["bytes"] for _, row, _ in rows}
    for source, row, algorithm in rows:
        verify(source, row, algorithm)
        stage_readonly(source, home / cache / row["path"])
    (home / cache / "fonts/unknown-file").write_bytes(b"never include me")
    status = run(home, "--warmup", *(["--ocr"] if ocr else []))
    assert status["state"] == "ready" and status["missing_count"] == 0
    assert status["ocr_ready"] == bool(ocr)
    print(f"Verified {len(rows)} pinned cache entries", flush=True)
    result = run(home, "--generate-offline-assets", folder, *(["--ocr"] if ocr else []))
    assert result["type"] == "finish"
    archive = Path(result["archive"])
    assert archive.parent == folder and archive.suffix == ".zip"
    with zipfile.ZipFile(archive) as zip_file:
        assert len(zip_file.infolist()) == len(rows)
        assert {f.filename: f.file_size for f in zip_file.infolist()} == names
    print(f"Checked asset list, ZIP bytes = {archive.stat().st_size}", flush=True)
    # Release temporary input copies before extracting on another profile.
    shutil.rmtree(home)
    source = archive if ocr else folder
    result = run(destination, "--restore-offline-assets", source)
    assert result["type"] == "finish" and Path(result["restored"]) == source
    verify_tree(destination / cache, rows)
    print(f"Restored and independently verified {len(rows)} files", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode", choices=("native", "stage", "legacy"), default="native"
    )
    parser.add_argument(
        "--bin", type=Path, help="Native binary for the native and legacy modes"
    )
    parser.add_argument(
        "--assets",
        required=True,
        type=Path,
        help="Prepared directory with fonts/ and models/",
    )
    parser.add_argument(
        "--ocr", type=Path, help="A directory containing all three verified OCR files"
    )
    parser.add_argument(
        "--temp-dir", type=Path, help="Parent directory for the disposable test profile"
    )
    args = parser.parse_args()
    if args.mode != "stage" and not args.bin:
        parser.error("--bin is required for the native and legacy modes")
    if args.mode == "legacy" and args.ocr:
        parser.error("The legacy BabelDOC package does not include OCR models")
    executable = args.bin.resolve(strict=True) if args.bin else None
    for variant in [None, args.ocr] if args.ocr else [None]:
        with tempfile.TemporaryDirectory(dir=args.temp_dir) as work:
            check(Path(work).resolve(), executable, args.assets, variant, args.mode)
