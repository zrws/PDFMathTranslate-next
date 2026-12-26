"""Compatibility translator. I/O, provider caches and rate limits live in Rust."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import threading
import time
import weakref
from concurrent.futures import Future
from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import suppress
from types import SimpleNamespace

from ._protocol import MAX_FRAME, encoded, native_settings
from .high_level import (
    IPCError,
    SubprocessCrashError,
    SubprocessError,
    TranslationError,
    _native_environment,
    _program,
)

_STARTUP_TIMEOUT = 60
_SHUTDOWN_TIMEOUT = 6


def _stop(process, write):
    # Let a healthy writer finish and send EOF so Rust can reap any local
    # model processes. Never wait forever on a stuck buffered pipe's lock.
    deadline = time.monotonic() + _SHUTDOWN_TIMEOUT
    if write.acquire(timeout=_SHUTDOWN_TIMEOUT):
        try:
            with suppress(OSError, ValueError):
                process.stdin.close()
        finally:
            write.release()
    else:
        with suppress(ProcessLookupError):
            process.kill()
    try:
        process.wait(timeout=max(0, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        with suppress(ProcessLookupError):
            process.kill()
        process.wait()
    with suppress(OSError, ValueError):
        process.stdin.close()
    process.stdout.close()


def _frame(stream):
    line = stream.readline(MAX_FRAME + 1)
    if not line:
        raise EOFError
    if len(line) > MAX_FRAME or not line.endswith(b"\n"):
        raise ValueError
    frame = json.loads(line)
    if not isinstance(frame, dict):
        raise TypeError
    return frame


def _deliver(frame, pending, state):
    key = frame["id"]
    if (
        type(key) is not int
        or ("output" in frame) == ("error" in frame)
        or not isinstance(frame.get("output", frame.get("error")), str)
        or not isinstance(frame.get("cache_hit", False), bool)
        or not isinstance(frame.get("coalesced", False), bool)
    ):
        raise ValueError
    usage = frame.get("token_usage", {})
    if not isinstance(usage, dict):
        raise TypeError
    for channel in ("main", "term"):
        counts = usage.get(channel, {})
        if not isinstance(counts, dict) or any(
            type(n) is not int or n < 0 for n in counts.values()
        ):
            raise ValueError
    with state:
        future = pending.pop(key)
    future.set_result(frame)


def _receive(process, pending, state, write, stop, ready, startup):
    # Do not retain the owner: dropping all public translators must close stdin
    # even when the reader is blocked. Drop the credentials in Thread._args
    # immediately after the handshake write, too.
    malformed = False
    try:
        with write:
            process.stdin.write(startup.pop())
            process.stdin.flush()
        hello = _frame(process.stdout)
        if hello.get("type") != "ready":
            ready.set_exception(
                SubprocessError("The Rust text provider rejected these settings.")
            )
            return
        prompt, terms = hello["supports_prompt"], hello["term_supports_prompt"]
        term_text = hello.get("supports_term_text", False)
        features = (prompt, terms, term_text, hello.get("supports_cache_scope", False))
        if not all(isinstance(flag, bool) for flag in features):
            raise TypeError
        ready.set_result(features)
        del hello
        while True:
            # Neither the raw line nor the completed future may be retained
            # while idle. A single response can be up to 16 MiB.
            _deliver(_frame(process.stdout), pending, state)
    except (EOFError, OSError):
        pass
    except (ValueError, KeyError, TypeError, RecursionError):
        malformed = True
    finally:
        if not ready.done():
            ready.set_exception(
                IPCError("Invalid handshake. Check the installed pdf2zh version.")
            )
        with state:
            abandoned = list(pending.values())
            pending.clear()
            pending[None] = None  # reader closed
        for future in abandoned:
            if malformed:
                future.set_exception(IPCError("Invalid Rust text provider response."))
            else:
                future.set_exception(
                    SubprocessCrashError(
                        "The Rust text provider stopped.", process.poll()
                    )
                )
        process.stdout.close()
        stop()


class _Connection:
    """One private pipe pair shared between the body and terminology translators."""

    def __init__(self, settings):
        request = encoded(
            {"settings": native_settings(settings), "cancel_on_eof": True}
        )
        try:
            self._child = subprocess.Popen(
                [_program(), "provider-json"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                env=_native_environment(),
            )
        except OSError as exc:
            raise SubprocessError("Unable to launch the Rust text provider.") from exc
        self._state = threading.Lock()
        self._write = threading.Lock()
        self._stop = weakref.finalize(self, _stop, self._child, self._write)
        self._pending = {}
        self._id = 0
        self._capacity = threading.BoundedSemaphore(32)
        ready = Future()
        self._reader = threading.Thread(
            target=_receive,
            args=(
                self._child,
                self._pending,
                self._state,
                self._write,
                self._stop,
                ready,
                [request],
            ),
            daemon=True,
        )
        try:
            self._reader.start()
            self.prompt, self.terms, self.term_text, self.cache_scope = ready.result(
                timeout=_STARTUP_TIMEOUT
            )
        except FutureTimeout:
            self.close()
            raise IPCError("Timed out starting the Rust text provider.") from None
        except BaseException:
            self._stop()
            if self._reader.ident is not None:
                self._reader.join(timeout=_SHUTDOWN_TIMEOUT + 1)
            raise

    def request(self, kind, text, ignore, as_json, scope=None):
        if len(text) >= MAX_FRAME:
            raise ValueError("The native request exceeds 16 MiB")
        with self._capacity:
            with self._write:
                if not self._stop.alive:
                    raise SubprocessError("The Rust text provider has closed.")
                self._id += 1
                key = self._id
                data = encoded(
                    {
                        "id": key,
                        "kind": kind,
                        "text": text,
                        "ignore_cache": bool(ignore),
                        "json_mode": bool(as_json),
                        **({"cache_scope": scope} if scope else {}),
                    }
                )
                future = Future()
                with self._state:
                    if None in self._pending or not self._stop.alive:
                        raise SubprocessError("The Rust text provider has closed.")
                    self._pending[key] = future
                try:
                    self._child.stdin.write(data)
                    self._child.stdin.flush()
                    del data
                except (OSError, ValueError) as exc:
                    with self._state:
                        self._pending.pop(key, None)
                    raise IPCError("Cannot write to the Rust text provider.") from exc
            return future.result()

    def close(self):
        self._stop()
        self._reader.join(timeout=_SHUTDOWN_TIMEOUT + 1)


class NativeTranslator:
    """Synchronous Python translation API backed by a reusable Rust client."""

    def __init__(self, settings, *, _connection=None, _terms=False):
        self._connection = _connection or _Connection(settings)
        self._terms = _terms
        self._lock = threading.Lock()
        engine = settings.translate_engine_settings
        if _terms:
            engine = settings.term_extraction_engine_settings or engine
        self.lang_in = settings.translation.lang_in
        self.lang_out = settings.translation.lang_out
        self.name = engine.translate_engine_type
        self.model = next(
            (v for k, v in engine.model_dump().items() if k.endswith("_model") and v),
            self.name,
        )
        self.ignore_cache = settings.translation.ignore_cache
        self._impact = {}
        self._scope = None
        self.translate_call_count = 0
        self.translate_cache_call_count = 0
        self.translate_coalesced_call_count = 0
        self.token_count = SimpleNamespace(value=0)
        self.prompt_token_count = SimpleNamespace(value=0)
        self.completion_token_count = SimpleNamespace(value=0)
        self.cache_hit_prompt_token_count = SimpleNamespace(value=0)

    def __str__(self):
        return f"{self.name} {self.lang_in} {self.lang_out} {getattr(self, 'model', self.name)}"

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        self._connection.close()

    def add_cache_impact_parameters(self, k: str, v):
        """Partition Rust cache hits without changing model input or exposing parameters."""
        if not self._connection.cache_scope:
            raise SubprocessError(
                "Update the Rust pdf2zh executable to add cache parameters."
            )
        if not isinstance(k, str):
            raise TypeError("Expected a cache parameter name")
        with self._lock:
            params = {**self._impact, k: v}
            data = json.dumps(params, sort_keys=True).encode("ascii")
            self._scope = hashlib.sha256(data).hexdigest()
            self._impact = params

    def _call(self, kind, text, ignore_cache, params):
        if kind != "text":
            if not (self._connection.terms if self._terms else self._connection.prompt):
                raise NotImplementedError("This channel requires plain text")
            if (
                text is None
            ):  # BabelDOC's capability probe must not incur a billable call.
                return None
        if not isinstance(text, str):
            raise TypeError("Expected text")
        if self._terms:
            if kind == "text" and not self._connection.term_text:
                raise SubprocessError(
                    "Update the Rust pdf2zh executable to translate plain text "
                    "through the terminology provider."
                )
            kind = "term_text" if kind == "text" else "term"
        with self._lock:
            scope = self._scope
        try:
            reply = self._connection.request(
                kind,
                text,
                ignore_cache or self.ignore_cache,
                (params or {}).get("request_json_mode", False),
                scope,
            )
        except (KeyboardInterrupt, SystemExit):
            self.close()
            raise
        usage = reply.get("token_usage", {}).get("term" if self._terms else "main", {})
        with self._lock:
            self.translate_call_count += 1
            self.translate_cache_call_count += int(reply.get("cache_hit", False))
            self.translate_coalesced_call_count += int(reply.get("coalesced", False))
            for counter, field in (
                (self.token_count, "total"),
                (self.prompt_token_count, "prompt"),
                (self.completion_token_count, "completion"),
                (self.cache_hit_prompt_token_count, "cache_hit_prompt"),
            ):
                counter.value = max(counter.value, usage.get(field, 0))
        if "error" in reply:
            raise TranslationError(reply["error"])
        return reply["output"]

    def translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._call("text", text, ignore_cache, rate_limit_params)

    def llm_translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._call("prompt", text, ignore_cache, rate_limit_params)

    def do_translate(self, text, rate_limit_params=None):
        return self.translate(text, True, rate_limit_params)

    def do_llm_translate(self, text, rate_limit_params=None):
        return self.llm_translate(text, True, rate_limit_params)

    def health_check(self):
        return self.translate("Hello", ignore_cache=True)

    def prompt(self, text):
        """Legacy prompt helper for plugins. Native requests build prompts in Rust."""
        return [
            {
                "role": "user",
                "content": (
                    "You are a professional,authentic machine translation engine.\n\n"
                    ";; Treat next line as plain text input and translate it into "
                    f"{self.lang_out}, output translation ONLY. If translation is "
                    "unnecessary (e.g. proper nouns, codes, {{1}}, etc. ), return "
                    f"the original text. NO explanations. NO notes. Input:\n\n{text}"
                ),
            }
        ]

    def _remove_cot_content(self, content: str) -> str:
        return re.sub(r"^<think>.+?</think>", "", content, count=1, flags=re.DOTALL)

    def get_formular_placeholder(self, placeholder_id):
        return f"{{v{placeholder_id}}}", rf"{{\s*v\s*{placeholder_id}\s*}}"

    def get_rich_text_left_placeholder(self, placeholder_id):
        return (
            f"<style id='{placeholder_id}'>",
            rf"<\s*style\s*id\s*=\s*'\s*{placeholder_id}\s*'\s*>",
        )

    def get_rich_text_right_placeholder(self, placeholder_id):
        return "</style>", r"<\s*/\s*style\s*>"
