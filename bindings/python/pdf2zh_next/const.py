"""Configuration paths for the optional native client."""

import os
from pathlib import Path

from . import __version__

__major_version__ = __version__.split(".", 1)[0]
__config_file_version__ = "3"


def _config_root() -> Path:
    # Match the native CLI's explicit data root. ConfigManager can also run
    # without an executable, so don't search PATH or infer a desktop profile.
    home = os.environ.get("PDF2ZH_HOME")
    if not home:
        return Path.home()
    root = Path(home)
    if not root.is_absolute():
        raise ValueError("PDF2ZH_HOME must be an absolute path")
    return root


DEFAULT_CONFIG_DIR = _config_root() / ".config" / "pdf2zh"
DEFAULT_CONFIG_FILE = DEFAULT_CONFIG_DIR / f"config.v{__config_file_version__}.toml"
WRITE_TEMP_CONFIG_FILE = (
    DEFAULT_CONFIG_DIR / f"config.v{__config_file_version__}.temp.toml"
)
VERSION_DEFAULT_CONFIG_DIR = DEFAULT_CONFIG_DIR / "default"
VERSION_DEFAULT_CONFIG_DIR.mkdir(parents=True, exist_ok=True)
VERSION_DEFAULT_CONFIG_FILE = VERSION_DEFAULT_CONFIG_DIR / f"{__version__}.toml"
