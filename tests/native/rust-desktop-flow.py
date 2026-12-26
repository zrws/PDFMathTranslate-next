"""Compare Linux desktop service trees on the authored averaging handout.

The same HTTP driver and separate keyless Ollama fixture serve both versions.
Neither is a descendant of the measured desktop controller. See the companion
rust-desktop-flow.md for requirements, scope, and interpretation.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import hashlib
import http.client
import json
import os
import re
import secrets
import selectors
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
BASE = "800c09e3c4d4e1eb3575c664082d8006030860c6"
CORPUS = HERE / "handout" / "zh.json"
POLICY = {
    "tier": "eco",
    "document_concurrency": 1,
    "local_compute_threads": 2,
    "api_qps_cap": 2,
    "api_inflight_limit": 4,
    "preview_concurrency": 1,
    "gpu": False,
}
OPTIONS = {
    "lang_in": "en",
    "lang_out": "zh-CN",
    "pages": "1",
    "no_mono": False,
    "no_dual": False,
    "watermark_output_mode": "no_watermark",
    "auto_term_extraction": False,
    "save_mode": "custom",
    "auto_export": True,
}

MODEL = "handout-fixed"
MARKER = "## Here is the input:"
VARIABLES = re.compile(r"\{v\d+\}")


class Fixed:
    def __init__(self, mapping):
        self.mapping = mapping
        self.hits = Counter()
        self.exact = self.normalised = self.unmatched = self.health = 0
        self.requests = self.errors = self.disconnected = 0
        self.lock = threading.Lock()

    def translate(self, text):
        # The corpus is authored for this one document. Python and Rust can
        # group formulas differently. Preserve every original variable token.
        compact = " ".join(text.split())
        if compact == "Hello":
            self.health += 1
            return "你好"
        if compact in self.mapping:
            self.exact += 1
            self.hits[compact] += 1
            return self.mapping[compact]
        # Accept old formula names and split number/unit fragments around a
        # single placeholder in the two temperature examples.
        for src, dst in self.mapping.items():
            variables = VARIABLES.findall(src)
            if not variables:
                continue
            pattern = re.escape(src).replace(r"\ ", r"\s*")
            for token in variables:
                group = r"((?:[0-9.]+\s*)?\{v\d+\}(?:\s*[°℃C])?)"
                pattern = pattern.replace(re.escape(token), group)
            match = re.fullmatch(pattern, compact)
            if match:
                replacements = dict(zip(variables, match.groups(), strict=True))
                self.hits[src] += 1
                self.normalised += 1
                return VARIABLES.sub(lambda m, fields=replacements: fields[m[0]], dst)
        # Keep any unrecognised fragment intact and count it explicitly.
        self.unmatched += 1
        return text

    def answer(self, body):
        assert body["model"] == MODEL and not body.get("stream")
        prompt = body["messages"][-1]["content"]
        self.requests += 1
        if MARKER in prompt:
            rows = json.loads(prompt.rsplit(MARKER, 1)[1])
            output = json.dumps(
                [{"id": r["id"], "output": self.translate(r["input"])} for r in rows],
                ensure_ascii=False,
            )
        else:
            output = self.translate(prompt.split("\n\n")[-1])
        return {
            "model": MODEL,
            "created_at": "2026-01-01T00:00:00Z",
            "message": {"role": "assistant", "content": output},
            "done_reason": "stop",
            "done": True,
            "prompt_eval_count": 23,
            "eval_count": 13,
        }

    def summary(self):
        return {
            "requests": self.requests,
            "health_checks": self.health,
            "matched_exact": self.exact,
            "matched_normalised": self.normalised,
            "unique_matches": len(self.hits),
            "reference_items": len(self.mapping),
            "unchanged_other": self.unmatched,
            "errors": self.errors,
            "disconnected": self.disconnected,
        }


class Local(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        f = self.server.fixture
        try:
            assert self.path == "/api/chat"
            assert not self.headers.get("Authorization") and not self.headers.get(
                "api-key"
            )
            count = int(self.headers["Content-Length"])
            assert 0 < count <= 1024 * 1024
            val = json.loads(self.rfile.read(count))
            with f.lock:
                result = f.answer(val)
            buf = json.dumps(result, ensure_ascii=False).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(buf)))
            self.end_headers()
            self.wfile.write(buf)
        except (BrokenPipeError, ConnectionResetError):
            with f.lock:
                f.disconnected += 1
        except (AssertionError, IndexError, KeyError, OSError, TypeError, ValueError):
            with f.lock:
                f.errors += 1
            self.send_error(400)


def run(path):
    f = Fixed(json.loads(path.read_bytes()))
    with ThreadingHTTPServer(("127.0.0.1", 0), Local) as server:
        server.fixture = f
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        print(json.dumps({"port": server.server_port}), flush=True)
        try:
            for line in sys.stdin:
                assert line.strip() == "stats"
                with f.lock:
                    print(json.dumps(f.summary()), flush=True)
        finally:
            server.shutdown()
            thread.join(timeout=10)


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def memory(proc):
    base = Path("/proc") / str(proc.pid)
    data = (base / "smaps_rollup").read_bytes()
    fields = {
        k: int(v) * 1024
        for k, v in re.findall(rb"^(Rss|Pss):\s+(\d+) kB", data, re.MULTILINE)
    }
    status = (base / "status").read_bytes()
    hwm = re.search(rb"^VmHWM:\s+(\d+) kB", status, re.MULTILINE)
    if not hwm or len(fields) != 2:
        raise ProcessLookupError
    return {
        "rss": fields[b"Rss"],
        "pss": fields[b"Pss"],
        "hwm": int(hwm[1]) * 1024,
    }


def role(argv):
    if "worker" in argv or "pdf2zh_next.desktop.worker" in argv:
        return "worker"
    if "preview" in argv or "pdf2zh_next.desktop.preview" in argv:
        return "preview"
    return "other"


class Families:
    def __init__(self, root, procfs=Path("/proc")):
        self.procfs = procfs
        self.root = root
        self.threads = (procfs / f"{root}/task/{root}/children").is_file()
        self.ambient = set()
        self.expiry = 0.0

    def children(self):
        if self.threads:
            try:
                return self._threads()
            except (PermissionError, NotImplementedError):
                self.threads = False
        return self._scan()

    def _threads(self):
        # children belongs to each thread separately, not the thread group.
        found = {}
        todo = [self.root]
        while todo:
            parent = todo.pop()
            for task in (self.procfs / str(parent) / "task").iterdir():
                try:
                    children = (task / "children").read_bytes().split()
                except FileNotFoundError:
                    if task.exists():
                        raise NotImplementedError from None
                    continue
                for value in children:
                    pid = int(value)
                    if pid not in found and pid != self.root:
                        found[pid] = parent
                        todo.append(pid)
        return found

    def _scan(self):
        # Kernels lacking CONFIG_CHECKPOINT_RESTORE and some container
        # filesystems do not supply /task/*/children. Avoid rereading every
        # unrelated process for every sample. Drop dead PID entries and
        # clear the whole exclusion cache once per second for PID reuse.
        live = {int(name) for name in os.listdir(self.procfs) if name.isdigit()}
        now = time.monotonic()
        if now >= self.expiry:
            self.ambient.clear()
            self.expiry = now + 1.0
        self.ambient.intersection_update(live)
        parents = {}
        scanned = set()
        for pid in live - self.ambient - {self.root}:
            try:
                data = (self.procfs / str(pid) / "stat").read_bytes()
            except (FileNotFoundError, ProcessLookupError):
                continue
            # comm may itself contain whitespace and closing parentheses.
            fields = data.rpartition(b") ")[2].split()
            if len(fields) < 2 or not fields[1].isdigit():
                raise ProcessLookupError
            parent = int(fields[1])
            parents.setdefault(parent, []).append(pid)
            scanned.add(pid)
        found = {}
        todo = [self.root]
        while todo:
            parent = todo.pop()
            for pid in parents.get(parent, ()):
                if pid not in found:
                    found[pid] = parent
                    todo.append(pid)
        self.ambient.update(scanned - found.keys())
        return found


class Sampler:
    def __init__(self, root, out, started):
        from psutil import Process

        self.root = Process(root)
        self.family = Families(root)
        self.started = started
        self.file = out / "samples.csv"
        self.identifiers = {self.root: "controller"}
        self.processes = {}
        self.peaks = {"rss": {"bytes": 0}, "pss": {"bytes": 0}}
        self.count = self.skipped = 0
        self._phase = "startup"
        self.wake = threading.Event()
        self.done = threading.Event()
        self.thread = threading.Thread(target=self.monitor, daemon=True)
        self.error = None
        self.max_gap_ms = 0
        self.thread.start()

    @property
    def phase(self):
        return self._phase

    @phase.setter
    def phase(self, value):
        if self._phase != value:
            self._phase = value
            self.wake.set()

    def snapshot(self, writer):
        from psutil import NoSuchProcess, Process

        phase = self.phase
        now = time.monotonic()
        data = {}
        try:
            procs = [self.root]
            for pid, expected in self.family.children().items():
                child = Process(pid)
                if child.ppid() != expected:
                    raise ProcessLookupError
                procs.append(child)
            for proc in procs:
                label = self.identifiers.get(proc)
                if not label:
                    # Linux fork() preserves argv. BabelDOC's font and save
                    # subprocesses share their worker's command line.
                    kind = (
                        role(proc.cmdline())
                        if proc.ppid() == self.root.pid
                        else "helper"
                    )
                    label = f"{kind}_{len(self.identifiers)}"
                    self.identifiers[proc] = label
                data[label] = memory(proc)
        except (NoSuchProcess, ProcessLookupError, FileNotFoundError):
            self.skipped += 1
            return
        elapsed = round(now - self.started, 6)
        span = round((time.monotonic() - now) * 1000, 3)
        self.count += 1
        self.max_gap_ms = max(self.max_gap_ms, round((now - self.last) * 1000, 3))
        self.last = now
        for label, value in data.items():
            peaks = self.processes.setdefault(
                label,
                {"rss": 0, "pss": 0, "hwm": 0, "samples": 0, "first_phase": phase},
            )
            peaks["samples"] += 1
            for key in value:
                peaks[key] = max(peaks[key], value[key])
            writer.writerow([self.count, elapsed, span, phase, label, *value.values()])
        for key in self.peaks:
            total = sum(row[key] for row in data.values())
            if total > self.peaks[key]["bytes"]:
                self.peaks[key] = {
                    "bytes": total,
                    "phase": phase,
                    "sample": self.count,
                    "elapsed_s": elapsed,
                    "scan_ms": span,
                    "components": {k: v[key] for k, v in data.items()},
                }

    def monitor(self):
        try:
            self.last = self.started
            with self.file.open("x", encoding="utf-8", newline="") as log:
                writer = csv.writer(log)
                writer.writerow(
                    [
                        "sample",
                        "elapsed_s",
                        "scan_ms",
                        "phase",
                        "role",
                        "rss",
                        "pss",
                        "hwm",
                    ]
                )
                while not self.done.is_set():
                    self.wake.clear()
                    begin = time.monotonic()
                    self.snapshot(writer)
                    period = (
                        0.025
                        if self.phase in {"upload", "source_preview", "output_preview"}
                        else 0.04
                    )
                    # An overloaded procfs can take longer than the target
                    # interval. Leave time for the actual document worker.
                    cost = time.monotonic() - begin
                    rest = min(0.5, cost) if self.phase == "translation" else 0.002
                    if self.phase == "finishing":
                        rest = 1.5
                    self.wake.wait(max(rest, period - cost))
        except Exception as error:  # noqa: BLE001 - propagate sampler errors to main
            self.error = error

    def stop(self):
        self.done.set()
        self.wake.set()
        self.thread.join(20)
        assert not self.thread.is_alive()
        if self.error:
            raise self.error

    def results(self):
        workers = [k for k in self.processes if k.startswith("worker_")]
        assert workers, self.processes
        return {
            "processes": self.processes,
            "observed_tree_peak": self.peaks,
            "complete_samples": self.count,
            "descendant_discovery": "thread_children"
            if self.family.threads
            else "cached_procfs",
            "skipped_exiting_samples": self.skipped,
            "max_gap_ms": self.max_gap_ms,
        }


def read_line(child, timeout=180):
    with selectors.DefaultSelector() as ready:
        ready.register(child.stdout, selectors.EVENT_READ)
        if not ready.select(timeout):
            raise TimeoutError("No private pipe response")
    data = child.stdout.readline()
    if not data:
        raise RuntimeError("Child closed private pipe")
    return json.loads(data)


@contextlib.contextmanager
def launch(cmd, home, env):
    process = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        cwd=home,
        env=env,
        text=True,
        encoding="utf-8",
    )
    try:
        yield process
    finally:
        process.stdin.close()
        try:
            process.wait(45)
        except subprocess.TimeoutExpired:
            import psutil

            root = psutil.Process(process.pid)
            for child in reversed(root.children(recursive=True)):
                with contextlib.suppress(psutil.NoSuchProcess):
                    child.kill()
            process.kill()
            process.wait()
            raise
        finally:
            process.stdout.close()
        assert process.returncode == 0, process.returncode


class Desktop:
    def __init__(self, child, home):
        self.token = secrets.token_hex(32)
        self.downloads = home / "downloads"
        boot = {"token": self.token, "downloads": str(self.downloads)}
        child.stdin.write(json.dumps(boot) + "\n")
        child.stdin.flush()
        reply = read_line(child)
        assert reply["pid"] == child.pid
        self.port = reply["port"]

    def call(
        self, route, *, method="GET", payload=None, key=None, file=None, save=None
    ):
        headers = {"Authorization": "Bearer " + self.token}
        if key:
            headers["Idempotency-Key"] = key
        with contextlib.closing(
            http.client.HTTPConnection("127.0.0.1", self.port, timeout=240)
        ) as conn:
            if file:
                self.upload(conn, file, headers)
            else:
                headers["Content-Type"] = "application/json"
                body = json.dumps(payload).encode() if payload is not None else None
                conn.request(method, "/api/" + route, body, headers)
            response = conn.getresponse()
            if response.status != 200:
                raise AssertionError((method, route.split("/")[0], response.status))
            if save:
                with save.open("xb") as stream:
                    shutil.copyfileobj(response, stream, 128 * 1024)
                return
            if response.getheader("X-Page-Count"):
                assert response.getheader("X-Page-Count") == "1"
                assert response.getheader("X-Page-Index") == "1"
                data = response.read()
                assert data.startswith(b"\x89PNG\r\n\x1a\n")
                return {
                    "sha256": hashlib.sha256(data).hexdigest(),
                    "width": int.from_bytes(data[16:20]),
                    "height": int.from_bytes(data[20:24]),
                }
            return json.load(response)

    @staticmethod
    def upload(conn, file, headers):
        boundary = secrets.token_hex(16)
        prefix = (
            f'--{boundary}\r\nContent-Disposition: form-data; name="file"; '
            'filename="averaging.pdf"\r\nContent-Type: application/pdf\r\n\r\n'
        ).encode()
        suffix = (
            f'\r\n--{boundary}\r\nContent-Disposition: form-data; name="source_path"\r\n\r\n'
            f"{file}\r\n--{boundary}--\r\n"
        ).encode()
        conn.putrequest("POST", "/api/files")
        conn.putheader("Authorization", headers["Authorization"])
        conn.putheader("Content-Type", "multipart/form-data; boundary=" + boundary)
        conn.putheader(
            "Content-Length", str(len(prefix) + file.stat().st_size + len(suffix))
        )
        conn.endheaders(prefix)
        with file.open("rb") as stream:
            while buf := stream.read(128 * 1024):
                conn.send(buf)
        conn.send(suffix)


def exercise(child, watch, home, dest, base_url, timeout):
    client = Desktop(child, home)
    call = client.call
    result = {"after_handshake": memory(watch.root)}
    assert call("health")["control_ready"]
    watch.phase = "asset_check"
    deadline = time.monotonic() + timeout
    while (assets := call("assets/status"))["state"] != "ready":
        assert assets["state"] == "verifying", assets["state"]
        if time.monotonic() > deadline:
            raise TimeoutError("Local offline asset verification")
        time.sleep(0.2)
    result["ready"] = memory(watch.root)
    watch.phase = "settings"
    active = call(
        "settings",
        method="PUT",
        payload={
            "service": "Ollama",
            "model": MODEL,
            "base_url": base_url,
            "qps": 2,
            "pool_max_workers": 4,
            "resource_tier": "eco",
            "save_mode": "custom",
        },
    )
    assert active["effective_policy"] == POLICY
    assert active["service"] == "Ollama" and active["base_url"] == base_url
    assert active["model"] == MODEL and not active.get("api_key_set")
    watch.phase = "upload"
    src = home / "averaging.pdf"
    file = call("files", file=src)
    assert file["sha256"] == sha(src) and file["size_bytes"] == src.stat().st_size
    assert file["page_count"] == 1 and file["filename"] == src.name
    watch.phase = "source_preview"
    ident = quote(file["file_id"], safe="")
    result["source_preview"] = call(f"files/{ident}/preview?page=1&width=768")
    watch.phase = "translation"
    started = time.monotonic()
    task = call(
        "tasks",
        method="POST",
        key=secrets.token_hex(16),
        payload={"file_id": file["file_id"], **OPTIONS},
    )
    path = "tasks/" + quote(task["id"], safe="")
    cfg = call(path + "/configuration")
    assert cfg["resource_policy"] == POLICY
    snap = cfg["settings_snapshot"]
    tr, pdf = snap["translation"], snap["pdf"]
    engine = snap["translate_engine_settings"]
    assert engine["translate_engine_type"] == "Ollama"
    assert engine["ollama_host"] == base_url and engine["ollama_model"] == MODEL
    assert tr["ignore_cache"] and tr["no_auto_extract_glossary"]
    assert tr["pool_max_workers"] == 4 and tr["qps"] == 2
    assert pdf["translate_table_text"]
    for key in ("lang_in", "lang_out"):
        assert tr[key] == OPTIONS[key]
    for key in ("no_dual", "no_mono", "watermark_output_mode", "pages"):
        assert pdf[key] == OPTIONS[key], key
    while task["status"] not in {"done", "failed", "cancelled"}:
        if time.monotonic() > started + timeout:
            call(path + "/cancel", method="POST")
            raise TimeoutError("Task completion")
        time.sleep(0.2)
        task = call(path)
        if (task.get("progress") or 0) >= 99:
            watch.phase = "finishing"
    result["submit_to_done_s"] = round(time.monotonic() - started, 3)
    assert task["status"] == "done", (task["status"], task.get("error"))
    assert not task.get("export_error") and len(task["saved_paths"]) == 2
    assert set(task["outputs"]) == {"mono", "dual"}
    assert not task.get("layout_cache_hits")
    watch.phase = "after_task"
    result["after_task"] = memory(watch.root)
    result["outputs"] = {}
    for kind in ("mono", "dual"):
        watch.phase = "output_preview"
        preview = call(path + "/preview?page=1&width=768&kind=" + kind)
        assert preview["sha256"] != result["source_preview"]["sha256"]
        watch.phase = "download"
        download = dest / f"{kind}.pdf"
        call(path + "/download?kind=" + kind, save=download)
        info = task["output_identities"][kind]
        assert download.stat().st_size == info["size_bytes"]
        assert sha(download) == info["sha256"]
        result["outputs"][kind] = {
            "bytes": info["size_bytes"],
            "sha256": info["sha256"],
            "preview": preview,
        }
    saved = [Path(p).resolve(strict=True) for p in task["saved_paths"]]
    assert all(p.is_relative_to(client.downloads) for p in saved)
    assert sorted(sha(p) for p in saved) == sorted(
        item["sha256"] for item in result["outputs"].values()
    )
    assert call("history?limit=1")["history"][0]["id"] == task["id"]
    watch.phase = "idle"
    time.sleep(0.3)
    assert not watch.root.children(recursive=True), "Unexpected resident helper"
    result["after_download"] = memory(watch.root)
    result["checked"] = {
        "uploaded_bytes": True,
        "effective_policy": True,
        "frozen_options": True,
        "saved_and_downloaded_sha256": True,
        "history": True,
        "no_resident_children": True,
    }
    return result


def prepare(args, home, manifest):
    src = args.assets_home / ".cache/babeldoc"
    for row in manifest:
        item = Path(row["path"])
        assert not item.is_absolute() and ".." not in item.parts
        source = (src / item).resolve(strict=True)
        assert source.is_relative_to(src.resolve())
        assert source.stat().st_size == row["bytes"]
        dest = home / ".cache/babeldoc" / item
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, dest)
    shutil.copyfile(args.pdf, home / "averaging.pdf")
    for folder in ("downloads", "legacy", ".config/pdf2zh", "tmp"):
        (home / folder).mkdir(parents=True)
    # 800c09e does not expose ignore_cache through the HTTP settings form.
    (home / ".config/pdf2zh/config.v3.toml").write_text(
        "ollama=true\n[translation]\nignore_cache=true\nmin_text_length=5\n"
        "[pdf]\ntranslate_table_text=true\n",
        encoding="utf-8",
    )


def environment(args, home, kind):
    # Explicit whitelist. No user tokens, secrets, or remote proxies.
    env = {
        "HOME": str(home),
        "USERPROFILE": str(home),
        "TMPDIR": str(home / "tmp"),
        "PDF2ZH_HOME": str(home),
        "PDF2ZH_LEGACY_ROOT": str(home / "legacy"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "LANG": "C.UTF-8",
        "PATH": os.defpath,
        "PYTHONNOUSERSITE": "1",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONUTF8": "1",
        "NO_PROXY": "127.0.0.1,localhost",
        "HTTP_PROXY": "http://127.0.0.1:1",
        "HTTPS_PROXY": "http://127.0.0.1:1",
        "OMP_NUM_THREADS": "2",
        "OPENBLAS_NUM_THREADS": "2",
    }
    if kind == "python":
        env["PYTHONPATH"] = os.pathsep.join(
            str(args.legacy_root / name) for name in ("source", "site")
        )
    elif kind == "rust" and args.ort:
        env["PDF2ZH_ORT_DYLIB"] = str(args.ort.resolve(strict=True))
    return env


def measure(args, kind, manifest):
    dest = args.out / kind
    dest.mkdir()
    with tempfile.TemporaryDirectory(prefix="desktop-flow-", dir=args.out) as tmp:
        home = Path(tmp)
        prepare(args, home, manifest)
        cmd = (
            [sys.executable, "-B", "-u", "-m", "pdf2zh_next.desktop.server"]
            if kind == "python"
            else [args.bin, "serve"]
        )
        with launch(
            [sys.executable, "-I", "-S", "-u", Path(__file__).resolve(), "--fixture"],
            dest,
            environment(args, home, "fixture"),
        ) as fixture:
            port = read_line(fixture)["port"]
            started = time.monotonic()
            with launch(cmd, home, environment(args, home, kind)) as child:
                sampler = Sampler(child.pid, dest, started)
                try:
                    result = exercise(
                        child,
                        sampler,
                        home,
                        dest,
                        f"http://127.0.0.1:{port}",
                        args.timeout,
                    )
                finally:
                    sampler.phase = "shutdown"
                    try:
                        child.stdin.close()
                        child.wait(45)
                    finally:
                        sampler.stop()
                result.update(sampler.results())
            result["startup_through_exit_s"] = round(time.monotonic() - started, 3)
            fixture.stdin.write("stats\n")
            fixture.stdin.flush()
            stats = read_line(fixture)
            assert stats["unique_matches"] == stats["reference_items"], stats
            assert not stats["errors"] and not stats["disconnected"], stats
            result["fixture"] = stats
    return result


def validate(args, results):
    # Import after both services exit. Do not let driver library mappings
    # dilute the older controller's or preview worker's PSS.
    import pymupdf

    with pymupdf.open(args.pdf) as original:
        assert original.page_count == 1
        source = original[0]
        assert "Reducing noise by averaging" in source.get_text()
        for kind in ("python", "rust"):
            for output, details in results[kind]["outputs"].items():
                with pymupdf.open(args.out / kind / f"{output}.pdf") as doc:
                    assert doc.page_count == 1 and not doc.is_repaired
                    page = doc[0]
                    bounds = page.rect
                    assert abs(bounds.height - source.rect.height) < 2
                    if output == "dual":
                        assert abs(bounds.width - 2 * source.rect.width) < 2
                        bounds.x0 = bounds.width / 2
                    else:
                        assert abs(bounds.width - source.rect.width) < 2
                    text = re.sub(r"\s+", "", page.get_text(clip=bounds))
                    count = len(re.findall(r"[\u3400-\u9fff]", text))
                    assert count >= 80, (kind, output, count)
                    assert not re.search(r"\{v\d+\}|</?s\d+>|</?style[ >]", text)
                    assert "噪声" in text and "标准误" in text
                    details.update(
                        pages=doc.page_count, translated_chinese_characters=count
                    )


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("bin", "legacy-root", "assets-home", "pdf", "out"):
        cli.add_argument("--" + name, required=True, type=Path)
    cli.add_argument("--ort", type=Path)
    cli.add_argument("--timeout", default=1800, type=int)
    cli.add_argument("--rust-first", action="store_true")
    args = cli.parse_args()
    if not sys.platform.startswith("linux"):
        cli.error("Linux /proc required")
    import psutil

    memory(psutil.Process())
    os.umask(0o077)
    for name in ("bin", "legacy_root", "assets_home", "pdf"):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=False)
    manifest_path = args.legacy_root / "source/pdf2zh_next/desktop/assets.lock.json"
    manifest = json.loads(manifest_path.read_bytes())
    baseline = json.loads((args.legacy_root / "baseline-patches.json").read_bytes())
    assert len(manifest) == 182 and baseline["babeldoc"] == "0.6.2"
    order = ["rust", "python"] if args.rust_first else ["python", "rust"]
    results = {
        "method": {
            "baseline": BASE,
            "babeldoc": baseline["babeldoc"],
            "patch_count": len(baseline["patches"]),
            "python": sys.version.split()[0],
            "psutil": psutil.__version__,
            "platform": os.uname().machine + " Linux",
            "order": order,
            "unit": "bytes",
            "memory_source": "/proc/PID/smaps_rollup RSS and PSS, /proc/PID/status VmHWM",
            "minimum_target_ms": {"normal": 40, "previews_and_upload": 25},
            "sampler_rest": "translation up to 0.5 s per scan, after 99% rest 1.5 s",
            "scope": "serve controller and descendants only",
            "provider": "loopback Ollama fixed translation, no provider credentials",
            "reference_sha256": sha(CORPUS),
            "rust_binary_sha256": sha(args.bin),
            "input_sha256": sha(args.pdf),
            "input_bytes": args.pdf.stat().st_size,
            "assets": len(manifest),
            "assets_manifest_sha256": sha(manifest_path),
            "ignore_cache": True,
            "translate_table_text": True,
            "policy": POLICY,
            "options": OPTIONS,
        },
    }
    for kind in order:
        print(f"{kind}: measuring", flush=True)
        results[kind] = measure(args, kind, manifest)
        with (args.out / kind / "measurement.json").open("x", encoding="utf-8") as f:
            json.dump(results[kind], f, indent=2)
            f.write("\n")
        print(
            kind,
            results[kind]["observed_tree_peak"],
            results[kind]["fixture"],
            flush=True,
        )
    validate(args, results)
    results["peak_reduction_percent"] = {
        name: round(
            100
            * (
                1
                - results["rust"]["observed_tree_peak"][name]["bytes"]
                / results["python"]["observed_tree_peak"][name]["bytes"]
            ),
            2,
        )
        for name in ("rss", "pss")
    }
    with (args.out / "result.json").open("x", encoding="utf-8") as f:
        json.dump(results, f, indent=2)
        f.write("\n")
    print("validated", results["peak_reduction_percent"], flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Assertions must be enabled")
    if sys.argv[1:] == ["--fixture"]:
        run(CORPUS)
    else:
        main()
