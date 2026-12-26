"""Measure a legacy desktop archive after 1,000 saved jobs have been cleared.

No executed task, PDF, credentials, or model is required. Check every saved
version, path, fingerprint, output and immutable receipt after a fresh start.
"""

import argparse
import hashlib
import json
import runpy
import sys
import uuid
from pathlib import Path

control = runpy.run_path(str(Path(__file__).with_name("rust-web-history.py")))
KINDS = ("mono", "dual", "glossary")


def example(number):
    job = f"{number:016x}"
    key = uuid.UUID(int=number + 1, version=4)
    name = f"第 {number + 1} 份文献"
    outputs, files, receipts = {}, {}, {}
    for i, kind in enumerate(KINDS):
        leaf = f"{kind}.{'csv' if kind == 'glossary' else 'pdf'}"
        path = f"/samples/Downloads/{name}/{leaf}"
        output = {
            "size_bytes": 120500 + i + number,
            "sha256": hashlib.sha256(f"{job}/{kind}".encode()).hexdigest(),
            "output_revision": 1,
        }
        files[kind] = path
        outputs[kind] = {**output, "path": f"/samples/work/outputs/{job}/{leaf}"}
        identity = dict(output, task_id=job, kind=kind, saved_path=path)
        rid = str(uuid.uuid5(key, kind))
        receipts[rid] = {
            "export_id": rid,
            "identity": identity,
            "status": "verified",
            "saved_at": None,
        }
    task = {
        "id": job,
        "filename": name + ".pdf",
        "status": "done",
        "stage": "已完成",
        "progress": 100,
        "revision": 7,
        "options": {"no_dual": False, "no_mono": False, "auto_term_extraction": True},
        "outputs": outputs,
        "saved_paths": list(files.values()),
    }
    op = {"fingerprint": hashlib.sha256(job.encode()).hexdigest(), "files": files}
    return job, task, {str(key): op}, receipts


def legacy_data(count):
    state = json.loads(control["legacy_state"](0))
    for i in range(count):
        _, task, ops, receipts = example(i)
        for group, rows in (("exports", ops), ("receipts", receipts)):
            state[group].update(
                {key: dict(value, task=task) for key, value in rows.items()}
            )
    return json.dumps(state, ensure_ascii=False, separators=(",", ":")).encode()


def verify(state, count, compact):
    assert not state["tasks"] and not state["keys"]
    assert len(state["exports"]) == count
    assert len(state["receipts"]) == count * len(KINDS)
    for i in range(count):
        job, task, ops, receipts = example(i)
        copies = 0
        for group, rows in (("exports", ops), ("receipts", receipts)):
            for key, expected in rows.items():
                record = state[group][key]
                if "task" in record:
                    copies += 1
                    assert record.pop("task") == task
                else:
                    assert record.pop("task_id") == job
                assert record == expected
        assert copies == (1 if compact else 1 + len(KINDS))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path)
    parser.add_argument("--prior", type=Path)
    parser.add_argument("--python", type=Path, default=Path(sys.executable))
    parser.add_argument("--legacy-root", type=Path)
    parser.add_argument("--count", type=int, default=1000)
    args = parser.parse_args()
    if not (args.bin or args.prior or args.legacy_root) or not 1 <= args.count <= 5000:
        parser.error("Provide at least one program and 1 to 5000 tasks")
    data = legacy_data(args.count)
    result = {
        "tasks": args.count,
        "receipts": len(KINDS) * args.count,
        "input_bytes": len(data),
        "input_sha256": hashlib.sha256(data).hexdigest(),
    }
    for key, binary in (
        ("rust", args.bin),
        ("prior", args.prior),
        ("python", args.legacy_root),
    ):
        if binary is None:
            continue
        ref = args.legacy_root.resolve() if key == "python" else None
        command = (
            [args.python.absolute(), "-B", "-u", "-m", "pdf2zh_next.desktop.server"]
            if ref
            else [binary.resolve(), "serve"]
        )
        result[key] = control["measure"](
            command,
            data,
            0,
            ref,
            verify=lambda state, compact=key == "rust": verify(
                state, args.count, compact
            ),
        )
        if not ref:
            result[key]["binary_sha256"] = hashlib.sha256(
                binary.read_bytes()
            ).hexdigest()
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
