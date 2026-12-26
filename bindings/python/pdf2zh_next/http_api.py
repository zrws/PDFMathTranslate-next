"""Run the original local Web entry point using the Rust HTTP server."""

import argparse

from _pdf2zh_native_cli import cli as _cli

__all__ = ["app", "main", "run_server"]


def _arguments(port: int, host: str) -> list[str]:
    # The native listener and Host/Origin checks both use this exact address.
    if host != "127.0.0.1":
        raise ValueError(
            "The local Web UI requires 127.0.0.1. For remote access use "
            "pdf2zh --gui --share --auth-file with a configured HTTPS proxy or tunnel."
        )
    if type(port) is not int or not 0 <= port <= 65535:
        raise ValueError("The server port must be an integer between 0 and 65535.")
    return ["--gui", "--share=false", "--server-port", str(port)]


async def app(scope, receive, send):
    """Local ASGI 3 compatibility entry point for Uvicorn with lifespan enabled."""
    from ._web_asgi import application

    await application(scope, receive, send, _arguments(0, "127.0.0.1"))


def run_server(port: int = 7860, host: str = "127.0.0.1") -> None:
    """Serve locally until shutdown. Port zero selects an available port."""
    status = _cli(_arguments(port, host), _replace_process=False)
    if status:
        raise RuntimeError(f"The Rust Web UI exited with status {status}.")


def main() -> int:
    parser = argparse.ArgumentParser(description="PDFMathTranslate local Web UI")
    parser.add_argument("--server-port", "--port", dest="port", type=int, default=7860)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument(
        "--no-browser",
        action="store_true",
        help="Accepted for compatibility. The native server never opens a browser.",
    )
    args = parser.parse_args()
    try:
        command = _arguments(args.port, args.host)
    except ValueError as error:
        parser.error(str(error))
    return _cli(command, _replace_process=__name__ == "__main__")


if __name__ == "__main__":
    raise SystemExit(main())
