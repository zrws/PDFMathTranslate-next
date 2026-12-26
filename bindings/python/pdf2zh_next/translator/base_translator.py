"""Lightweight interface for code annotated with the old translator base."""

import logging
import threading
from abc import ABC, abstractmethod
from concurrent.futures import Future
from typing import ClassVar

from ..native_translator import NativeTranslator
from .base_rate_limiter import BaseRateLimiter
from .cache import TranslationCache

logger = logging.getLogger(__name__)


class BaseTranslator(ABC):
    """Run a user callback with the legacy rate, cache and call interfaces.

    Built-in factories return NativeTranslator, a virtual subclass. Only
    user-defined Python extensions execute the methods in this class.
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
        self.cache = TranslationCache(
            self.name, {"lang_in": self.lang_in, "lang_out": self.lang_out}
        )
        self._inflight_lock = threading.Lock()
        self._inflight = {}

    def add_cache_impact_parameters(self, k, v):
        self.cache.add_params(k, v)

    def _request(self, method, text, params, cacheable):
        from ..desktop.call_history import translation_call
        from ..desktop.policy import request_budget

        if cacheable:
            try:
                result = self.cache.get(text)
            except Exception:  # noqa: BLE001 - extensions may replace the cache
                logger.debug("Plugin cache lookup failed")
            else:
                if result is not None:
                    with self._inflight_lock:
                        self.translate_cache_call_count += 1
                    return result
        if self.rate_limiter is not None:
            self.rate_limiter.wait(params)
        with request_budget(), translation_call(self, text):
            result = method(text, params)
        if cacheable:
            self.cache.set(text, result)
        return result

    def _invoke(self, operation, text, ignore_cache, params):
        with self._inflight_lock:
            self.translate_call_count += 1
        method = getattr(self, operation)
        if self.ignore_cache or ignore_cache or not isinstance(text, str):
            return self._request(method, text, params, False)
        try:
            flags = None if params is None else frozenset(params.items())
        except (TypeError, AttributeError):
            return self._request(method, text, params, True)

        key = (operation, text, flags)
        with self._inflight_lock:
            pending = self._inflight.get(key)
            first = pending is None
            if first:
                self._inflight[key] = pending = Future()
        if not first:
            return pending.result()
        # Coalesce from before cache lookup until the write is complete.
        # A retry after failure must get a fresh future.
        try:
            try:
                result = self._request(method, text, params, True)
            finally:
                with self._inflight_lock:
                    del self._inflight[key]
        except BaseException as exc:
            pending.set_exception(exc)
            raise
        pending.set_result(result)
        return result

    def translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._invoke("do_translate", text, ignore_cache, rate_limit_params)

    def llm_translate(self, text, ignore_cache=False, rate_limit_params=None):
        return self._invoke("do_llm_translate", text, ignore_cache, rate_limit_params)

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
