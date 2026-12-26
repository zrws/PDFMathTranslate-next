"""Exercise the optional [asgi] wheel with a local, disposable Rust service.

    python tests/native/rust-binding-asgi.py /absolute/path/to/pdf2zh

No translation is submitted. No external server or user configuration is used.
"""

import argparse
import asyncio
import base64
import http.client
import json
import os
import re
import shutil
import sys
import tempfile
import zipfile
from contextlib import asynccontextmanager
from pathlib import Path
from unittest.mock import Mock, patch

import httpcore
import uvicorn
from pdf2zh_next import _web_asgi as bridge
from pdf2zh_next.http_api import app

HOST = "127.0.0.1"
AUTH = {"Authorization": "Basic " + base64.b64encode(b"local:fixture").decode()}


@asynccontextmanager
async def running():
    config = uvicorn.Config(
        "pdf2zh_next.http_api:app",
        host=HOST,
        port=0,
        ws="none",
        lifespan="on",
        access_log=False,
        log_level="warning",
    )
    server = uvicorn.Server(config)
    task = asyncio.create_task(server.serve())
    try:
        while not server.started and not task.done():
            await asyncio.sleep(0.02)
        assert server.started, "Uvicorn failed to start"
        port = server.servers[0].sockets[0].getsockname()[1]
        child, inner, _ = server.lifespan.state[bridge._STATE]
        assert inner != port and child.poll() is None
        assert child.args[1:] == ["--gui", "--share=false", "--server-port", "0"]
        yield port, child
    finally:
        server.should_exit = True
        await asyncio.wait_for(task, 20)


def request(port, method="GET", path="/api/version", headers=AUTH, body=None):
    conn = http.client.HTTPConnection(HOST, port, timeout=30)
    try:
        conn.request(method, path, headers=headers, body=body)
        response = conn.getresponse()
        fields = dict(response.getheaders())
        return (
            response.status,
            {k.lower(): v for k, v in fields.items()},
            response.read(),
        )
    finally:
        conn.close()


def multipart(source):
    yield b'--local\r\nContent-Disposition: form-data; name="file"; filename="page.pdf"\r\nContent-Type: application/pdf\r\n\r\n'
    with source.open("rb") as file:
        while data := file.read(32768):
            yield data
    yield b"\r\n--local--\r\n"


def fixture(path):
    # Standalone, single-page PDF with a large inert stream.
    with path.open("wb") as out:
        out.write(b"%PDF-1.4\n")
        indexes = []
        for n, data in enumerate(
            [
                b"<< /Type /Catalog /Pages 2 0 R >>",
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
                b"<< /Length 4194304 >>\nstream\n",
            ],
            start=1,
        ):
            indexes.append(out.tell())
            out.write(f"{n} 0 obj\n".encode() + data)
            if n == 4:
                for _ in range(64):
                    out.write(b" " * 65536)
                out.write(b"\nendstream")
            out.write(b"\nendobj\n")
        xref = out.tell()
        out.write(b"xref\n0 5\n0000000000 65535 f \n")
        for index in indexes:
            out.write(f"{index:010d} 00000 n \n".encode())
        out.write(
            f"trailer\n<< /Root 1 0 R /Size 5 >>\nstartxref\n{xref}\n%%EOF\n".encode()
        )


def exercise(port, source, archive):
    origin = f"http://{HOST}:{port}"
    status, fields, _ = request(port, headers={})
    assert status == 401 and "Basic" in fields["www-authenticate"]
    for invalid in [
        {"Host": f"localhost:{port}"},
        {"Host": "other.invalid"},
        {"Origin": "null"},
        {"Origin": "https://example.invalid"},
        {"Origin": "http://127.0.0.1:1"},
        {"Referer": origin + ".invalid/"},
        {"Sec-Fetch-Site": "cross-site"},
        {"X-Forwarded-For": HOST},
        {"Forwarded": "for=127.0.0.1"},
        {"X-Real-IP": HOST},
        {"X-Forwarded-Host": "other.invalid"},
        {"Via": "1.1 test"},
    ]:
        assert request(port, headers=AUTH | invalid)[0] == 403, invalid
    status, fields, body = request(port, path="/")
    assert status == 200 and fields["x-frame-options"] == "DENY"
    csrf = re.search(rb'name="pdf2zh-csrf" content="([^"]+)"', body)[1].decode()
    headers = AUTH | {
        "Origin": origin,
        "Referer": origin + "/",
        "Sec-Fetch-Site": "same-origin",
    }
    assert request(port, "DELETE", "/api/tasks", headers)[0] == 403
    headers["X-PDF2ZH-CSRF"] = csrf
    assert (
        request(
            port, "DELETE", "/api/tasks", headers | {"Origin": "https://other.invalid"}
        )[0]
        == 403
    )
    headers["Content-Type"] = "multipart/form-data; boundary=local"
    status, _, data = request(port, "POST", "/api/files", headers, multipart(source))
    assert status == 200, status
    row = json.loads(data)
    assert row["pages"] == 1 and row["size"] == source.stat().st_size
    status, _, image = request(
        port, path=f"/api/files/{row['file_id']}/preview?page=1&width=240"
    )
    assert status == 200 and image.startswith(b"\x89PNG"), status
    status, fields, data = request(port, path="/source.zip")
    assert status == 200 and data == archive.read_bytes()
    assert int(fields["content-length"]) == len(data)
    assert "attachment" in fields["content-disposition"]
    assert request(port, path="/source.zip?invalid")[0] == 404


