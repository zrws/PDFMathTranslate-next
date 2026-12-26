"""Local ASGI 3 bridge. The Rust listener owns all routes, auth and CSRF."""

from __future__ import annotations

import asyncio
import os
import re
import subprocess
from contextlib import asynccontextmanager, suppress

from _pdf2zh_native_cli import _FORWARDED, _target

_STATE = "pdf2zh_next.local_web"
_LOCAL = b"127.0.0.1"
_STARTUP = 30.0
_IDLE = 60.0
_TIMEOUT = {"connect": 5.0, "read": 120.0, "write": _IDLE, "pool": 10.0}
# Whitelist what the Web UI actually needs. Never forward arbitrary cookies,
# hop-by-hop headers, a client-supplied upstream, or proxy credentials.
_PASS = {
    b"authorization",
    b"x-pdf2zh-csrf",
    b"idempotency-key",
    b"if-match",
    b"sec-fetch-site",
    b"content-type",
    b"content-length",
    b"accept",
    b"range",
    b"if-range",
}
_CHECK = _PASS | {
    b"host",
    b"origin",
    b"referer",
    b"connection",
    b"transfer-encoding",
}
_HOP = {
    b"connection",
    b"keep-alive",
    b"proxy-authenticate",
    b"proxy-authorization",
    b"te",
    b"trailer",
    b"transfer-encoding",
    b"upgrade",
}


class _Disconnected(Exception):
    pass


def _launch(arguments):
    environment = os.environ.copy()
    environment.pop("PDF2ZH_NATIVE_EXE", None)
    environment[_FORWARDED] = "1"
    # Keep the handle before the first cancellation point. Popen also works
    # with Windows event loops without asyncio subprocess support.
    return subprocess.Popen(
        [str(_target()), *arguments],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env=environment,
    )


@asynccontextmanager
async def _server(httpcore, arguments):
    child = _launch(arguments)
    try:
        line = await asyncio.wait_for(
            asyncio.to_thread(child.stdout.readline, 256), timeout=_STARTUP
        )
        ready = re.fullmatch(rb"WebUI ready: http://127\.0\.0\.1:(\d{1,5})/\r?\n", line)
        if (
            not ready
            or not 0 < (port := int(ready[1])) <= 65535
            or child.poll() is not None
        ):
            raise RuntimeError("Native Web startup failed.")
        # One request per connection. A failed submission is never replayed,
        # even when a previous process has just left stale sockets behind.
        async with httpcore.AsyncConnectionPool(
            max_connections=16, max_keepalive_connections=0, retries=0
        ) as pool:
            yield child, port, pool
    finally:
        # Signal first, even if the executor is still waiting for a ready
        # line from a stalled child. Never leave a detached Web listener.
        if child.poll() is None:
            with suppress(ProcessLookupError):
                child.terminate()
        try:
            with suppress(asyncio.TimeoutError):
                await asyncio.wait_for(asyncio.to_thread(child.wait), timeout=5)
        finally:
            if child.poll() is None:
                with suppress(ProcessLookupError):
                    child.kill()
                await asyncio.to_thread(child.wait, 5)
            child.stdout.close()


async def _lifespan(scope, receive, send, arguments):
    if (await receive())["type"] != "lifespan.startup":
        return
    try:
        import anyio  # noqa: F401 - required by httpcore's optional asyncio backend
        import httpcore
    except ImportError:
        await send(
            {
                "type": "lifespan.startup.failed",
                "message": "Install the optional pdf2zh-next-native[asgi] dependencies.",
            }
        )
        return
    started = False
    try:
        async with _server(httpcore, arguments) as server:
            scope["state"][_STATE] = server
            await send({"type": "lifespan.startup.complete"})
            started = True
            try:
                await receive()
            finally:
                scope["state"].pop(_STATE, None)
    except (  # noqa: UP041 - Python 3.10 has a distinct asyncio.TimeoutError
        OSError,
        RuntimeError,
        ValueError,
        KeyError,
        subprocess.SubprocessError,
        asyncio.TimeoutError,
    ):
        await send(
            {
                "type": "lifespan.shutdown.failed"
                if started
                else "lifespan.startup.failed",
                "message": "Native Web service unavailable. Check the executable and data directory.",
            }
        )
        return
    await send({"type": "lifespan.shutdown.complete"})


