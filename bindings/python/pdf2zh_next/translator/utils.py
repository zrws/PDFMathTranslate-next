"""Public translator factories. The native worker owns routing and rate limits."""

from ..config.model import SettingsModel
from ..config.translate_engine_model import (
    TRANSLATION_ENGINE_METADATA_MAP,
    TranslateEngineSettingError,
)
from ..native_translator import NativeTranslator
from .base_rate_limiter import BaseRateLimiter
from .base_translator import BaseTranslator
from .rate_limiter.qps_rate_limiter import QPSRateLimiter


def get_rate_limiter(qps: int | None) -> BaseRateLimiter | None:
    """Return the standalone limiter used by legacy application code."""
    return QPSRateLimiter(qps) if qps and qps > 0 else None


def _native(settings: SettingsModel, *, terms: bool) -> NativeTranslator:
    engine = (
        settings.term_extraction_engine_settings
        if terms
        else settings.translate_engine_settings
    )
    if engine is None:
        raise TranslateEngineSettingError("A translation engine is required.")
    meta = TRANSLATION_ENGINE_METADATA_MAP.get(engine.translate_engine_type)
    if meta is None or not isinstance(engine, meta.setting_model_type):
        raise TranslateEngineSettingError("Unsupported translation engine.")
    if not meta.support_llm and (terms or settings.translation.glossaries):
        raise TranslateEngineSettingError(
            f"{engine.translate_engine_type} does not support glossary. "
            "Please choose a different translator or remove the glossary."
        )

    # Each factory owns one process. Pass only its provider credentials, even
    # when the caller configured both engines. An explicit term request works
    # independently of the automatic-extraction switch for whole documents.
    tr = settings.translation.model_copy(update={"no_auto_extract_glossary": not terms})
    local = settings.model_copy(
        update={
            "translation": tr,
            "translate_engine_settings": engine,
            "term_extraction_engine_settings": None,
        }
    )
    return NativeTranslator(local, _terms=terms)


def get_translator(settings: SettingsModel) -> BaseTranslator:
    """Open the main translator without issuing a paid health check."""
    return _native(settings, terms=False)


def get_term_translator(settings: SettingsModel) -> BaseTranslator | None:
    """Open the configured terminology provider, or return None when unset."""
    if settings.term_extraction_engine_settings is None:
        return None
    return _native(settings, terms=True)
