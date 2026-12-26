"""Optional bindings for existing pdf2zh_next API consumers."""

__version__ = "2.11.0"
__license__ = "AGPL-3.0-only"

from . import config
from .high_level import (
    TranslateResult,
    TranslationError,
    create_babeldoc_config,
    create_native_request,
    do_translate_async_stream,
    do_translate_file,
    do_translate_file_async,
)
from .native_translator import NativeTranslator

# The legacy config initializer exposes only a subset of the registered
# settings classes. Keep both import paths backed by the same Pydantic types.
for _entry in config.TRANSLATION_ENGINE_METADATA:
    _setting = _entry.setting_model_type
    if _setting.__name__ not in config.__all__:
        setattr(config, _setting.__name__, _setting)
        config.__all__.append(_setting.__name__)

__all__ = [
    "NativeTranslator",
    "TranslateResult",
    "TranslationError",
    "create_babeldoc_config",
    "create_native_request",
    "do_translate_async_stream",
    "do_translate_file",
    "do_translate_file_async",
]
__all__.extend(config.__all__)


def __getattr__(name):
    if name == "translate_engine_model" or name in config.__all__:
        return getattr(config, name)
    raise AttributeError(name)


def __dir__():
    return sorted(set(globals()).union(__all__))
