"""Compatibility entry point for the native local Web UI."""

from pathlib import Path
from runpy import run_path


def main() -> int:
    root = Path(__file__).resolve().parent
    forward = run_path(str(root / "bindings/python/_pdf2zh_native_cli.py"))
    return forward["portable_web"](root)


if __name__ == "__main__":
    raise SystemExit(main())
