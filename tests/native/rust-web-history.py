"""Linux control-service memory benchmark using the private desktop HTTP API.

Start a fresh process for each fixture and each implementation. No browser,
PDF, model, external request or non-stdlib Python driver dependency is needed.
For comparison supply the Python interpreter with the original dependencies and
the directory staged by rust-legacy-reference.py. That staging area is read-only.
"""

import argparse
import http.client
import json
import os
import re
import secrets
import selectors
import subprocess
import sys
import tempfile
import time
from functools import partial
from pathlib import Path
from urllib.parse import urlencode

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "desktop/RustHost/service/src/settings/fixtures/python-snapshot.json"


def legacy_state(count):
    """Old storage.py kept the queued response alongside the completed task."""
    options = dict(
        json.loads(FIXTURE.read_text(encoding="utf-8")),
        lang_in="en",
        lang_out="zh-CN",
        pages="1-5",
        no_mono=True,
        no_dual=False,
        watermark_output_mode="watermarked",
        auto_term_extraction=True,
    )
    tasks, keys = {}, {}
    now = int(time.time()) - count
    for i in range(count):
        stamp = now + i
        ident = f"{i:016x}"
        row = {
            "id": ident,
            "filename": f"论文 {i}.pdf",
            "file_path": "",
            "file_sha256": f"{i:064x}",
            "page_count": 9,
            "lang_in": "en",
            "lang_out": "zh-CN",
            "options": options,
            "status": "queued",
            "phase": "preparing",
            "stage": "等待资源与工作线程",
            "message": "排队中",
            "error": "",
            "progress": 0,
            "revision": 1,
            "created_at": stamp,
            "finished_at": None,
            "outputs": {},
            "saved_paths": [],
            "parent_task_id": None,
            "cancel_requested": False,
        }
        keys["create:" + ident] = {
            "task_id": ident,
            "request_hash": f"{2 * i:064x}",
            "fingerprint": f"{2 * i + 1:064x}",
            "ts": stamp,
            "response": row,
        }
        tasks[ident] = dict(
            row,
            status="cancelled",
            revision=2,
            stage="已取消",
            message="未启动翻译",
            finished_at=stamp + 0.5,
            cancel_requested=True,
        )
    state = {
        "prefs": {"download_dir": "", "resource_tier": "balanced", "requested_qps": 4},
        "tasks": tasks,
        "keys": keys,
        "receipts": {},
        "exports": {},
    }
    return json.dumps(state, ensure_ascii=False, separators=(",", ":")).encode()


def memory(pid):
    data = Path(f"/proc/{pid}/status").read_text()
    return {
        k: int(v) * 1024
        for k, v in re.findall(r"^(VmRSS|VmHWM):\s+(\d+) kB", data, re.MULTILINE)
    }


def handshake(process, boot):
    process.stdin.write(json.dumps(boot) + "\n")
    process.stdin.flush()
    with selectors.DefaultSelector() as ready:
        ready.register(process.stdout, selectors.EVENT_READ)
        if not ready.select(180):
            raise TimeoutError("Service startup exceeded three minutes")
    line = process.stdout.readline()
    if not line:
        raise RuntimeError("No desktop handshake. Check service dependencies.")
    info = json.loads(line)
    assert info["pid"] == process.pid
    return info["port"]


def request(port, token, resource, method="GET", payload=None):
    local = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    try:
        headers = {
            "Authorization": "Bearer " + token,
            "Content-Type": "application/json",
        }
        body = json.dumps(payload) if payload is not None else None
        local.request(method, "/api/" + resource, body=body, headers=headers)
        response = local.getresponse()
        assert response.status == 200, (method, resource, response.status)
        return json.load(response)
    finally:
        local.close()


def check(port, token, count):
    get = partial(request, port, token)
    assert get("health")["control_ready"]
    assert get("settings")["services"]
    remaining = count
    cursor = None
    while True:
        query = {"limit": 50}
        if cursor:
            query["cursor"] = cursor
        page = get("history?" + urlencode(query))
        assert not page["active"]
        assert len(page["history"]) == min(50, remaining)
        for row in page["history"]:
            remaining -= 1
            assert row["id"] == f"{remaining:016x}"
            assert row["status"] == "cancelled"
            assert "settings_snapshot" not in row["options"]
            assert "credential_fields" not in row["options"]
        cursor = page["next_cursor"]
        assert bool(cursor) == bool(remaining)
        if not cursor:
            break
    if count:
        config = get("tasks/0000000000000000/configuration")
        assert config["settings_snapshot"]["pdf"]["pages"] == "1-5"


def check_writer_lock(root, expected):
    # Match desktop/runtime.py's Unix lock from a separate process.
    import fcntl

    with (root / ".writer.lock").open("r+b") as file:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            locked = True
        else:
            locked = False
        assert locked == expected, "Unexpected desktop writer lock state"


