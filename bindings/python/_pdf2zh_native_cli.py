"""Forward both legacy CLI names without importing the Python model stack."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

_FORWARDED = "_PDF2ZH_CLI_FORWARDING"
_ERROR = "Set PDF2ZH_NATIVE_EXE to the absolute path of the native pdf2zh executable."


def _target() -> Path:
    if os.environ.get(_FORWARDED):
        raise ValueError(_ERROR)
    override = os.environ.get("PDF2ZH_NATIVE_EXE")
    if override:
        path = Path(override)
    elif os.name == "nt":
        # Older versions of shutil.which search the working directory on
        # Windows. A PDF's folder must never select the CLI executable.
        path = next(
            (
                candidate
                for folder in os.get_exec_path()
                if (candidate := Path(folder.strip('"')) / "pdf2zh.exe").is_absolute()
                and candidate.is_file()
            ),
            None,
        )
    else:
        found = shutil.which("pdf2zh")
        path = Path(found).resolve() if found else None
    if not path or not path.is_absolute():
        raise ValueError(_ERROR)
    path = path.resolve(strict=True)
    launcher = Path(sys.argv[0])
    if (
        not path.is_file()
        or path.stem.casefold() in {"pdf2zh2", "pdf2zh_next"}
        or (launcher.is_file() and launcher.samefile(path))
        or (os.name == "nt" and path.suffix.casefold() != ".exe")
    ):
        raise ValueError(_ERROR)
    return path


def portable_web(root: Path) -> int:
    """Launch the checked-in Web entry points with portable data defaults."""
    if not os.environ.get("PDF2ZH_NATIVE_EXE"):
        binary = "pdf2zh.exe" if os.name == "nt" else "pdf2zh"
        target = root / "desktop/RustHost/target"
        for folder in (root, target / "release", target / "debug"):
            if (folder / binary).is_file():
                os.environ["PDF2ZH_NATIVE_EXE"] = str(folder / binary)
                break
        else:
            print(
                "请先构建 Rust 版或设置 PDF2ZH_NATIVE_EXE。参见 build/rust-distribution.md。",
                file=sys.stderr,
            )
            return 1
    os.environ.setdefault("PDF2ZH_HOME", str(root / "home"))
    os.environ.setdefault("PDF2ZH_LEGACY_ROOT", str(root))
    return cli(["--gui", *sys.argv[1:]])


def cli(args=None, *, _replace_process=True) -> int:
    """Keep argv, working directory, standard streams and CLI environment."""
    try:
        path = _target()
        argv = [str(path), *(sys.argv[1:] if args is None else args)]
        environment = os.environ.copy()
        environment.pop("PDF2ZH_NATIVE_EXE", None)
        environment[_FORWARDED] = "1"
        if os.name != "nt" and _replace_process:
            os.execve(path, argv, environment)
        # The Windows CRT exec family can lose quoting around arguments
        # with spaces. Imported run_server() callers also need their Python
        # process back when the server exits.
        with subprocess.Popen(argv, env=environment) as child:
            try:
                return child.wait()
            except KeyboardInterrupt:
                # Both processes receive Ctrl+C. Let Rust reap its worker.
                return child.wait()
    except (OSError, RuntimeError, ValueError):
        print(_ERROR, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(cli())
