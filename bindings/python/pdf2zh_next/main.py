"""Keep the historical Python callable while console scripts start directly."""

from _pdf2zh_native_cli import cli

__all__ = ["cli"]

if __name__ == "__main__":
    raise SystemExit(cli())
