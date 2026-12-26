"""Integration check of the optional native Python wheel.

Install the wheel into a clean interpreter; append --legacy for an environment
also containing BabelDOC 0.6.2 with its assets available under HOME.
Use --profiles to test every raw and validated provider configuration.
"""

import argparse
import json
import os
import re
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import suppress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch


class Endpoint(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = payload["messages"][-1]["content"]
        marker = re.search("batch-number-([0-9]+)", prompt)
        channel = self.path.split("/")[1]
        assert self.headers["Authorization"] == "Bearer test-" + channel
        self.server.calls.append((channel, prompt))
        if marker:
            number = int(marker[1])
            time.sleep((8 - number % 8) / 50)
            output = f"译文{number}"
        elif "json-mode-sample" in prompt:
            if payload.get("response_format") == {"type": "json_object"}:
                output = '{"value":"译文"}'
            else:
                output = "纯文本"
        elif "trigger-slow" in prompt:
            self.server.slow.set()
            self.server.release.wait(30)
            output = "超时"
        elif channel == "terms" and "term-provider plain text" in prompt:
            output = "术语引擎普通译文"
        elif channel == "terms":
            output = '[{"src":"boundary condition","tgt":"边界条件"}]'
        else:
            output = "这是译文。"
        response = json.dumps(
            {
                "id": "test",
                "model": payload["model"],
                "choices": [
                    {
                        "index": 0,
                        "message": {"role": "assistant", "content": output},
                        "finish_reason": "stop",
                    }
                ],
                "usage": {
                    "prompt_tokens": 12,
                    "completion_tokens": 4,
                    "total_tokens": 16,
                },
            }
        ).encode()
        with suppress(OSError):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)


def check_translator_factories(api, settings, server):
    from pdf2zh_next import translator
    from pdf2zh_next.config.translate_engine_model import TranslateEngineSettingError
    from pdf2zh_next.translator.base_rate_limiter import BaseRateLimiter
    from pdf2zh_next.translator.base_translator import BaseTranslator
    from pdf2zh_next.translator.rate_limiter.qps_rate_limiter import QPSRateLimiter
    from pdf2zh_next.translator.utils import (
        get_rate_limiter,
        get_term_translator,
        get_translator,
    )

    expected = (
        BaseRateLimiter,
        BaseTranslator,
        QPSRateLimiter,
        get_rate_limiter,
        get_term_translator,
        get_translator,
    )
    assert set(translator.__all__) == {item.__name__ for item in expected}
    for item in expected:
        assert getattr(translator, item.__name__) is item
    assert get_rate_limiter(None) is get_rate_limiter(0) is get_rate_limiter(-1) is None
    limiter = get_rate_limiter(4)
    assert isinstance(limiter, QPSRateLimiter)
    assert isinstance(limiter, BaseRateLimiter)
    limiter.set_max_qps(8)
    assert limiter.max_qps == 8 and limiter.min_interval == 0.125

    class Example(BaseTranslator):
        def do_translate(self, text, rate_limit_params=None):
            return text, rate_limit_params

    plugin = Example(settings, limiter)
    assert plugin.translate("sample", rate_limit_params={"a": 1}) == (
        "sample",
        {"a": 1},
    )
    assert plugin.get_formular_placeholder(4)[0] == "{v4}"
    assert plugin.translate_call_count == 1

    missing = api.SettingsModel(translate_engine_settings=api.GoogleSettings())
    assert get_term_translator(missing) is None
    missing.translation.glossaries = "unsupported.csv"
    try:
        get_translator(missing)
    except TranslateEngineSettingError:
        pass
    else:
        raise AssertionError("a plain translator accepted a glossary")

    profile = settings.model_copy(deep=True)
    profile.translation.no_auto_extract_glossary = True
    profile.translation.term_qps = 9
    profile.translation.term_pool_max_workers = 2
    original = profile.model_dump(mode="json")
    before = len(server.calls)
    with get_term_translator(profile) as terms:
        with get_translator(profile) as body:
            for provider in (body, terms):
                assert isinstance(provider, api.NativeTranslator)
                assert isinstance(provider, BaseTranslator)
                assert provider.do_llm_translate(None) is None
            assert len(server.calls) == before
            assert body.translate("A factory call.") == "这是译文。"
            assert body.translate("A factory call.") == "这是译文。"
            assert body.translate_cache_call_count == 1
            assert body.token_count.value == 16
        # Closing the body translator must not invalidate the term factory.
        answer = terms.llm_translate(
            "Extract terms for the old factory.",
            rate_limit_params={"request_json_mode": True},
        )
        assert json.loads(answer) == [{"src": "boundary condition", "tgt": "边界条件"}]
        assert terms.token_count.value == 16
        assert terms.translate("term-provider plain text") == "术语引擎普通译文"
        assert terms.translate("term-provider plain text") == "术语引擎普通译文"
        assert terms.token_count.value == 32
        assert terms.translate_cache_call_count == 1
    assert [channel for channel, _ in server.calls[before:]] == [
        "body",
        "terms",
        "terms",
    ]
    assert server.calls[-2][1] == "Extract terms for the old factory."
    assert server.calls[-1][1].endswith("term-provider plain text")
    assert server.calls[-1][1] != "term-provider plain text"
    assert profile.model_dump(mode="json") == original
    assert not {
        "babeldoc",
        "gradio",
        "openai",
        "peewee",
        "pymupdf",
        "onnxruntime",
    }.intersection(sys.modules)


