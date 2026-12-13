"""Thin process-local bridge. No API keys cross the native queue ABI."""
import ctypes as ct
import threading
from concurrent.futures import Future
from functools import lru_cache

from .native_engine import _load


@lru_cache(maxsize=1)
def core():
    dll = _load()
    if not dll or not hasattr(dll, "jobs_create_v1"):
        return None
    dll.jobs_create_v1.restype = ct.c_void_p
    dll.jobs_op_v1.argtypes = [ct.c_void_p, ct.c_uint32, ct.c_uint64]
    dll.jobs_op_v1.restype = ct.c_uint64
    dll.jobs_free_v1.argtypes = [ct.c_void_p]
    dll.jobs_free_v1.restype = None
    dll.job_transition_v1.argtypes = [ct.c_uint32] * 3
    dll.job_transition_v1.restype = ct.c_uint32
    dll.glossary_restore_v1.argtypes = [
        ct.c_char_p, ct.c_size_t, ct.c_char_p, ct.c_char_p, ct.c_size_t, ct.c_void_p,
    ]
    dll.glossary_restore_v1.restype = ct.c_size_t
    return dll


def transition(action, task, success=False, auto=False):
    status = task["status"]
    cancelled, saving = bool(task.get("cancel_requested")), bool(task.get("saving"))
    dll = core()
    if dll:
        return dll.job_transition_v1(action, {"queued": 1, "running": 2}.get(status, 0),
                                     cancelled | saving << 1 | bool(success) << 2 | bool(auto) << 3)
    if action == 1:
        return int(status == "queued" and not cancelled)
    if action == 2:
        return 2 if status == "queued" else 3 if status == "running" and not saving else 0
    if status != "running":
        return 0
    return 4 if cancelled else 5 if not success else 6 if auto else 7


def restore_csv(record, key, language):
    dll = core()
    lang = language.encode()
    key = key.encode("ascii")
    if len(key) != 64 or len(record) > 16 * 1024 * 1024:
        return None
    buf = ct.create_string_buffer(len(record))
    count = dll.glossary_restore_v1(record, len(record), key, lang, len(lang), buf)
    return buf[:count] if count else None


class NativeQueue:
    def __init__(self):
        self.dll = core()
        self.handle = self.dll.jobs_create_v1()
        self.lock = threading.Lock()
        self.jobs = {}
        self.thread = threading.Thread(target=self.consume, name="rust-queue", daemon=True)
        self.thread.start()

    def submit(self, fn, ident, *args):
        token = int(ident, 16)
        future = Future()
        with self.lock:
            if not self.handle or not self.dll.jobs_op_v1(self.handle, 1, token):
                raise RuntimeError("queue closed or duplicate task")
            self.jobs[token] = (future, fn, ident, args)
        return future

    def consume(self):
        while token := self.dll.jobs_op_v1(self.handle, 2, 0):
            with self.lock:
                job = self.jobs.pop(token, None)
            try:
                if job:
                    future, fn, ident, args = job
                    try:
                        future.set_result(fn(ident, *args))
                    except BaseException as error:
                        future.set_exception(error)
            finally:
                self.dll.jobs_op_v1(self.handle, 3, token)
                job = future = fn = args = None

    def discard(self, ident):
        with self.lock:
            token = int(ident, 16)
            if self.handle and self.dll.jobs_op_v1(self.handle, 4, token):
                self.jobs.pop(token, None)

    def shutdown(self, **_):
        with self.lock:
            if not self.handle:
                return
            self.dll.jobs_op_v1(self.handle, 5, 0)
            self.jobs.clear()
        self.thread.join()
        with self.lock:
            self.dll.jobs_free_v1(self.handle)
            self.handle = None
