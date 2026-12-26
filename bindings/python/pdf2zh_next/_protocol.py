"""Bounded JSON requests shared by the two native subprocess interfaces."""

import json
import os
from urllib.parse import urlsplit

from .config.translate_engine_model import (
    AzureOpenAISettings,
    DeepSeekSettings,
    OpenAISettings,
)

MAX_FRAME = 16 * 1024 * 1024


def encoded(value):
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()
    if len(data) >= MAX_FRAME:  # the line terminator counts toward the limit
        raise ValueError("The native request exceeds 16 MiB")
    return data + b"\n"


def _sdk_endpoint(variable):
    """Resolve the old SDK default before Rust selects a cache namespace."""
    value = os.environ.get(variable)
    if value is None:
        return None
    try:
        url = urlsplit(value)
        if (
            url.scheme in {"http", "https"}
            and url.hostname
            and url.username is None
            and url.password is None
            and url.port != 0
            and not any(c in value for c in "\\?#")
            and not any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in value)
        ):
            return value
    except ValueError:
        pass
    # Never log a rejected URL or silently send a proxy key to the default host.
    raise ValueError(
        f"Invalid {variable}. Use an HTTP(S) endpoint without credentials."
    )


def native_settings(settings):
    # Batch callers may configure thousands of files. Each request carries
    # exactly one path outside the model, and text requests carry none.
    model = settings.model_dump(mode="json", exclude={"basic": {"input_files"}})
    model["basic"]["input_files"] = []
    for key in ("translate_engine_settings", "term_extraction_engine_settings"):
        if (
            key == "term_extraction_engine_settings"
            and settings.translation.no_auto_extract_glossary
        ):
            # A disabled document route must not validate or transmit stale
            # credentials. Explicit translator factories opt in separately.
            model[key] = None
            continue
        engine = getattr(settings, key)
        extra = getattr(engine, "_openai_extra_body", None)
        if not extra:
            # Each SDK has its own fallback. Never redirect an explicit
            # gateway or pass another provider's key to an environment URL.
            if isinstance(engine, OpenAISettings) and engine.openai_base_url is None:
                model[key]["openai_base_url"] = _sdk_endpoint("OPENAI_BASE_URL")
            elif (
                isinstance(engine, AzureOpenAISettings)
                and engine.azure_openai_base_url is None
            ):
                model[key]["azure_openai_base_url"] = _sdk_endpoint(
                    "AZURE_OPENAI_ENDPOINT"
                )
            continue
        # SettingsModel.validate_settings transforms DeepSeek into OpenAI,
        # whose Pydantic private thinking flags disappear from model_dump.
        # Restore only a lossless match for that exact public transformation.
        # A user-selected proxy must never be redirected to another host.
        for mode in ("enabled", "disabled"):
            if extra != {"thinking": {"type": mode}}:
                continue
            original = DeepSeekSettings(
                deepseek_api_key=engine.openai_api_key,
                deepseek_model=engine.openai_model,
                deepseek_enable_json_mode=engine.openai_enable_json_mode,
                deepseek_thinking_mode=mode,
                deepseek_reasoning_effort=engine.openai_reasoning_effort,
            )
            if original.transform() == engine:
                model[key] = original.model_dump(mode="json")
                break
        else:
            raise ValueError(
                "Cannot safely forward private OpenAI options. "
                "Use the original provider settings with their intended endpoint."
            )
    return model