def check_profiles():
    """Probe all registered capabilities without sending any provider text."""
    import pdf2zh_next as api
    from pdf2zh_next.config.translate_engine_model import TRANSLATION_ENGINE_METADATA

    assert len(TRANSLATION_ENGINE_METADATA) == 24
    for item in TRANSLATION_ENGINE_METADATA:
        service = item.translate_engine_type
        fields = {}
        for key, field in item.setting_model_type.model_fields.items():
            if key.endswith(("_key", "_apikey", "_secret_id")):
                fields[key] = "fixture-never-send"
            elif key.endswith(("_url", "_host", "_endpoint")):
                fields[key] = "http://127.0.0.1:9/test"
            elif key.endswith("_model") and not field.default:
                fields[key] = "test-model"
            elif key in {"clitranslator_command", "claude_code_path"}:
                fields[key] = "nonexistent-fixture-command"
        settings = api.SettingsModel(
            translate_engine_settings=item.setting_model_type(**fields)
        )
        settings.translation.ignore_cache = True
        settings.translation.qps = 1
        settings.translation.pool_max_workers = 1
        settings.translation.term_pool_max_workers = 1
        for validate in (False, True):
            if validate:
                settings.validate_settings()
            with api.NativeTranslator(settings) as tr:
                try:
                    assert tr.llm_translate(None) is None
                    prompt = True
                except NotImplementedError:
                    prompt = False
                assert prompt == item.support_llm, service
                assert tr._connection.terms == item.support_llm, service
                assert tr._connection.term_text == item.support_llm, service
                assert not tr.token_count.value and not tr.translate_call_count, service
    print("Checked all 24 providers before and after Python validation.")


def check_openai_sdk_endpoint_cache(api, server):
    """Same service, language, model and prompt, two loopback gateway paths."""
    from pdf2zh_next._protocol import native_settings

    calls = len(server.calls)
    for name in ("body", "body", "terms"):
        gateway = f"http://127.0.0.1:{server.server_port}/{name}/v1"
        settings = api.SettingsModel(
            translate_engine_settings=api.OpenAISettings(openai_api_key="test-" + name)
        )
        with patch.dict(os.environ, OPENAI_BASE_URL=gateway):
            engine = native_settings(settings)["translate_engine_settings"]
            assert engine["openai_base_url"] == gateway
            with api.NativeTranslator(settings) as tr:
                result = tr.translate("same source for two gateway paths")
                if name == "body":
                    assert result == "这是译文。"
                else:
                    assert json.loads(result)[0]["tgt"] == "边界条件"
    assert [name for name, _ in server.calls[calls:]] == ["body", "terms"]


