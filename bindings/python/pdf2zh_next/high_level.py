"""Python API compatibility over pdf2zh translate-json.

Only settings and bounded JSON events cross the process boundary. Documents,
fonts, neural network sessions and provider clients stay in native code.
"""

from __future__ import annotations

import asyncio
import json
import math
import os
import re
from collections.abc import AsyncGenerator
from contextlib import aclosing, suppress
from dataclasses import dataclass
from pathlib import Path

from _pdf2zh_native_cli import _target

from ._protocol import encoded, native_settings
from .config import SettingsModel

_SHUTDOWN_TIMEOUT = 6
_WRITE_TIMEOUT = 60


def __getattr__(name):
    # Some integrations imported the translator factories through high_level.
    # Loading them here at module import time would create a circular import.
    if name in {"get_translator", "get_term_translator"}:
        from . import translator

        return getattr(translator, name)
    raise AttributeError(name)


class TranslationError(Exception):
    """A translation failed before output publication."""


class BabeldocError(TranslationError):
    """Compatibility name for a document/translation engine failure."""

    def __init__(self, message: str, original_error: str | None = None):
        super().__init__(message)
        self.original_error = original_error

    def __str__(self):
        if self.original_error:
            return f"{super().__str__()} - Original error: {self.original_error}"
        return super().__str__()


class SubprocessError(TranslationError):
    def __init__(self, message: str, traceback_str: str | None = None):
        super().__init__(message)
        self.raw_message = message
        self.traceback_str = traceback_str

    def __str__(self):
        if self.traceback_str:
            return f"{self.raw_message}\nTraceback: {self.traceback_str}"
        return self.raw_message


class IPCError(TranslationError):
    def __init__(self, message: str, details: str | None = None):
        super().__init__(message)
        self.details = details

    def __str__(self):
        if self.details:
            return f"{super().__str__()} - Details: {self.details}"
        return super().__str__()


class SubprocessCrashError(TranslationError):
    def __init__(self, message: str, exit_code: int | None = None):
        super().__init__(message)
        self.exit_code = exit_code

    def __str__(self):
        if self.exit_code is not None:
            return f"{super().__str__()} (exit code: {self.exit_code})"
        return super().__str__()


@dataclass(frozen=True)
class TranslateResult:
    original_pdf_path: Path
    mono_pdf_path: Path | None
    dual_pdf_path: Path | None
    no_watermark_mono_pdf_path: Path | None
    no_watermark_dual_pdf_path: Path | None
    auto_extracted_glossary_path: Path | None
    total_seconds: float
    peak_memory_usage: float | None  # peak resident memory in MiB
    total_valid_character_count: int | None = None
    total_valid_text_token_count: int | None = None

    @classmethod
    def from_event(cls, event):
        files = event["outputs"]
        if not isinstance(files, dict) or not isinstance(event["file"], str):
            raise TypeError

        def path(key):
            value = files.get(key)
            if value is not None and not isinstance(value, str):
                raise ValueError
            return Path(value) if value else None

        rss = event.get("peak_rss_bytes")
        seconds = event["total_seconds"]
        if (
            type(seconds) not in (float, int)
            or not math.isfinite(seconds)
            or seconds < 0
        ):
            raise ValueError
        for field in (
            "peak_rss_bytes",
            "total_valid_character_count",
            "total_valid_text_token_count",
        ):
            count = event.get(field)
            if count is not None and (type(count) is not int or count < 0):
                raise ValueError
        return cls(
            Path(event["file"]),
            path("mono"),
            path("dual"),
            path("mono_no_watermark") or path("mono"),
            path("dual_no_watermark") or path("dual"),
            path("glossary"),
            float(seconds),
            None if rss is None else rss / 2**20,
            event.get("total_valid_character_count"),
            event.get("total_valid_text_token_count"),
        )


def _split_glossary_paths(value: str | None) -> list[str]:
    return [item.strip() for item in re.split("[;,]", value or "") if item.strip()]


def create_native_request(settings: SettingsModel, file: Path | str) -> dict:
    """Prepare the public JSON request. It contains secrets, never log it."""
    path = Path(file).expanduser().absolute()
    if not path.is_file():
        raise FileNotFoundError(path)
    return {
        "file": str(path),
        "settings": native_settings(settings),
        "cancel_on_eof": True,
    }


def create_babeldoc_config(settings: SettingsModel, file: Path | str):
    """Build a real BabelDOC config for users of its low-level Python API.

    Importing the optional package is restricted to this explicit call. The
    desktop, CLI and all three high-level APIs use the Rust layout engine.
    """
    if not isinstance(settings, SettingsModel):
        # Retain the public exception class of the original factory.
        raise ValueError("Expected a SettingsModel")  # noqa: TRY004
    from .legacy_config import make_config

    return make_config(settings, Path(file))


