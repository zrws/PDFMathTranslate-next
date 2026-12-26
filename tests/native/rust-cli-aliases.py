"""Exercise the two optional Python CLI aliases after wheel installation.

Run in the virtual environment that has the native bindings installed, or
pass --scripts and set PYTHONPATH to the corresponding --target directory.
The test uses no PDF or external service.
"""

import argparse
import os
import shutil
import subprocess
import sys
import sysconfig
import tempfile
from pathlib import Path


def run(executable, cwd, env, *args):
    result = subprocess.run(
        [executable, *args],
        check=False,
        cwd=cwd,
        env=env,
        capture_output=True,
        timeout=30,
    )
    assert b"Traceback" not in result.stderr, result.stderr
    return result.returncode, result.stdout, result.stderr


def check(binary, scripts, root):
    suffix = ".exe" if os.name == "nt" else ""
    aliases = [scripts / (name + suffix) for name in ("pdf2zh2", "pdf2zh_next")]
    assert binary.name == "pdf2zh" + suffix and binary.is_file(), binary
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.upper().replace("-", "_").lstrip("_").startswith("PDF2ZH_")
    }
    env["PDF2ZH_HOME"] = str(root / "应用 data")
    env["PATH"] = str(binary.parent) + os.pathsep + env.get("PATH", "")
    # The aliases should not load any models or translation stack. On Windows
    # the forwarding process stays alive for the duration of the job.
    (root / "pydantic.py").write_text("raise ImportError('unexpected model import')\n")
    env["PYTHONPATH"] = os.pathsep.join(
        part for part in (str(root), env.get("PYTHONPATH")) if part
    )
    version = run(binary, root, env, "--version")
    assert version[0] == 0 and b"(Rust)" in version[1], version
    profile = root / "我的 profile.toml"
    profile.write_text("[translation]\nqps=0\n", encoding="utf-8")
    args = ("--config-file", str(profile), "--lang-out", "简体中文", "一 二.pdf")
    explicit = dict(env, PDF2ZH_NATIVE_EXE=str(binary))
    invalid = run(binary, root, env, *args)
    assert invalid[0] != 0, invalid
    # The previous Python distribution also installed "pdf2zh". Never
    # probe a shadowing launcher by running it, even just for --version.
    old = root / "old python"
    old.mkdir()
    shadow = old / binary.name
    marker = root / "old-started"
    if os.name == "nt":
        # An actual PE Python entry point named pdf2zh.exe.
        shutil.copyfile(aliases[0], shadow)
    else:
        shadow.write_text(
            "#!/bin/sh\n# pdf2zh-next 2.11.0 (Rust)\necho old >old-started\nexit 71\n",
            encoding="ascii",
        )
        shadow.chmod(0o755)
    early = dict(env, PATH=str(old) + os.pathsep + env["PATH"])
    for alias in aliases:
        assert alias.is_file(), alias
        assert run(alias, root, env, "--version") == version
        assert run(alias, root, early, "--version") == version
        assert not marker.exists()
        only = dict(env, PATH=str(old))
        code, _, message = run(alias, root, only, "--version")
        assert code == 1 and b"PDF2ZH_NATIVE_EXE" in message, message
        assert not marker.exists()
        assert run(alias, root, explicit, *args) == invalid
        for recursive in (*aliases, Path(binary.name)):
            blocked = dict(env, PDF2ZH_NATIVE_EXE=str(recursive))
            code, _, message = run(alias, root, blocked, "--version")
            assert code == 1 and b"PDF2ZH_NATIVE_EXE" in message, message
    if os.name != "nt":
        # A shell wrapper must be selected explicitly. A symlink to the
        # actual Rust binary is fine. An unrelated ELF is not.
        code, _, _ = run(
            aliases[0], root, dict(env, PDF2ZH_NATIVE_EXE=str(shadow)), "--version"
        )
        assert code == 71 and marker.is_file()
        shadow.unlink()
        shadow.symlink_to(sys.executable)
        assert run(aliases[0], root, early, "--version") == version
        shadow.unlink()
        shadow.symlink_to(binary)
        assert run(aliases[0], root, dict(env, PATH=str(old)), "--version") == version
        for relative in (old.name, ".", ""):
            where = old if relative != old.name else root
            code, _, message = run(
                aliases[0], where, dict(env, PATH=relative), "--version"
            )
            assert code == 1 and b"PDF2ZH_NATIVE_EXE" in message, message
    repo = Path(__file__).resolve().parents[2]
    for script in ("start-webui.py", "start-gui-direct.py"):
        entry = repo / script
        assert run(sys.executable, root, explicit, entry, "--version") == version
        expected = run(binary, root, env, "--gui", *args)
        assert run(sys.executable, root, explicit, entry, *args) == expected
        for recursive in (entry, *aliases, Path(binary.name)):
            blocked = dict(env, PDF2ZH_NATIVE_EXE=str(recursive))
            code, _, message = run(sys.executable, root, blocked, entry, "--version")
            assert code == 1 and b"PDF2ZH_NATIVE_EXE" in message, message
    print("Both CLI aliases forwarded PATH, Unicode arguments and exit status safely")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument(
        "--scripts", type=Path, default=Path(sysconfig.get_path("scripts"))
    )
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        check(options.bin.resolve(), options.scripts.resolve(), Path(folder))
