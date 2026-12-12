"""Bounded local model-call history. No request bodies, URLs or credentials."""
import logging
import sqlite3
import threading
import time
from contextlib import closing, contextmanager, suppress
from contextvars import ContextVar

_in_flight = ContextVar("desktop_model_call", default=None)
_emit = None
LIMIT = 2000
logger = logging.getLogger(__name__)


def set_worker_sink(sink):
    global _emit
    _emit = sink


def report_usage(input_tokens, output_tokens):
    current = _in_flight.get()
    if current is not None:
        current.update(input_tokens=count(input_tokens), output_tokens=count(output_tokens))


def record_completion_usage(response):
    usage = getattr(response, "usage", None)
    report_usage(getattr(usage, "prompt_tokens", None), getattr(usage, "completion_tokens", None))


def count(value):
    return value if type(value) is int and 0 <= value <= 2**53 - 1 else None


def error_code(exc):
    status = getattr(exc, "status_code", None) or getattr(getattr(exc, "response", None), "status_code", None)
    if type(status) is int and 100 <= status <= 599:
        return f"http_{status}"
    name = type(exc).__name__.lower()
    if "timeout" in name:
        return "timeout"
    if "connect" in name or "network" in name:
        return "network"
    return "engine"


@contextmanager
def translation_call(translator, text):
    if _emit is None or text is None:
        yield
        return
    started = time.perf_counter()
    event = {"type": "model_call", "kind": getattr(translator, "desktop_call_kind", "translation"), "model": getattr(translator, "model", "") or "",
             "started": time.time(), "status": "ok"}
    token = _in_flight.set(event)
    try:
        yield
    except Exception as exc:
        event.update(status="error", code=error_code(exc))
        raise
    finally:
        _in_flight.reset(token)
        event["duration"] = round((time.perf_counter() - started) * 1000)
        with suppress(OSError, ValueError):
            _emit(event)


class CallHistory:
    def __init__(self, home):
        self.path = home / "config" / "model-calls.sqlite3"
        self.lock = threading.Lock()
        self.db = None

    def connection(self):
        if self.db is None:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            db = sqlite3.connect(self.path, check_same_thread=False)
            try:
                db.execute("""CREATE TABLE IF NOT EXISTS calls (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, started REAL NOT NULL, kind TEXT NOT NULL,
                    channel TEXT NOT NULL, model TEXT NOT NULL, task_id TEXT NOT NULL, filename TEXT NOT NULL,
                    status TEXT NOT NULL, code TEXT NOT NULL, duration INTEGER NOT NULL,
                    input_tokens INTEGER, output_tokens INTEGER)""")
                db.execute("CREATE INDEX IF NOT EXISTS calls_by_task ON calls (task_id, id)")
                db.commit()
            except Exception:
                db.close()
                raise
            self.db = db
        return self.db

    def append(self, kind, channel, model, event, task_id="", filename=""):
        # Only a fixed schema crosses the worker/process boundary.
        code = str(event.get("code", ""))
        if code not in {"", "timeout", "network", "engine", "invalid_response", "cancelled"}:
            code = code if len(code) == 8 and code.startswith("http_") and code[5:].isdigit() else "engine"
        row = (float(event["started"]), kind, channel[:80], str(model)[:256], task_id, filename,
               event["status"], code, count(event["duration"]) or 0, count(event.get("input_tokens")),
               count(event.get("output_tokens")))
        try:
            with self.lock:
                db = self.connection()
                with db:
                    cursor = db.execute("INSERT INTO calls VALUES(NULL,?,?,?,?,?,?,?,?,?,?,?)", row)
                    db.execute("DELETE FROM calls WHERE id <= ?", (cursor.lastrowid - LIMIT,))
        except (OSError, sqlite3.Error):
            logger.warning("无法写入本机模型调用记录")

    def page(self, task_id="", before=0, limit=100, failures=False):
        clauses, params = [], []
        if task_id:
            clauses.append("task_id=?")
            params.append(task_id)
        if before:
            clauses.append("id<?")
            params.append(before)
        if failures:
            clauses.append("status='error'")
        where = " WHERE " + " AND ".join(clauses) if clauses else ""
        with self.lock:
            with closing(self.connection().execute("SELECT * FROM calls" + where + " ORDER BY id DESC LIMIT ?",
                                                  [*params, limit + 1])) as cursor:
                names = [col[0] for col in cursor.description]
                rows = [dict(zip(names, row)) for row in cursor]
        return {"rows": rows[:limit], "next": rows[limit-1]["id"] if len(rows)>limit else None}

    def by_document(self, identities, document="", before=0, limit=100, failures=False):
        """Group the full bounded log before paging. Never mix unrelated same-name files."""
        entries = self.page(limit=LIMIT, failures=failures)["rows"]
        groups = {}
        rows = []
        for row in entries:
            task = row["task_id"]
            key = (identities.get(task) or task) if task else "probes"
            if document:
                if key == document and (not before or row["id"] < before):
                    rows.append(row)
                continue
            item = groups.setdefault(key, {
                "id": key, "filename": row["filename"] if task else "渠道测试与模型探测",
                "started": row["started"], "channel": row["channel"],
                "count": 0, "failures": 0, "tasks": set(),
            })
            item["count"] += 1
            item["failures"] += int(row["status"] == "error")
            if task:
                item["tasks"].add(task)
        if document:
            return {"rows": rows[:limit], "next": rows[limit-1]["id"] if len(rows)>limit else None}
        for group in groups.values():
            group["tasks"] = len(group["tasks"])
        return {"rows": [], "groups": list(groups.values()), "next": None}

    def close(self):
        with self.lock:
            if self.db is not None:
                self.db.close()
                self.db = None
