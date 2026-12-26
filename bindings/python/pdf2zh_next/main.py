"""Keep the historical Python callable while console scripts start directly."""

from _pdf2zh_native_cli import cli as _cli

__all__ = ["cli"]


def cli(args=None):
    """Allow embedded callers to catch SystemExit and run finally blocks."""
    raise SystemExit(_cli(args, _replace_process=False))


if __name__ == "__main__":
    raise SystemExit(_cli())
