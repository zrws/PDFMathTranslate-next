"""Fetch optional native dependencies using the exact archives in the lock file.

This is a build-only tool for Python 3.11+. No module is imported from any
downloaded package. Both the archive and the selected members are verified.
"""
import argparse
import hashlib
import json
import shutil
import tempfile
import urllib.request
import zipfile
from pathlib import Path

LOCK = Path(__file__).with_name("rust-runtime.lock.json")
TARGETS = ("windows-x64", "linux-x64")


def components(target, app_local_crt=False):
    if target not in TARGETS:
        raise ValueError(f"Unknown target {target}")
    lock = json.loads(LOCK.read_text(encoding="utf-8"))
    names = [target]
    if target == "windows-x64":
        names.append("webview2")
        if app_local_crt:
            names.append("vc143")
    return {key: lock[key] for key in names}


def digest(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest()


def regular(path):
    if not path.is_file() or path.is_symlink() or getattr(path.lstat(), "st_file_attributes", 0) & 0x400:
        raise ValueError(f"Expected an ordinary input file at {path}")
    return path


def verify(path, expected):
    if digest(regular(path)) != expected:
        raise ValueError(f"SHA-256 mismatch for {path}")


def get_archive(entry, cache, offline):
    url = entry["url"]
    path = cache / url.rsplit("/", 1)[1]
    if not path.exists():
        if offline:
            raise FileNotFoundError(f"Offline package is missing: {path}")
        print(f"Downloading {path.name}", flush=True)
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            pending = Path(tmp) / path.name
            with urllib.request.urlopen(url, timeout=120) as src, pending.open("xb") as out:
                if not src.geturl().startswith("https://"):
                    raise ValueError("Insecure package redirect")
                total = 0
                while chunk := src.read(1024 * 1024):
                    total += len(chunk)
                    if total > entry["bytes"]:
                        raise ValueError(f"Oversize package {path.name}")
                    out.write(chunk)
            verify(pending, entry["sha256"])
            pending.replace(path)
    verify(path, entry["sha256"])
    return path


def prepare(target, root, cache, offline, app_local_crt):
    cache.mkdir(parents=True, exist_ok=True)
    folder = root / target
    folder.mkdir(parents=True, exist_ok=True)
    for component in components(target, app_local_crt).values():
        source = get_archive(component, cache, offline)
        with zipfile.ZipFile(source) as package:
            for row in component["files"]:
                # Destination paths are exclusively from the repository lock,
                # never from an archive, Python installation or user profile.
                dest = folder / row["path"]
                dest.parent.mkdir(parents=True, exist_ok=True)
                if not dest.exists():
                    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
                        staged = Path(tmp) / dest.name
                        with package.open(row["member"]) as src, staged.open("xb") as stream:
                            shutil.copyfileobj(src, stream, 1024 * 1024)
                        verify(staged, row["sha256"])
                        staged.replace(dest)
                verify(dest, row["sha256"])
    print(f"Verified native runtime in {folder}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=(*TARGETS, "all"), required=True)
    parser.add_argument("--out", type=Path, required=True, help="Verified dependency directory")
    parser.add_argument("--cache", type=Path, help="Archive cache, defaults to OUT/downloads")
    parser.add_argument("--offline", action="store_true", help="Use only the local archive cache")
    parser.add_argument("--app-local-crt", action="store_true",
                        help="Include the Microsoft VC143 x64 runtime for authorized local use or redistribution")
    args = parser.parse_args()
    targets = TARGETS if args.target == "all" else (args.target,)
    for target in targets:
        prepare(target, args.out, args.cache or args.out / "downloads", args.offline, args.app_local_crt)


if __name__ == "__main__":
    main()