def _request(scope, port):
    # Only accept a direct connection to a local Uvicorn listener. The ASGI
    # server may already have applied proxy headers to scope["client"].
    address, outer = scope["server"]
    client, _ = scope["client"]
    if (
        address != "127.0.0.1"
        or client != address
        or type(outer) is not int
        or not 0 < outer <= 65535
        or scope["scheme"] != "http"
        or scope.get("root_path")
        or scope["method"] not in ("GET", "HEAD", "POST", "PUT", "DELETE")
    ):
        raise ValueError
    headers = {}
    for name, value in scope["headers"]:
        key = name.lower()
        normalized = key.replace(b"_", b"-")
        if normalized.startswith(
            (b"x-forwarded", b"proxy-", b"x-original-", b"x-rewrite-")
        ) or normalized in {
            b"forwarded",
            b"via",
            b"x-real-ip",
            b"x-client-ip",
            b"true-client-ip",
            b"cf-connecting-ip",
            b"upgrade",
            b"trailer",
        }:
            raise ValueError
        if key in _CHECK:
            if key in headers or any(c in value for c in (b"\r", b"\n", b"\x00")):
                raise ValueError
            headers[key] = value
    host = _LOCAL + b":%d" % outer
    if headers.get(b"host") != host and not (
        outer == 80 and headers.get(b"host") == _LOCAL
    ):
        raise ValueError
    origin = b"http://" + (host if outer != 80 else _LOCAL)
    if (
        headers.get(b"origin", origin) != origin
        or (b"referer" in headers and not headers[b"referer"].startswith(origin + b"/"))
        or headers.get(b"sec-fetch-site", b"none") not in (b"same-origin", b"none")
        or headers.get(b"connection", b"close").lower() not in (b"close", b"keep-alive")
    ):
        raise ValueError
    length = headers.get(b"content-length")
    transfer = headers.get(b"transfer-encoding")
    if length is not None and (
        not length.isdigit() or len(length) > 19 or transfer is not None
    ):
        raise ValueError
    if transfer is not None and transfer.lower() != b"chunked":
        raise ValueError
    path = scope["raw_path"]
    query = scope.get("query_string", b"")
    target = path + (b"?" + query if query else b"")
    if (
        not path.startswith(b"/")
        or path.startswith(b"//")
        or b"?" in path
        or b"\\" in path
        or b"#" in target
        or not re.fullmatch(rb"[!-~]+", target)
    ):
        raise ValueError

    # Host and Origin are rewritten only after checking the *outer* origin.
    internal = _LOCAL + b":%d" % port
    outgoing = [(b"host", internal)]
    if b"origin" in headers:
        outgoing.append((b"origin", b"http://" + internal))
    outgoing.extend((k, v) for k, v in headers.items() if k in _PASS)
    return target, outgoing


async def _body(receive):
    while True:
        event = await asyncio.wait_for(receive(), timeout=_IDLE)
        if event["type"] != "http.request":
            raise _Disconnected
        if chunk := event.get("body"):
            yield chunk
        if not event.get("more_body"):
            return


async def _download(response, receive, send):
    # HTTP/1.1 has already consumed the upload. A subsequent disconnect
    # should stop the native file stream even if ASGI silently drops sends.
    disconnect = asyncio.create_task(receive())
    try:
        async for chunk in response.aiter_stream():
            if disconnect.done() and disconnect.result()["type"] == "http.disconnect":
                return
            event = {"type": "http.response.body", "body": chunk, "more_body": True}
            await asyncio.wait_for(send(event), timeout=_IDLE)
        await send({"type": "http.response.body", "body": b""})
    finally:
        disconnect.cancel()
        with suppress(asyncio.CancelledError):
            await disconnect


async def _error(send, status):
    await send(
        {
            "type": "http.response.start",
            "status": status,
            "headers": [
                (b"content-type", b"application/json"),
                (b"cache-control", b"no-store"),
            ],
        }
    )
    await send(
        {
            "type": "http.response.body",
            "body": b'{"detail":"Forbidden"}'
            if status == 403
            else b'{"detail":"Local service unavailable"}',
        }
    )


async def application(scope, receive, send, arguments):
    if scope["type"] == "lifespan":
        await _lifespan(scope, receive, send, arguments)
        return
    if scope["type"] != "http":
        await send({"type": "websocket.close", "code": 1008})
        return
    server = scope.get("state", {}).get(_STATE)
    if server is None or server[0].poll() is not None:
        await _error(send, 503)
        return
    _, port, pool = server
    try:
        target, headers = _request(scope, port)
    except (KeyError, TypeError, ValueError, AttributeError):
        await _error(send, 403)
        return

    import httpcore

    url = httpcore.URL(scheme=b"http", host=_LOCAL, port=port, target=target)
    started = False
    try:
        async with pool.stream(
            scope["method"],
            url,
            headers=headers,
            content=_body(receive),
            extensions={"timeout": _TIMEOUT},
        ) as response:
            fields = [
                (k.lower(), v) for k, v in response.headers if k.lower() not in _HOP
            ]
            started = True
            await send(
                {
                    "type": "http.response.start",
                    "status": response.status,
                    "headers": fields,
                }
            )
            await _download(response, receive, send)
    except (_Disconnected, BrokenPipeError, ConnectionResetError):
        return
    except (  # noqa: UP041 - Python 3.10 has a distinct asyncio.TimeoutError
        asyncio.TimeoutError,
        httpcore.TimeoutException,
        httpcore.NetworkError,
        httpcore.ProtocolError,
        httpcore.ConnectionNotAvailable,
        OSError,
        RuntimeError,
        ValueError,
    ) as exc:
        # Never finish an interrupted download as if all bytes had arrived.
        # ASGI closes the incomplete response when the application returns.
        if not started:
            timeout = isinstance(exc, (asyncio.TimeoutError, httpcore.TimeoutException))
            await _error(send, 504 if timeout else 502)