def check_manual_legacy_terms(api, settings, source, server):
    """Manual BabelDOC calls retain the independent route when automation is off."""
    disabled = settings.model_copy(deep=True)
    disabled.translation.no_auto_extract_glossary = True
    disabled.translation.ignore_cache = True
    before = len(server.calls)
    with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as terms_server:
        terms_server.calls = []
        threading.Thread(target=terms_server.serve_forever, daemon=True).start()
        try:
            disabled.term_extraction_engine_settings.openai_compatible_base_url = (
                f"http://127.0.0.1:{terms_server.server_port}/terms/v1"
            )
            original = disabled.model_dump(mode="json")
            request = api.create_native_request(disabled, source)
            assert request["settings"]["term_extraction_engine_settings"] is None
            assert "test-terms" not in str(request)
            config = api.create_babeldoc_config(disabled, source)
            try:
                assert not config.auto_extract_glossary
                assert len(server.calls) == before and not terms_server.calls
                body = config.translator
                terms = config.get_term_extraction_translator()
                assert terms is not body and terms._connection is body._connection
                assert body.translate("The body only.") == "这是译文。"
                assert not terms_server.calls
                prompt = "Extract terms manually."
                assert json.loads(terms.llm_translate(prompt))[0]["tgt"] == "边界条件"
                assert terms.translate("term-provider plain text") == "术语引擎普通译文"
                assert terms_server.calls[0] == ("terms", prompt)
                assert len(terms_server.calls) == 2
                assert len(server.calls) == before + 1
                assert body.token_count.value == 16 and terms.token_count.value == 32
                assert disabled.model_dump(mode="json") == original
            finally:
                config.translator.close()
                config.cleanup_temp_files()
        finally:
            terms_server.shutdown()