def _program() -> str:
    try:
        return str(_target())
    except (OSError, RuntimeError, ValueError) as exc:
        raise SubprocessError(
            "Set PDF2ZH_NATIVE_EXE to the absolute path of the Rust pdf2zh executable."
        ) from exc


async def _drain(child: asyncio.subprocess.Process) -> None:
    # communicate() stores every byte until EOF. Cancellation can coincide
    # with thousands of progress events, and even a full pipe must be drained.
    while await child.stdout.read(64 * 1024):
        pass
    await child.wait()


async def _close(child: asyncio.subprocess.Process) -> None:
    # The Rust parent's stdin is its cancellation signal. It also owns the
    # worker process tree, which it joins or terminates on cancellation.
    child.stdin.close()
    try:
        with suppress(asyncio.TimeoutError, BrokenPipeError, ConnectionResetError):
            await asyncio.wait_for(_drain(child), timeout=_SHUTDOWN_TIMEOUT)
    finally:
        if child.returncode is None:
            with suppress(ProcessLookupError):
                child.kill()
            await _drain(child)


def _native_environment():
    # Provider credentials are conveyed only via the private stdin pipe.
    return {
        k: v
        for k, v in os.environ.items()
        if not k.upper().startswith("PDF2ZH_")
        or k.upper() in {"PDF2ZH_HOME", "PDF2ZH_ORT_DYLIB"}
    }


async def _stream(request):
    data = encoded(request)
    del request
    try:
        child = await asyncio.create_subprocess_exec(
            _program(),
            "translate-json",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            limit=1024 * 1024,
            env=_native_environment(),
        )
    except OSError as exc:
        raise SubprocessError("Unable to start the Rust pdf2zh executable.") from exc
    try:
        child.stdin.write(data)
        del data
        await asyncio.wait_for(child.stdin.drain(), timeout=_WRITE_TIMEOUT)
        while line := await child.stdout.readline():
            event = json.loads(line)
            del line
            if not isinstance(event, dict) or not isinstance(event.get("type"), str):
                raise TypeError
            kind = event["type"]
            if kind == "finish":
                event["translate_result"] = TranslateResult.from_event(event)
                await _close(child)
                if child.returncode != 0:
                    raise SubprocessCrashError(
                        "Failed to publish the translation.", child.returncode
                    )
                yield event
                return
            if kind == "error":
                if not isinstance(event["error"], str):
                    raise ValueError
                raise BabeldocError(event["error"])
            if kind in {
                "progress_start",
                "progress_update",
                "progress_end",
                "stage_summary",
            }:
                yield event
            del event
        await _close(child)
        raise SubprocessCrashError(
            "The translation exited without a result.", child.returncode
        )
    except asyncio.exceptions.TimeoutError:  # TimeoutError is separate on Python 3.10
        raise IPCError("Timed out writing the native translation request.") from None
    except (ValueError, KeyError, TypeError, OSError, RecursionError, OverflowError):
        raise IPCError(
            "The Rust translation process returned an invalid response."
        ) from None
    finally:
        if child.returncode is None or not child.stdout.at_eof():
            await _close(child)


async def do_translate_async_stream(
    settings: SettingsModel, file: Path | str
) -> AsyncGenerator[dict, None]:
    """Yield progress, error and finish events for exactly one document."""
    try:
        async with aclosing(_stream(create_native_request(settings, file))) as events:
            async for event in events:
                yield event
    except TranslationError as exc:
        yield {
            "type": "error",
            "error": str(exc),
            "error_type": type(exc).__name__,
            "details": "",
        }
        raise


async def do_translate_file_async(
    settings: SettingsModel, ignore_error: bool = False
) -> int:
    """Translate every configured file and return the number of failures."""
    if not settings.basic.input_files:
        raise ValueError("At least one input file is required.")
    failures = 0
    for path in sorted(settings.basic.input_files, key=os.fspath):
        try:
            async with aclosing(do_translate_async_stream(settings, path)) as events:
                async for _ in events:
                    pass
        except (TranslationError, OSError, ValueError):
            if not ignore_error:
                raise
            failures += 1
    return failures


def do_translate_file(settings: SettingsModel, ignore_error: bool = False) -> int:
    """Use do_translate_file_async inside applications with a running event loop."""
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        try:
            return asyncio.run(do_translate_file_async(settings, ignore_error))
        except KeyboardInterrupt:
            return 1
    raise RuntimeError(
        "Use await do_translate_file_async() inside a running event loop."
    )