async def boundaries(port, child):
    # Invalid ASGI scopes must not reach the HTTP client even if the caller
    # supplies credentials or spoofs a trusted Host.
    service = Mock()
    service.stream.side_effect = httpcore.ReadTimeout("sensitive upstream text")
    host = (HOST + ":" + str(port)).encode()
    scope = {
        "type": "http",
        "method": "POST",
        "scheme": "http",
        "server": (HOST, port),
        "client": (HOST, 12345),
        "state": {bridge._STATE: (child, 1, service)},
        "raw_path": b"/api/tasks",
        "headers": [(b"host", host)],
    }

    async def receive():
        return {"type": "http.request", "body": b""}

    conditions = [(b"idempotency-key", b"unique"), (b"if-match", b'"version"')]
    _, forwarded = bridge._request(
        scope | {"headers": scope["headers"] + conditions}, 1
    )
    assert all(pair in forwarded for pair in conditions)

    async def invoke(extra):
        events = []

        async def send(event):
            events.append(event)

        await app(scope | extra, receive, send)
        assert "sensitive" not in repr(events)
        return events[0]["status"]

    for extra in [
        {"client": ("192.0.2.4", 12345)},
        {"server": ("0.0.0.0", port)},
        {"client": None},
        {"raw_path": b"//other.invalid/"},
        {"raw_path": b"http://other.invalid/"},
        {"root_path": "/nested"},
        {"headers": [(b"host", host)] * 2},
        *({"headers": scope["headers"] + [pair, pair]} for pair in conditions),
        {
            "headers": [
                (b"host", host),
                (b"origin", b"http://" + host),
                (b"origin", b"null"),
            ]
        },
        {
            "headers": [
                (b"host", host),
                (b"x-pdf2zh-csrf", b"a"),
                (b"x-pdf2zh-csrf", b"b"),
            ]
        },
        {
            "headers": [
                (b"host", host),
                (b"content-length", b"1"),
                (b"transfer-encoding", b"chunked"),
            ]
        },
    ]:
        assert await invoke(extra) == 403, extra
    service.stream.assert_not_called()
    assert await invoke({}) == 504
    service.stream.assert_called_once()


async def failed_startup(prelude, timeout):
    launched = []
    events = []
    launch = bridge._launch

    def start(_arguments):
        program = f"import time; {prelude}; time.sleep(60)"
        proc = launch(["-c", program])
        launched.append(proc)
        return proc

    async def receive():
        return {"type": "lifespan.startup"}

    async def send(event):
        events.append(event)

    with (
        patch.object(bridge, "_launch", start),
        patch.object(bridge, "_target", return_value=Path(sys.executable)),
        patch.object(bridge, "_STARTUP", timeout),
    ):
        await app({"type": "lifespan", "state": {}}, receive, send)
    assert len(launched) == 1 and launched[0].poll() is not None
    assert events[0]["type"] == "lifespan.startup.failed"
    assert "sensitive" not in repr(events)


async def interrupted_download():
    first = asyncio.Event()
    disconnected = asyncio.Event()
    events = []

    async def receive():
        await first.wait()
        disconnected.set()
        return {"type": "http.disconnect"}

    async def chunks():
        yield b"first"
        await disconnected.wait()
        yield b"second"
        raise AssertionError("continued reading after disconnect")

    async def send(event):
        events.append(event)
        first.set()

    await bridge._download(Mock(aiter_stream=chunks), receive, send)
    assert len(events) == 1 and events[0]["body"] == b"first" and events[0]["more_body"]


async def run(source, archive):
    await failed_startup(
        "print('WebUI ready: http://sensitive.invalid/', flush=True)", 15
    )
    await failed_startup("pass", 0.15)
    await interrupted_download()
    async with running() as (port, child):
        await asyncio.to_thread(exercise, port, source, archive)
        await boundaries(port, child)
    assert child.poll() is not None
    async with running() as (port, child):
        child.terminate()
        await asyncio.to_thread(child.wait, 10)
        assert (await asyncio.to_thread(request, port))[0] == 503
    print(
        "PASS: local Uvicorn, auth, origin, CSRF, upload, download, timeouts and shutdown"
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("pdf2zh", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        copy = root / args.pdf2zh.name
        shutil.copy2(args.pdf2zh, copy)
        home = root / "home"
        home.mkdir()
        users = root / "users.csv"
        users.write_text("local,fixture\n", encoding="utf-8")
        source = root / "test.pdf"
        fixture(source)
        archive = root / "licenses/source.zip"
        archive.parent.mkdir()
        with zipfile.ZipFile(archive, "w") as bundle:
            bundle.write(source, "fixture.pdf")
        env = {
            k: os.environ[k]
            for k in ("PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP")
            if k in os.environ
        }
        env.update(
            HOME=str(home),
            USERPROFILE=str(home),
            PDF2ZH_HOME=str(home),
            PDF2ZH_LEGACY_ROOT=str(home),
            PDF2ZH_NATIVE_EXE=str(copy),
            PDF2ZH_AUTH_FILE=str(users),
            PDF2ZH_SHARE="true",
            PDF2ZH_SERVER_PORT="1",
        )
        with patch.dict(os.environ, env, clear=True):
            asyncio.run(run(source, archive))


if __name__ == "__main__":
    main()