def exercise(server, tmp, legacy):
    import pdf2zh_next as api

    for name in api.__all__:
        getattr(api, name)
    assert not {"gradio", "pymupdf", "babeldoc", "onnxruntime"}.intersection(
        sys.modules
    )

    def channel(name):
        return api.OpenAICompatibleSettings(
            openai_compatible_base_url=f"http://127.0.0.1:{server.server_port}/{name}/v1",
            openai_compatible_model=name + "-example",
            openai_compatible_api_key="test-" + name,
            openai_compatible_enable_json_mode=True,
        )

    settings = api.SettingsModel(
        translate_engine_settings=channel("body"),
        term_extraction_engine_settings=channel("terms"),
    )
    settings.translation.qps = 32
    settings.translation.pool_max_workers = 8
    settings.translation.output = str(tmp)
    settings.translation.lang_out = "zh-CN"
    with api.NativeTranslator(settings) as native:
        assert native.do_llm_translate(None) is None and not server.calls
        assert "test-body" not in str(native)
        assert native.get_formular_placeholder(1)[0] == "{v1}"
        with ThreadPoolExecutor(8) as pool:
            translated = list(
                pool.map(native.translate, [f"batch-number-{i}" for i in range(16)])
            )
        assert translated == [f"译文{i}" for i in range(16)], translated
        assert native.token_count.value == 16 * 16, native.token_count.value
        assert all(pair[0] == "body" for pair in server.calls)
        assert native.translate("batch-number-1") == "译文1"
        assert len(server.calls) == 16
        assert native.translate("batch-number-1", ignore_cache=True) == "译文1"
        assert len(server.calls) == 17
        assert native.translate_cache_call_count == 1
        assert native.translate_coalesced_call_count == 0
        with ThreadPoolExecutor(8) as pool:
            repeated = list(pool.map(native.translate, ["batch-number-24"] * 8))
        assert repeated == ["译文24"] * 8
        assert len(server.calls) == 18
        # Later arrivals can reach SQLite after the first request has finished.
        hits = native.translate_cache_call_count
        merged = native.translate_coalesced_call_count
        assert hits + merged == 8
        assert native.translate("batch-number-24") == "译文24"
        assert native.translate_cache_call_count == hits + 1
        assert native.translate_coalesced_call_count == merged
        flags = {"request_json_mode": True}
        assert native.translate("json-mode-sample") == "纯文本"
        for _ in range(2):
            value = native.translate("json-mode-sample", rate_limit_params=flags)
            assert json.loads(value) == {"value": "译文"}
        assert len(server.calls) == 20
        # Same channel and prompt, but with an additional client cache scope.
        # The parameter and its digest should neither reach the model nor
        # modify the unscoped key in a second connection.
        for version in [1, 1, 2, 1]:
            native.add_cache_impact_parameters("private-setting", {"version": version})
            assert native.translate("batch-number-1") == "译文1"
        assert len(server.calls) == 22
        assert server.calls[-1] == server.calls[-2]
        assert "private-setting" not in server.calls[-1][1]
        with api.NativeTranslator(settings) as fresh:
            assert fresh.translate("batch-number-1") == "译文1"
            assert fresh.translate_cache_call_count == 1
            assert len(server.calls) == 22
        with ThreadPoolExecutor(1) as pool:
            future = pool.submit(native.translate, "trigger-slow")
            try:
                assert server.slow.wait(30)
                start = time.monotonic()
                native.close()
                assert time.monotonic() - start < 8
                try:
                    future.result(timeout=10)
                except api.TranslationError:
                    pass
                else:
                    raise AssertionError("provider remained active after close")
            finally:
                server.release.set()
    assert "babeldoc" not in sys.modules
    check_translator_factories(api, settings, server)
    check_openai_sdk_endpoint_cache(api, server)
    if legacy:
        import pymupdf
        from babeldoc.format.pdf.translation_config import (
            TranslationConfig,
            WatermarkOutputMode,
        )

        source = tmp / "旧版接口.pdf"
        with pymupdf.open() as doc:
            doc.new_page().insert_text(
                (60, 60), "A boundary condition for a physical experiment."
            )
            doc.save(source)
        settings.pdf.watermark_output_mode = "both"
        settings.pdf.max_pages_per_part = 2
        settings.pdf.no_merge_alternating_line_numbers = True
        settings.pdf.no_remove_non_formula_lines = True
        settings.translation.no_auto_extract_glossary = False
        settings.pdf.translate_table_text = False
        config = api.create_babeldoc_config(settings, source)
        try:
            assert isinstance(config, TranslationConfig)
            assert config.watermark_output_mode == WatermarkOutputMode.Both
            assert config.split_strategy is not None
            assert (
                not config.merge_alternating_line_numbers
                and not config.remove_non_formula_lines
            )
            assert config.auto_extract_glossary
            assert config.translator.translate("An experiment.") == "这是译文。"
            terms = config.term_extraction_translator.llm_translate(
                "Extract the scientific terms.",
                rate_limit_params={"request_json_mode": True},
            )
            assert json.loads(terms)[0]["tgt"] == "边界条件"
            assert server.calls[-1][0] == "terms"
            assert config.term_extraction_translator.token_count.value == 16
        finally:
            config.translator.close()
            config.cleanup_temp_files()
        check_manual_legacy_terms(api, settings, source, server)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", required=True, type=Path)
    ap.add_argument("--legacy", action="store_true")
    ap.add_argument("--profiles", action="store_true")
    args = ap.parse_args()
    with (
        tempfile.TemporaryDirectory() as workspace,
        ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as server,
    ):
        server.calls = []
        server.slow = threading.Event()
        server.release = threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            os.environ.update(
                NO_PROXY="127.0.0.1,localhost",
                PDF2ZH_HOME=workspace,
                PDF2ZH_NATIVE_EXE=str(args.bin.resolve(strict=True)),
                HTTP_PROXY="http://127.0.0.1:9",
                HTTPS_PROXY="http://127.0.0.1:9",
                ALL_PROXY="http://127.0.0.1:9",
            )
            if args.profiles:
                check_profiles()
                assert not server.calls
            exercise(server, Path(workspace), args.legacy)
        finally:
            server.release.set()
            server.shutdown()
    print(
        "Checked translator imports, Rust factories, cache, concurrency and shutdown.",
        "BabelDOC adapter included." if args.legacy else "",
    )


if __name__ == "__main__":
    main()
