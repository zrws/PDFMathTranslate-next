"""Concurrent requests share one real model call, without changing SQLite keys."""
import threading
import unittest
from concurrent.futures import Future, ThreadPoolExecutor
from types import SimpleNamespace
from unittest.mock import Mock, patch

from pdf2zh_next.desktop import call_history
from pdf2zh_next.translator import base_translator


class Translator(base_translator.BaseTranslator):
    def __init__(self, ignore_cache=False):
        tr = SimpleNamespace(lang_in="en", lang_out="zh", ignore_cache=ignore_cache)
        super().__init__(SimpleNamespace(translation=tr), Mock())
        self.values = {}
        self.cache.get = Mock(side_effect=self.values.get)
        self.cache.set = Mock(side_effect=self.values.__setitem__)
        self.request = Mock(return_value="译文")

    def do_translate(self, text, rate_limit_params=None):
        return self.request("plain", text, rate_limit_params)

    def do_llm_translate(self, text, rate_limit_params=None):
        return self.request("prompt", text, rate_limit_params)


class InflightTests(unittest.TestCase):
    def setUp(self):
        self.calls = []
        sink = patch.object(call_history, "_emit", self.calls.append)
        sink.start()
        self.addCleanup(sink.stop)

    def run_shared(self, translator, error=False):
        # The owner returns only once the other seven threads have joined it.
        ready = threading.Barrier(8, timeout=10)

        class ObservedFuture(Future):
            def result(self, timeout=None):
                ready.wait()
                return super().result(timeout=10)

        def send(*args):
            ready.wait()
            if error:
                raise RuntimeError("test provider unavailable")
            return "译文"

        translator.request.side_effect = send
        with patch.object(base_translator, "Future", ObservedFuture):
            with ThreadPoolExecutor(max_workers=8) as pool:
                requests = [
                    pool.submit(
                        translator.llm_translate,
                        "repeat",
                        rate_limit_params=dict(items),
                    )
                    for items in (
                        [("paragraph_token_count", 0), ("request_json_mode", True)],
                        [("request_json_mode", True), ("paragraph_token_count", 0)],
                    ) * 4
                ]
                for request in requests:
                    if error:
                        with self.assertRaisesRegex(RuntimeError, "unavailable"):
                            request.result(timeout=15)
                    else:
                        self.assertEqual(request.result(timeout=15), "译文")
        self.assertFalse(translator._inflight)
        translator.rate_limiter.wait.assert_called_once()
        translator.request.assert_called_once()
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.calls[0]["status"], "error" if error else "ok")

    def test_identical_requests_and_existing_cache(self):
        translator = Translator()
        self.run_shared(translator)
        translator.cache.get.assert_called_once_with("repeat")
        translator.cache.set.assert_called_once_with("repeat", "译文")
        translator.request.side_effect = AssertionError("expected SQLite cache hit")
        self.assertEqual(translator.llm_translate("repeat"), "译文")
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(translator.translate_cache_call_count, 1)

    def test_failure_releases_followers_and_allows_retry(self):
        translator = Translator()
        self.run_shared(translator, error=True)
        translator.cache.set.assert_not_called()
        translator.request.side_effect = None
        self.assertEqual(translator.llm_translate("repeat"), "译文")
        self.assertEqual(len(self.calls), 2)

    def test_unrelated_requests_do_not_block_each_other(self):
        first, second = Translator(), Translator()
        actions = [
            lambda: first.translate("same"),
            lambda: first.llm_translate("same"),
            lambda: first.translate("other"),
            lambda: first.translate("same", rate_limit_params={"request_json_mode": True}),
            lambda: first.translate("same", rate_limit_params={"request_json_mode": False}),
            lambda: second.translate("same"),
            lambda: first.translate("same", rate_limit_params={"nested": [1]}),
            lambda: first.translate("same", rate_limit_params={"nested": [1]}),
        ]
        ready = threading.Barrier(len(actions), timeout=10)

        def send(method, text, params):
            ready.wait()
            return f"{method} {text} {params}"

        first.request.side_effect = second.request.side_effect = send
        with ThreadPoolExecutor(max_workers=len(actions)) as pool:
            results = [pool.submit(action) for action in actions]
            self.assertEqual(len({r.result(timeout=15) for r in results}), 6)
        self.assertEqual(len(self.calls), len(actions))

    def test_cache_bypass_and_health_checks_are_always_real(self):
        first, second = Translator(), Translator(ignore_cache=True)
        for translator in (first, second):
            translator.values["Hello"] = "cached"
            ready = threading.Barrier(4, timeout=10)
            translator.request.side_effect = lambda *args: (ready.wait(), "real")[1]
            with ThreadPoolExecutor(max_workers=4) as pool:
                requests = [
                    pool.submit(translator.health_check),
                    pool.submit(translator.health_check),
                    pool.submit(translator.translate, "Hello", not translator.ignore_cache),
                    pool.submit(translator.translate, "Hello", not translator.ignore_cache),
                ]
                self.assertTrue(all(r.result(timeout=15) == "real" for r in requests))
            translator.cache.get.assert_not_called()
            translator.cache.set.assert_not_called()
            self.assertFalse(translator._inflight)
        self.assertEqual(len(self.calls), 8)
