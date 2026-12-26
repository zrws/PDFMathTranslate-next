"""Measure the Rust host's steady-state queue allocations without Windows.

Uses the in-tree Rust files, plus an optional earlier revision in Git.
Run after fetching the dependencies in desktop/RustHost/Cargo.lock.
No user data, browser, credentials or network are used.
"""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HOST = ROOT / "desktop/RustHost"
HARNESS = Path(__file__).with_name("queue-memory.rs")
BEFORE = "cb24705947d999e3a2e5978f11f9cf715673ab47"


def dependencies():
    """Ask Cargo for exact artifact filenames, including dependency search paths."""
    names = ["anyhow", "percent-encoding", "serde_json"]
    cmd = ["cargo", "build", "--locked", "--offline", "--message-format=json"]
    for name in names:
        cmd.extend(["-p", name])
    rows = subprocess.check_output(cmd, cwd=HOST).splitlines()
    paths = set()
    libraries = {}
    for row in rows:
        info = json.loads(row)
        if info.get("reason") != "compiler-artifact":
            continue
        for f in info["filenames"]:
            if not f.endswith(".rlib"):
                continue
            paths.add(str(Path(f).parent))
            libraries[info["target"]["name"]] = f
    args = ["-Ldependency=" + p for p in sorted(paths)]
    for name in names:
        name = name.replace("-", "_")
        args.extend(["--extern", f"{name}={libraries[name]}"])
    return args


def run(before, base, deps, hashes):
    side = "before" if before else "after"
    work = base / side
    work.mkdir()
    for name in ("tasks.rs", "frames.rs"):
        source = HOST / "src" / name
        raw = (
            subprocess.check_output(
                ["git", "show", f"{BEFORE}:{source.relative_to(ROOT).as_posix()}"],
                cwd=ROOT,
            )
            if before
            else source.read_bytes()
        )
        hashes[side + "/" + name] = hashlib.sha256(raw).hexdigest()
        text = raw.decode("utf-8")
        if name == "tasks.rs":
            # Remove only the Win32 clock formatter. The same date goes into
            # every table row, so a clock tick cannot look like a task edit.
            start = text.index("fn short_date(")
            end = text.index("fn display(", start)
            text = (
                text[:start]
                + 'fn short_date(_: &Value) -> String { "12-26 12:34".to_owned() }\n'
                + text[end:]
            )
            name = "model.rs"
        (work / name).write_text(text, encoding="utf-8")
    (work / "bench.rs").write_bytes(HARNESS.read_bytes())
    exe = work / ("bench.exe" if os.name == "nt" else "bench")
    subprocess.run(
        [
            "rustc",
            "--edition=2024",
            "--cfg",
            side,
            "-C",
            "opt-level=1",
            *deps,
            "bench.rs",
            "-o",
            exe,
        ],
        cwd=work,
        check=True,
    )
    results = [json.loads(line) for line in subprocess.check_output([exe]).splitlines()]
    assert len(results) == 4
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--compare",
        action="store_true",
        help="Also measure the Rust host at cb24705 (requires Git history)",
    )
    args = parser.parse_args()
    hashes = {HARNESS.name: hashlib.sha256(HARNESS.read_bytes()).hexdigest()}
    results = {
        "before_commit": BEFORE if args.compare else None,
        "measurement": "Requested heap bytes tracked around the System allocator, not process RSS",
        "scope": [
            "Rust desktop task table, pending frames and JSON patches with a fixed date string",
            "One running task, other active tasks queued, 50 terminal tasks and 25 displayed terms",
            "After the initial frame, before restoration, 40 updates to the same running task",
            "Excludes the Windows UI, WebView2, network, controller and PDF worker",
            "requested_bytes sums requests and reallocations, heap_peak measures simultaneous live bytes",
        ],
        "files": hashes,
        "cases": [],
    }
    deps = dependencies()
    with tempfile.TemporaryDirectory() as d:
        base = Path(d)
        previous = run(True, base, deps, hashes) if args.compare else None
        for i, after in enumerate(run(False, base, deps, hashes)):
            values = {
                key: after.pop(key)
                for key in ("active", "completed", "updates", "visible")
            }
            row = {**values, "after": after}
            if previous:
                before = previous[i]
                assert {key: before.pop(key) for key in values} == values
                row["before"] = before
                for key in ("heap_peak", "requested_bytes"):
                    row[f"{key}_reduction_pct"] = round(
                        100 * (1 - after[key] / before[key]), 2
                    )
            results["cases"].append(row)
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
