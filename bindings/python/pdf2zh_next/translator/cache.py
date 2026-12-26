"""SQLite cache for user-defined Python callbacks in the optional client.

Built-in translators use the Rust service and its own cache. Loading the
client creates no database. A custom callback opens a short-lived connection
only during a lookup or write, so there is no connection per model thread.
"""

import hashlib
import json
import os
import sqlite3
import tempfile
import threading
from contextlib import closing, contextmanager
from pathlib import Path

_lock = threading.Lock()
_testing = None


def _path():
    if _testing is not None:
        return Path(_testing.name) / "test.db"
    home = Path(os.environ.get("PDF2ZH_HOME") or Path.home())
    if not home.is_absolute():
        home = Path.home()
    return home / ".cache" / "pdf2zh" / "python-plugins.v1.db"


@contextmanager
def _connection():
    path = _path()
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    if any(
        Path(str(path) + suffix).is_symlink()
        for suffix in ("", "-journal", "-wal", "-shm")
    ):
        raise OSError("Unsafe plugin cache path")
    try:
        os.close(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
    except FileExistsError:
        pass
    with closing(sqlite3.connect(path, timeout=1)) as conn:
        conn.execute("PRAGMA cache_size=-512")
        conn.execute("PRAGMA trusted_schema=OFF")
        conn.execute(
            "CREATE TABLE IF NOT EXISTS reply ("
            " id INTEGER PRIMARY KEY, key BLOB UNIQUE NOT NULL, text TEXT NOT NULL)"
        )
        yield conn


def init_db(remove_exists=False):
    """Initialize or clear only the optional plugin cache."""
    with _lock, _connection() as conn, conn:
        if remove_exists:
            conn.execute("DELETE FROM reply")


def init_test_db():
    """Switch to an isolated directory until clean_test_db is called."""
    global _testing
    with _lock:
        if _testing is not None:
            raise RuntimeError("A test cache is already active")
        _testing = tempfile.TemporaryDirectory(prefix="pdf2zh-test-")
        return _testing


def clean_test_db(test_db):
    global _testing
    with _lock:
        if test_db is None or _testing is not test_db:
            raise ValueError("Unknown test cache")
        _testing = None
        test_db.cleanup()


class TranslationCache:
    def __init__(
        self, translate_engine: str, translate_engine_params: dict | None = None
    ):
        self.translate_engine = translate_engine
        self.replace_params(translate_engine_params)

    def replace_params(self, params=None):
        self.params = {} if params is None else params
        self.translate_engine_params = json.dumps(self.params, sort_keys=True)

    def update_params(self, params=None):
        if params is not None:
            self.params.update(params)
        self.replace_params(self.params)

    def add_params(self, k, v):
        self.update_params({k: v})

    def _key(self, text):
        # Keep original prompts, engine parameters and credentials out of SQL.
        namespace = json.dumps([self.translate_engine, self.translate_engine_params])
        digest = hashlib.sha256(namespace.encode("ascii") + b"\0")
        digest.update(text.encode())
        return digest.digest()

    def get(self, original_text: str) -> str | None:
        if not isinstance(original_text, str):
            return None
        try:
            with _lock:
                if not _path().is_file():
                    return None
                with _connection() as conn:
                    row = conn.execute(
                        "SELECT text FROM reply WHERE key=?",
                        (self._key(original_text),),
                    ).fetchone()
                    return row[0] if row else None
        except (OSError, sqlite3.Error):
            return None

    def set(self, original_text: str, translation: str):
        if not isinstance(original_text, str) or not isinstance(translation, str):
            return
        try:
            with _lock, _connection() as conn, conn:
                row = conn.execute(
                    "INSERT OR REPLACE INTO reply(key, text) VALUES(?, ?)",
                    (self._key(original_text), translation),
                )
                if row.lastrowid % 256 == 0:
                    conn.execute(
                        "DELETE FROM reply WHERE id<=?", (row.lastrowid - 65536,)
                    )
        except (OSError, sqlite3.Error):
            # Disk pressure and read-only homes must not discard a translation.
            pass
