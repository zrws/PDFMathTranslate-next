"""Stage the exact old worker for a local RSS comparison on Linux x86_64.

Use a clean Python 3.12 env containing the upstream project and test requirements.
This tool only creates files in a new .local/ subdirectory. It never patches the
active Python environment, the tracked sources or a packaged application.
"""

import argparse
import importlib.metadata
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

BASE = "800c09e3c4d4e1eb3575c664082d8006030860c6"
ROOT = Path(__file__).resolve().parents[2]


def stage(dest: Path, offline: bool):
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise RuntimeError("This baseline shim is for 64-bit Linux only")
    babeldoc = importlib.metadata.distribution("babeldoc")
    if babeldoc.version != "0.6.2":
        raise ValueError("The desktop patch set requires BabelDOC 0.6.2")
    if not dest.is_relative_to(ROOT / ".local"):
        raise ValueError("Use a new subdirectory of .local, e.g. .local/reference")
    dest.mkdir(parents=True, exist_ok=False)
    # git archive makes both source trees independent of the active checkout.
    with subprocess.Popen(
        [
            "git",
            "archive",
            "--format=tar",
            BASE,
            "source/pdf2zh_next",
            "desktop/RustHost",
            "build/patches/babeldoc",
            "build/apply-engine-patches.py",
        ],
        stdout=subprocess.PIPE,
        cwd=ROOT,
    ) as proc:
        with tarfile.open(fileobj=proc.stdout, mode="r|") as archive:
            archive.extractall(dest, filter="data")
        if proc.wait() != 0:
            raise RuntimeError(
                "Cannot read the baseline commit from the local git history"
            )
    site = dest / "site"
    for name in ["babeldoc", "babeldoc-0.6.2.dist-info"]:
        shutil.copytree(
            babeldoc.locate_file(name),
            site / name,
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
        )
    patch = subprocess.run(
        [
            sys.executable,
            "-B",
            dest / "build/apply-engine-patches.py",
            "--site-packages",
            site,
        ],
        # Keep git apply rooted at the staged tree. Without the ceiling it
        # discovers the parent checkout and skips paths outside this prefix.
        env={**os.environ, "GIT_CEILING_DIRECTORIES": str(dest.parent)},
        stdout=subprocess.PIPE,
        cwd=dest,
        check=True,
    )
    (dest / "baseline-patches.json").write_bytes(patch.stdout)
    host = dest / "desktop/RustHost"
    target = dest / "target"
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "-p",
            "pdfmath-core",
            "--target-dir",
            target,
            *(["--offline"] if offline else []),
        ],
        cwd=host,
        check=True,
    )
    # The Linux build omits the Windows-only raw-handle export. The old
    # helper already falls back when that export is missing. Adjust only
    # the early OS check, retaining all C ABI, layout and token logic.
    desktop = dest / "source/pdf2zh_next/desktop"
    loader = desktop / "native_engine.py"
    code = loader.read_text(encoding="utf-8")
    guard = 'if os.name != "nt" or not path.is_file() or path.is_symlink():'
    if code.count(guard) != 1:
        raise ValueError("Unexpected loader at the pinned commit")
    loader.write_text(
        code.replace(guard, "if not path.is_file() or path.is_symlink():"),
        encoding="utf-8",
    )
    shutil.copyfile(target / "release/libpdfmath_core.so", desktop / "pdfmath_core.dll")
    path = os.pathsep.join(map(str, (dest / "source", site)))
    probe = subprocess.run(
        [
            sys.executable,
            "-B",
            "-c",
            (
                "from pdf2zh_next.desktop import native_engine as e;"
                " assert e._load() is not None and e._transfer() is None"
            ),
        ],
        cwd=dest,
        env={**os.environ, "PYTHONPATH": path},
        check=True,
    )
    print(
        json.dumps(
            {
                "base": BASE,
                "pythonpath": path,
                "engine_check": probe.returncode,
                "patches": len(json.loads(patch.stdout)["patches"]),
            }
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    stage(args.output.resolve(), args.offline)