def contract(port, token, root):
    """Inspect the original desktop API in a separate, disposable workspace."""
    check_writer_lock(root, True)
    api = partial(request, port, token)
    rows = {
        name: api(name)
        for name in (
            "health",
            "settings",
            "prefs",
            "capabilities",
            "channels",
            "model-calls",
            "model-calls?grouped=true",
            "assets/status",
            "history",
            "tasks",
            "glossary",
            "tasks/0000000000000000",
            "tasks/0000000000000000/configuration",
        )
    }
    rows["POST auth/ticket"] = api("auth/ticket", "POST", {})
    rows["PUT prefs"] = api("prefs", "PUT", {"download_dir": str(root / "downloads")})
    return rows


def compare_contracts(rust, python):
    """Require the original fields, but allow extra options in the Rust API."""

    def fields(path, current, old):
        assert type(current) is type(old), path
        if isinstance(old, dict):
            for name, value in old.items():
                assert name in current, (path, name)
                assert type(current[name]) is type(value), (path, name)
        elif isinstance(old, list):
            assert len(current) == len(old), path

    for name, row in python.items():
        fields(name, rust[name], row)
    for name in ("settings", "capabilities"):
        assert set(rust[name]["services"]) == set(python[name]["services"])
    guides = rust["settings"]["channel_guides"]
    for service, guide in python["settings"]["channel_guides"].items():
        fields(service, guides[service], guide)
    for name, left, right in (
        ("history", rust["history"]["history"], python["history"]["history"]),
        ("tasks", rust["tasks"], python["tasks"]),
    ):
        assert len(left) == len(right) == 3
        for current, old in zip(left, right):
            assert current["id"] == old["id"]
            fields(name, current, old)
            fields(name + ".options", current["options"], old["options"])
    print(
        f"Checked writer locks and {len(python)} desktop API responses", file=sys.stderr
    )


def measure(
    command, data, count, reference=None, *, inspect=False, probe=None, verify=None
):
    with tempfile.TemporaryDirectory(prefix="pdfmath-history-") as home:
        root = Path(home)
        state = root / "config/desktop-state.json"
        state.parent.mkdir()
        state.write_bytes(data)
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.upper().replace("-", "_").startswith(("PDF2ZH_", "PYTHON"))
        }
        env.update(
            PDF2ZH_HOME=home,
            PDF2ZH_LEGACY_ROOT=str(root / "legacy"),
            HOME=home,
            USERPROFILE=home,
            XDG_CACHE_HOME=str(root / ".cache"),
            XDG_CONFIG_HOME=str(root / ".config"),
            NO_PROXY="127.0.0.1,localhost",
        )
        if reference:
            env["PYTHONPATH"] = os.pathsep.join(
                str(reference / name) for name in ("source", "site")
            )
            env["PYTHONDONTWRITEBYTECODE"] = "1"
            env["PYTHONNOUSERSITE"] = "1"
            env["PYTHONUTF8"] = "1"
        boot = {"token": secrets.token_hex(32), "downloads": str(root / "downloads")}
        with subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            cwd=home,
            env=env,
        ) as process:
            try:
                port = handshake(process, boot)
                if inspect:
                    rows = contract(port, boot["token"], root)
                elif probe:
                    rows = probe(process.pid, port, boot["token"])
                else:
                    start = memory(process.pid)
                    check(port, boot["token"], count)
                    after = memory(process.pid)
            finally:
                process.stdin.close()
                try:
                    process.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
            assert process.returncode == 0
        if verify:
            verify(json.loads(state.read_bytes()))
        if probe:
            return rows
        if inspect:
            check_writer_lock(root, False)
            return rows
        return {
            "startup_rss_bytes": start["VmRSS"],
            "after_read_rss_bytes": after["VmRSS"],
            "peak_rss_bytes": after["VmHWM"],
            "final_state_bytes": state.stat().st_size,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--tasks", type=int, default=1000)
    parser.add_argument(
        "--legacy-root", type=Path, help="Directory staged by rust-legacy-reference.py"
    )
    parser.add_argument("--python", type=Path, default=Path(sys.executable))
    parser.add_argument(
        "--contract",
        action="store_true",
        help="Also compare desktop API responses after the RSS measurements",
    )
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("Linux /proc required")
    if not 1 <= args.tasks <= 10000:
        parser.error("--tasks must be between 1 and 10000")
    reference = args.legacy_root and args.legacy_root.resolve()
    if reference and not (reference / "source/pdf2zh_next/desktop/server.py").is_file():
        parser.error("No staged legacy server in --legacy-root")
    if args.contract and not reference:
        parser.error("--contract requires --legacy-root")
    rust = [args.bin.resolve(), "serve"]
    python = [args.python.absolute(), "-B", "-u", "-m", "pdf2zh_next.desktop.server"]
    for count in (0, args.tasks):
        data = legacy_state(count)
        result = {"tasks": count, "initial_state_bytes": len(data)}
        result["rust"] = measure(rust, data, count)
        if reference:
            result["python"] = measure(python, data, count, reference)
        print(json.dumps(result), flush=True)
    if args.contract:
        data = legacy_state(3)
        compare_contracts(
            measure(rust, data, 3, inspect=True),
            measure(python, data, 3, reference, inspect=True),
        )


if __name__ == "__main__":
    main()
