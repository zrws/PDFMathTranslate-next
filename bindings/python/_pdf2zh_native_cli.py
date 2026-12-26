"""Forward both legacy CLI names without importing the Python model stack."""

import os
import re
import subprocess
import sys
from pathlib import Path

_FORWARDED = "_PDF2ZH_CLI_FORWARDING"
_ERROR = "Set PDF2ZH_NATIVE_EXE to the absolute path of the native pdf2zh executable."


# Recognize the Rust CLI's --version text without launching each PATH entry
# or sending a candidate a document, credentials, or the caller's environment.
# This identifies the program family; it cannot authenticate a publisher.
_RUST_BANNER = re.compile(
    rb"pdf2zh-next [0-9]{1,10}\.[0-9]{1,10}\.[0-9]{1,10}(?:[-+][\w.+-]{1,64})? \(Rust\)"
)


def _rust_binary(path: Path) -> bool:
    if not path.is_file() or not os.access(path, os.X_OK):
        return False
    with path.open("rb") as stream:
        header = stream.read(4)
        if os.name == "nt":
            if not header.startswith(b"MZ"):
                return False
        elif header not in (
            b"\x7fELF",
            b"\xcf\xfa\xed\xfe",  # Mach-O
            b"\xca\xfe\xba\xbe",  # universal
            b"\xca\xfe\xba\xbf",
        ):
            return False
        tail = b""
        while block := stream.read(64 * 1024):
            data = tail + block
            if _RUST_BANNER.search(data):
                return True
            tail = data[-128:]
    return False


def _find_native(folders):
    name = "pdf2zh.exe" if os.name == "nt" else "pdf2zh"
    for folder in folders:
        path = Path(folder) / name
        if not path.is_absolute():
            continue
        try:
            resolved = path.resolve(strict=True)
            if _rust_binary(resolved):
                return resolved
        except (OSError, RuntimeError):
            # A missing file, inaccessible directory or broken link on PATH.
            continue
    return None


def _target() -> Path:
    if os.environ.get(_FORWARDED):
        raise ValueError(_ERROR)
    override = os.environ.get("PDF2ZH_NATIVE_EXE")
    if override:
        path = Path(override)
    else:
        # Both the old Python distribution and this service are named pdf2zh.
        path = _find_native(folder.strip('"') for folder in os.get_exec_path())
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
        target = root / "desktop/RustHost/target"
        native = _find_native((root, target / "release", target / "debug"))
        if native is not None:
            os.environ["PDF2ZH_NATIVE_EXE"] = str(native)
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
