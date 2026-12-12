__version__ = "2.9.0"
__author__ = "Byaidu, awwaawwa"
__license__ = "AGPL-3.0"
__maintainer__ = "awwaawwa"
__email__ = "aw@funstory.ai"

__all__ = [
    "SettingsModel",
    "BasicSettings",
    "OpenAISettings",
    "BingSettings",
    "GoogleSettings",
    "DeepLSettings",
    "DeepSeekSettings",
    "OllamaSettings",
    "XinferenceSettings",
    "AzureOpenAISettings",
    "ModelScopeSettings",
    "ZhipuSettings",
    "SiliconFlowSettings",
    "TencentSettings",
    "GeminiSettings",
    "AzureSettings",
    "AnythingLLMSettings",
    "DifySettings",
    "GrokSettings",
    "GroqSettings",
    "QwenMtSettings",
    "PDFSettings",
    "TranslationSettings",
    "WatermarkOutputMode",
    "do_translate_file_async",
    "do_translate_file",
    "do_translate_async_stream",
    "create_babeldoc_config",
    "ConfigManager",
    "ClaudeCodeSettings",
]


def __getattr__(name):
    # A Windows PDF save child only imports desktop.pdf_operations. Defer
    # configuration and translation imports until a public export is used.
    if name not in __all__:
        raise AttributeError(name)
    from importlib import import_module

    module = "pdf2zh_next.config"
    if name in {
        "create_babeldoc_config",
        "do_translate_async_stream",
        "do_translate_file",
        "do_translate_file_async",
    }:
        module = "pdf2zh_next.high_level"
    value = getattr(import_module(module), name)
    globals()[name] = value
    return value


def __dir__():
    return sorted(set(globals()).union(__all__))
