"""Bounded JSON requests shared by the two native subprocess interfaces."""

import json

from .config.translate_engine_model import DeepSeekSettings

MAX_FRAME = 16 * 1024 * 1024


def encoded(value):
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()
    if len(data) >= MAX_FRAME:  # the line terminator counts toward the limit
        raise ValueError("The native request exceeds 16 MiB")
    return data + b"\n"


def native_settings(settings):
    # Batch callers may configure thousands of files. Each request carries
    # exactly one path outside the model, and text requests carry none.
    model = settings.model_dump(mode="json", exclude={"basic": {"input_files"}})
    model["basic"]["input_files"] = []
    for key in ("translate_engine_settings", "term_extraction_engine_settings"):
        engine = getattr(settings, key)
        extra = getattr(engine, "_openai_extra_body", None)
        if not extra:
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
