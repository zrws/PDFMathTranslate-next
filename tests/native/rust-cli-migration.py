"""Verify first-run Web migration using isolated profiles and no real credentials."""

import argparse
import asyncio
import json
import os
import re
import shutil
import subprocess
import tempfile
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

KEY = "legacy-only-test-credential"
CONFIG = ".config/pdf2zh/config.v3.toml"
DOCUMENT = b"%PDF-1.7\nlegacy output for byte-for-byte migration test\n%%EOF\n"
UPLOAD = "87654321__旧文献.pdf"


def pdf():
    """One blank, parseable page without a test-side PDF dependency."""
    data = bytearray(b"%PDF-1.4\n")
    offsets = []
    for obj in (
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources << >> >>",
    ):
        offsets.append(len(data))
        data.extend(f"{len(offsets)} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(data)
    data.extend(b"xref\n0 4\n0000000000 65535 f \n")
    for pos in offsets:
        data.extend(f"{pos:010} 00000 n \n".encode())
    data.extend(b"trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n")
    return bytes(data) + str(xref).encode() + b"\n%%EOF\n"


def read_session(base, expected_language, home):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def get(route):
        with opener.open(base + route, timeout=30) as response:
            body = response.read()
        assert KEY.encode() not in body
        return body

    settings = json.loads(get("api/settings"))
    assert settings["service"] == "OpenAI"
    assert settings["model"] == "archived-model" and settings["api_key_set"]
    assert settings["lang_out"] == expected_language
    assert settings["qps"] == 3
    assert settings["config_auto_save"] is False
    done = json.loads(get("api/tasks/translated"))
    assert done["status"] == "done" and "dual" in done["outputs"]
    assert "mono" not in done["outputs"] and not done["has_source"]
    assert get("api/tasks/translated/download?kind=dual") == DOCUMENT
    queued = json.loads(get("api/tasks/queued"))
    assert queued["status"] == "failed" and not queued["outputs"]
    assert queued["legacy_web"] and queued["has_source"]
    assert queued["pages"] == "1" and queued["options"]["no_dual"]
    assert "private-value" not in json.dumps(queued)
    info = json.loads(get("api/tasks/queued/source"))
    assert info == {"file_id": UPLOAD, "filename": "旧文献.pdf", "pages": 1, "size": len(pdf())}
    assert get("api/tasks/queued/source-preview").startswith(b"\x89PNG")
    csrf = re.search(rb'name="pdf2zh-csrf" content="([^"]+)"', get("")).group(1)
    retry = urllib.request.Request(
        base + "api/tasks/queued/retry",
        data=b"{}",
        headers={"Content-Type": "application/json", "X-PDF2ZH-CSRF": csrf.decode()},
    )
    try:
        opener.open(retry, timeout=30)
        raise AssertionError("a task without a trusted settings snapshot cannot retry")
    except urllib.error.HTTPError as error:
        assert error.code == 409 and "配置快照" in json.load(error)["detail"]
    # A moved or changed private copy cannot silently become a new job.
    uploaded = home / "work/uploads" / UPLOAD
    contents = uploaded.read_bytes()
    for replacement in (None, contents.replace(b"200 300", b"300 200")):
        try:
            if replacement is None:
                uploaded.unlink()
            else:
                uploaded.write_bytes(replacement)
            get("api/tasks/queued/source")
            raise AssertionError("unverified upload accepted")
        except urllib.error.HTTPError as error:
            assert error.code == 409
        finally:
            uploaded.write_bytes(contents)
    assert json.loads(get("api/tasks/queued"))["status"] == "failed"
    assert len(json.loads(get("api/tasks"))) == 2


async def start(binary, root, env, *args, language="ja", inspect_package=None):
    child = await asyncio.create_subprocess_exec(
        str(binary),
        "--gui",
        *([] if inspect_package else ["--disable-config-auto-save"]),
        "--server-port=0",
        *args,
        env=env,
        cwd=root,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    try:
        line = await asyncio.wait_for(child.stdout.readline(), timeout=60)
        url = re.search(rb"http://127\.0\.0\.1:\d+/", line)
        assert url and KEY.encode() not in line, "Web startup failed"
        if inspect_package:
            await asyncio.to_thread(inspect_package, url[0].decode())
        else:
            await asyncio.to_thread(read_session, url[0].decode(), language, Path(env["PDF2ZH_HOME"]))
    finally:
        if child.returncode is None:
            child.terminate()
        try:
            stdout, stderr = await asyncio.wait_for(child.communicate(), timeout=15)
        except TimeoutError:
            child.kill()
            stdout, stderr = await child.communicate()
        assert KEY.encode() not in stdout + stderr


async def verify_packaged(binary, root, env, legacy):
    # Execute beside the old installation while the writable profile lives
    # elsewhere. No legacy-root variable, launch working directory, or user
    # profile may override how we locate the distribution's source archive.
    home = root / "first-run"
    env = dict(env, PDF2ZH_HOME=str(home))
    del env["PDF2ZH_LEGACY_ROOT"]
    exe = legacy / binary.name
    try:
        os.link(binary, exe)
    except OSError:
        shutil.copy2(binary, exe)
    archive = legacy / "licenses/source.zip"
    archive.parent.mkdir()
    with zipfile.ZipFile(archive, "w") as source:
        source.writestr("src/main.rs", "fn main() {}")
    for wrong_root in (root, home):
        fake = wrong_root / "licenses/source.zip"
        fake.parent.mkdir(parents=True)
        fake.write_bytes(b"PK\x03\x04private")
    original = (legacy / "home" / CONFIG).read_bytes()

    def inspect(base):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(base, timeout=30) as page:
            markup = page.read()
        with opener.open(base + "api/settings", timeout=30) as response:
            body = response.read()
            assert KEY.encode() not in body
            cfg = json.loads(body)
        assert cfg["service"] == "OpenAI" and cfg["model"] == "archived-model"
        assert cfg["api_key_set"] and cfg["config_auto_save"] and cfg["lang_out"] == "ja"
        if archive.exists():
            assert cfg["qps"] == 3
            assert b'href="/source.zip" download="source.zip"' in markup
            with opener.open(base + "source.zip", timeout=30) as response:
                assert response.headers.get_content_type() == "application/zip"
                assert response.headers.get_filename() == "source.zip"
                assert int(response.headers["Content-Length"]) == archive.stat().st_size
                assert response.read() == archive.read_bytes()
            csrf = re.search(rb'name="pdf2zh-csrf" content="([^"]+)"', markup).group(1)
            request = urllib.request.Request(
                base + "api/settings", method="PUT", data=b'{"qps":2}',
                headers={"X-PDF2ZH-CSRF": csrf.decode(), "Content-Type": "application/json"},
            )
            with opener.open(request, timeout=30) as reply:
                assert json.load(reply)["api_key_set"]
        else:
            assert cfg["qps"] == 2
            assert b"github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop" in markup
            try:
                opener.open(base + "source.zip", timeout=30)
                raise AssertionError("must not expose another directory's ZIP")
            except urllib.error.HTTPError as ex:
                assert ex.code == 404

    await start(exe, root, env, inspect_package=inspect)
    archive.unlink()
    await start(exe, root, env, inspect_package=inspect)
    assert (legacy / "home" / CONFIG).read_bytes() == original
    assert KEY.encode() not in (home / CONFIG).read_bytes()
    print("Implicit first launch, saved channel, fixed source ZIP and fallback passed")


async def verify_history_only(binary, root, env):
    home = root / "空启动"
    missing = dict(env, PDF2ZH_HOME=str(home), PDF2ZH_LEGACY_ROOT=str(root / "没有旧版"))
    legacy = env["PDF2ZH_LEGACY_ROOT"]
    command = "--import-legacy-history"
    data = home / "config/desktop-state.json"

    def run(*args):
        result = subprocess.run(
            [binary, *args], cwd=root, env=missing, capture_output=True, timeout=30, check=False
        )
        assert KEY.encode() not in result.stdout + result.stderr
        return result

    # The first desktop startup uses the same migration code as local Web.
    await start(binary, root, missing, inspect_package=lambda _: None)
    profile = (home / CONFIG).read_bytes()
    channels = json.loads(data.read_bytes())["channels"]
    # Neither the existing environment variable nor an invented configuration
    # field can opt the user into this explicit, single-action import.
    alternate = dict(
        missing,
        PDF2ZH_LEGACY_ROOT=legacy,
        PDF2ZH_IMPORT_LEGACY_HISTORY=legacy,
    )
    await start(binary, root, alternate, inspect_package=lambda _: None)
    assert json.loads(data.read_bytes())["tasks"] == {}
    for args in (
        (command,),
        (command, "relative"),
        (command, legacy, "--share"),
        (command, legacy, "--gui"),
        ("--gui", command, legacy),
    ):
        assert run(*args).returncode, args

    result = run(command, legacy)
    assert result.returncode == 0, result.stderr.decode()
    assert (home / CONFIG).read_bytes() == profile
    state = json.loads(data.read_bytes())
    assert state["channels"] == channels
    assert set(state["tasks"]) == {"translated", "queued"}
    assert (home / "work/outputs/translated/paper.pdf").read_bytes() == DOCUMENT
    assert (home / "work/uploads" / UPLOAD).read_bytes() == pdf()
    assert run(command, legacy).returncode

    def clear(base):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(base, timeout=30) as page:
            csrf = re.search(rb'name="pdf2zh-csrf" content="([^"]+)"', page.read()).group(1)
        request = urllib.request.Request(
            base + "api/tasks", method="DELETE", headers={"X-PDF2ZH-CSRF": csrf.decode()}
        )
        with opener.open(request, timeout=30) as reply:
            assert json.load(reply)["cleared"]

    await start(binary, root, alternate, inspect_package=clear)
    assert run(command, legacy).returncode
    assert json.loads(data.read_bytes())["tasks"] == {}
    print("Explicit history-only import, channel preservation and post-clear protection passed")


async def verify(binary, root):
    home = root / "新 data"
    legacy = root / "旧版 app"
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().replace("-", "_").startswith("PDF2ZH_")
    }
    env.update(PDF2ZH_HOME=str(home), PDF2ZH_LEGACY_ROOT=str(legacy))
    bad = await asyncio.to_thread(
        subprocess.run,
        [binary, "--gui", "--server-port=0"],
        cwd=root,
        env=dict(env, PDF2ZH_LEGACY_ROOT="relative"),
        check=False,
        capture_output=True,
        timeout=20,
    )
    assert bad.returncode and b"PDF2ZH_LEGACY_ROOT" in bad.stderr
    assert not home.exists()
    profile = legacy / "home" / CONFIG
    profile.parent.mkdir(parents=True)
    profile.write_text(
        "openai=true\n[translation]\nqps=3\nlang_out='ja'\n"
        f"[openai_detail]\nopenai_api_key='{KEY}'\nopenai_model='archived-model'\n",
        encoding="utf-8",
    )
    # Keep the executable outside the full-tree byte comparison below.
    package = root / "distribution"
    package_profile = package / "home" / CONFIG
    package_profile.parent.mkdir(parents=True)
    shutil.copyfile(profile, package_profile)
    await verify_packaged(binary, root, env, package)
    old = legacy / "pdf2zh_files"
    output = old / "outputs/paper.pdf"
    output.parent.mkdir(parents=True)
    output.write_bytes(DOCUMENT)
    source = old / "uploads" / UPLOAD
    source.parent.mkdir()
    source.write_bytes(pdf())
    tasks = old / "tasks.json"
    tasks.write_text(
        json.dumps(
            {
                "tasks": [
                    {
                        "id": "translated",
                        "filename": "paper.pdf",
                        "status": "done",
                        "outputs": {"dual": str(output), "mono": str(profile)},
                    },
                    {
                        "id": "queued",
                        "status": "queued",
                        "filename": "旧文献.pdf",
                        "file_path": str(source),
                        "page_count": 1,
                        "pages": "1",
                        "created_at": 123.125,
                        "error": "private-value",
                        "message": "private-value",
                        "options": {"no_dual": True, "api_key": "private-value"},
                    },
                ]
            }
        ),
        encoding="utf-8",
    )

    def originals():
        return {path: path.read_bytes() for path in legacy.rglob("*") if path.is_file()}

    before = originals()
    await verify_history_only(binary, root, env)
    assert originals() == before
    await start(binary, root, env, "--lang-out=de", language="de")
    assert originals() == before
    marker = json.loads((home / "config/migration-v1.json").read_bytes())
    assert marker["phase"] == "committed" and marker["config"]
    history = json.loads((home / "config/history-migration-v1.json").read_bytes())
    assert history["imported"] == 2 and history["missing_outputs"] == 1
    assert (home / CONFIG).is_file()
    assert (home / "work/outputs/translated/paper.pdf").read_bytes() == DOCUMENT
    assert (home / "work/uploads" / UPLOAD).read_bytes() == pdf()
    # A prior native installation has already consumed a migration marker.
    # Its backup includes a removed task. It must never recreate that task.
    previous_state = home / "config/desktop-state.json"
    state = json.loads(previous_state.read_bytes())
    recovered = state["tasks"]["queued"]
    assert "private-value" not in json.dumps(recovered)
    recovered.pop("legacy_web")
    recovered.update(file_path="", file_sha256="", options={})
    previous_state.write_text(json.dumps(state), encoding="utf-8")
    (home / "work/uploads" / UPLOAD).unlink()
    (home / "work/uploads" / UPLOAD).with_suffix(".meta.json").unlink()
    backup = home / "config/legacy-history-backup.json"
    archive = json.loads(backup.read_bytes())
    archive["tasks"].append({"id": "removed", "status": "cancelled", "filename": "no_longer_visible.pdf"})
    backup.write_text(json.dumps(archive), encoding="utf-8")
    await start(binary, root, env, language="ja")
    assert originals() == before
    assert (home / "work/uploads" / UPLOAD).read_bytes() == pdf()
    state = json.loads(previous_state.read_bytes())
    assert set(state["tasks"]) == {"translated", "queued"} and not state["keys"]
    profile.write_text("google=true\n", encoding="utf-8")
    output.write_bytes(b"changed original")
    source.write_bytes(b"changed source")
    changed = originals()
    await start(binary, root, env, language="ja")
    assert originals() == changed
    # Changing the location of a complete portable home must not refer back
    # to either the obsolete home or the now-changed original installation.
    previous = home
    home = previous.rename(root / "移动 之后")
    env["PDF2ZH_HOME"] = str(home)
    await start(binary, root, env, language="ja")
    assert not previous.exists() and originals() == changed
    moved = json.loads((home / "config/migration-v1.json").read_bytes())
    saved = moved["config"][0]
    assert Path(saved["backup"]).is_relative_to(home / "config/legacy-backup")
    assert Path(saved["target"]) == home / CONFIG
    assert saved["original_identity"] == marker["config"][0]["original_identity"]
    assert Path(saved["backup"]).is_file()
    for file in home.rglob("*"):
        if file.is_file():
            assert KEY.encode() not in file.read_bytes(), file.name
    print("Old profiles, safe source recovery and backfill, retry guard, restart and portable move passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        asyncio.run(verify(options.bin.resolve(strict=True), Path(temp)))
