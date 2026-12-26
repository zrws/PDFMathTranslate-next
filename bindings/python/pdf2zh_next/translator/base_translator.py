"""Lightweight interface for code annotated with the old translator base."""

from abc import ABC, abstractmethod
from typing import ClassVar

from ..native_translator import NativeTranslator
from .base_rate_limiter import BaseRateLimiter


class BaseTranslator(ABC):
    """Common API without the old desktop, provider SDKs or cache database.

    The built-in factories return NativeTranslator, a virtual subclass. An
    application may still provide its own do_translate implementation. Such
    callbacks own their cache, while native requests use the Rust cache.
    """

    name = "base"
    lang_map: ClassVar[dict[str, str]] = {}

    def __init__(self, settings, rate_limiter: BaseRateLimiter | None = None):
        tr = settings.translation
        self.lang_in = self.lang_map.get(tr.lang_in.lower(), tr.lang_in)
        self.lang_out = self.lang_map.get(tr.lang_out.lower(), tr.lang_out)
        self.ignore_cache = tr.ignore_cache
        self.rate_limiter = rate_limiter
        self.translate_call_count = 0
        self.translate_cache_call_count = 0

    def _invoke(self, method, text, params):
        self.translate_call_count += 1
        if self.rate_limiter is not None:
            self.rate_limiter.wait(params)
        return method(text, params)

    def translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._invoke(self.do_translate, text, rate_limit_params)

    def llm_translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._invoke(self.do_llm_translate, text, rate_limit_params)

    @abstractmethod
    def do_translate(self, text, rate_limit_params=None):
        raise NotImplementedError

    def do_llm_translate(self, text, rate_limit_params=None):
        raise NotImplementedError

    __str__ = NativeTranslator.__str__
    health_check = NativeTranslator.health_check
    prompt = NativeTranslator.prompt
    _remove_cot_content = NativeTranslator._remove_cot_content
    get_formular_placeholder = NativeTranslator.get_formular_placeholder
    get_rich_text_left_placeholder = NativeTranslator.get_rich_text_left_placeholder
    get_rich_text_right_placeholder = NativeTranslator.get_rich_text_right_placeholder


BaseTranslator.register(NativeTranslator)
