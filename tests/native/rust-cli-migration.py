"""Verify first-run Web migration using isolated profiles and no real credentials."""

import argparse
import asyncio
import json
import os
import re
import subprocess
import tempfile
import urllib.request
from pathlib import Path

KEY = "legacy-only-test-credential"
CONFIG = ".config/pdf2zh/config.v3.toml"
DOCUMENT = b"%PDF-1.7\nlegacy output for byte-for-byte migration test\n%%EOF\n"


def read_session(base, expected_language):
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


async def start(binary, root, env, *args, language):
    child = await asyncio.create_subprocess_exec(
        str(binary),
        "--gui",
        "--disable-config-auto-save",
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
        await asyncio.to_thread(read_session, url[0].decode(), language)
    finally:
        if child.returncode is None:
            child.terminate()
        try:
            stdout, stderr = await asyncio.wait_for(child.communicate(), timeout=15)
        except TimeoutError:
            child.kill()
            stdout, stderr = await child.communicate()
        assert KEY.encode() not in stdout + stderr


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
    old = legacy / "pdf2zh_files"
    output = old / "outputs/paper.pdf"
    output.parent.mkdir(parents=True)
    output.write_bytes(DOCUMENT)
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
                    {"id": "queued", "status": "queued"},
                ]
            }
        ),
        encoding="utf-8",
    )

    def originals():
        return {path: path.read_bytes() for path in legacy.rglob("*") if path.is_file()}

    before = originals()
    await start(binary, root, env, "--lang-out=de", language="de")
    assert originals() == before
    marker = json.loads((home / "config/migration-v1.json").read_bytes())
    assert marker["phase"] == "committed" and marker["config"]
    history = json.loads((home / "config/history-migration-v1.json").read_bytes())
    assert history["imported"] == 2 and history["missing_outputs"] == 1
    assert (home / CONFIG).is_file()
    assert (home / "work/outputs/translated/paper.pdf").read_bytes() == DOCUMENT
    profile.write_text("google=true\n", encoding="utf-8")
    output.write_bytes(b"changed original")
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
    print("First-run settings, protected credentials, history, restart and portable move passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        asyncio.run(verify(options.bin.resolve(strict=True), Path(temp)))
