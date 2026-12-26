"""Offline subprocess protocol, failure handling and memory tests for the wheel.

Run with Python in the same isolated installation as rust-bindings.py.
Both fake CLIs are local scripts launched by the current Python interpreter.
"""

import asyncio
import gc
import os
import pickle
import runpy
import subprocess
import sys
import tempfile
import time
import tracemalloc
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import pdf2zh_next as api
from pdf2zh_next import high_level as pdf
from pdf2zh_next import native_translator as text

_FAKE = r"""
import json, os, sys, time
from pathlib import Path

mode = Path("mode").read_text()
if mode == "stall":
    time.sleep(90)
    sys.exit(1)

request = json.loads(sys.stdin.buffer.readline())
assert request["cancel_on_eof"]
assert "PDF2ZH_OPENAI_API_KEY" not in os.environ
assert "dummy-main-secret" not in str(sys.argv)
settings = request["settings"]
assert not settings["basic"]["input_files"]
body = settings["translate_engine_settings"]
terms = settings["term_extraction_engine_settings"]
assert body["translate_engine_type"] == terms["translate_engine_type"] == "DeepSeek"
assert body["deepseek_thinking_mode"] == "enabled"
assert body["deepseek_reasoning_effort"] == "max"
assert terms["deepseek_thinking_mode"] == "disabled"
assert body["deepseek_api_key"] == "dummy-main-secret"
assert terms["deepseek_api_key"] == "dummy-term-secret"

def send(**frame):
    print(json.dumps(frame), flush=True)

if "file" in request:
    if mode == "malformed":
        send(type="finish", file=request["file"], outputs=[], total_seconds=0)
    elif mode == "oversized":
        send(type="progress_update", padding="z" * (2**21))
    elif mode == "eof":
        sys.stdout.close()
        sys.exit(27)
    elif "bad" in Path(request["file"]).name:
        send(type="error", error="Bad PDF")
    else:
        send(type="progress_start", stage="Extract")
        if mode == "finish":
            send(type="finish", file=request["file"],
                outputs={"mono":"mono.pdf", "glossary":"terms.csv"},
                total_seconds=1.25, peak_rss_bytes=2**21,
                total_valid_character_count=37, total_valid_text_token_count=13)
        sys.stdin.buffer.read()
        if mode == "flood":
            for _ in range(192):
                sys.stdout.buffer.write(b"z"*65536)
            sys.stdout.buffer.flush()
        elif mode == "ignore":
            time.sleep(90)
        Path("closed").touch()
else:
    options = {} if mode == "legacy" else {"supports_term_text":True}
    send(type="ready", supports_prompt=True, term_supports_prompt=True, **options)
    if mode == "ignore":
        time.sleep(90)
    for line in sys.stdin.buffer:
        req = json.loads(line)
        if mode == "memory":
            Path("pending").touch()
            while not Path("release").exists():
                time.sleep(.01)
        if mode == "malformed":
            send(id=True, output="dummy-main-secret")
        elif mode == "oversized":
            send(id=req["id"], output="z"*65536)
        elif mode in {"terms","legacy"}:
            send(id=req["id"], output=req["kind"], token_usage={"main":{"total":9}, "term":{"total":23}})
        else:
            send(id=req["id"], output=req["text"])
    Path("closed").touch()
"""


def wait_for(predicate):
    deadline = time.monotonic() + 30
    while not predicate():
        if time.monotonic() > deadline:
            raise AssertionError("Timed out waiting for local test process")
        time.sleep(0.01)


class ConfigurationHome(unittest.TestCase):
    def test_original_paths_and_schema(self):
        # Keep the v3 paths compatible without modifying the old package or
        # making the new client's generated defaults overwrite the old ones.
        from pdf2zh_next import const

        original = Path(__file__).resolve().parents[2] / "source/pdf2zh_next/const.py"
        with (
            tempfile.TemporaryDirectory() as home,
            patch.dict(os.environ, HOME=home, USERPROFILE=home, PDF2ZH_HOME=""),
        ):
            old = runpy.run_path(str(original))
            new = runpy.run_path(const.__file__, run_name=const.__name__)
            for name in (
                "__config_file_version__",
                "__major_version__",
                "DEFAULT_CONFIG_DIR",
                "DEFAULT_CONFIG_FILE",
                "WRITE_TEMP_CONFIG_FILE",
                "VERSION_DEFAULT_CONFIG_DIR",
            ):
                self.assertEqual(new[name], old[name], name)
            self.assertEqual(
                new["VERSION_DEFAULT_CONFIG_FILE"],
                old["VERSION_DEFAULT_CONFIG_DIR"] / f"{api.__version__}.toml",
            )
            os.environ["PDF2ZH_HOME"] = "relative"
            with self.assertRaisesRegex(ValueError, "PDF2ZH_HOME"):
                runpy.run_path(const.__file__, run_name=const.__name__)

    def test_config_manager_reads_and_writes_only_selected_home(self):
        # Import afresh. The singleton's default path is fixed at import time.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            profile, active = root / "profile", root / "active"
            config = Path(".config/pdf2zh/config.v3.toml")
            for home, lang in ((profile, "es"), (active, "ja")):
                (home / config).parent.mkdir(parents=True)
                (home / config).write_text(
                    f'google=true\n[translation]\nlang_out="{lang}"\n',
                    encoding="utf-8",
                )
            before = (profile / config).read_bytes()
            env = {
                k: v
                for k, v in os.environ.items()
                if not k.upper().startswith("PDF2ZH_")
            }
            env.update(
                HOME=str(profile), USERPROFILE=str(profile), PDF2ZH_HOME=str(active)
            )
            subprocess.run(
                [
                    sys.executable,
                    "-I",
                    "-c",
                    """
import sys
sys.path.insert(0, sys.argv.pop())
from pdf2zh_next import ConfigManager
manager = ConfigManager()
assert manager.initialize_config().translation.lang_out == "ja"
cli = manager.config_cli_settings
cli.translation.lang_out = "ko"
manager.write_user_default_config_file(cli)
assert manager.initialize_config().translation.lang_out == "ko"
""",
                    str(Path(api.__file__).resolve().parents[1]),
                ],
                cwd=root,
                env=env,
                timeout=60,
                check=True,
            )
            self.assertEqual((profile / config).read_bytes(), before)
            self.assertFalse((profile / config.parent / "default").exists())
            self.assertTrue((active / config.parent / "default").is_dir())


class Contracts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(tmp.name)
        self.mode = Path("mode")
        self.mode.write_text("finish")
        for cli in ("provider-json", "translate-json"):
            Path(cli).write_text(_FAKE, encoding="utf-8")
        env = patch.dict(
            os.environ,
            PDF2ZH_NATIVE_EXE=sys.executable,
            PDF2ZH_HOME=str(Path(tmp.name).resolve()),
            PDF2ZH_OPENAI_API_KEY="unrelated-test-value",
        )
        env.start()
        self.addCleanup(env.stop)
        self.file = Path("good.pdf")
        self.file.write_bytes(b"%PDF-")
        self.settings = api.SettingsModel(
            translate_engine_settings=api.DeepSeekSettings(
                deepseek_model="deepseek-v4-pro",
                deepseek_api_key="dummy-main-secret",
                deepseek_thinking_mode="enabled",
                deepseek_reasoning_effort="max",
                deepseek_enable_json_mode=True,
            ),
            term_extraction_engine_settings=api.DeepSeekSettings(
                deepseek_model="deepseek-v4-flash",
                deepseek_api_key="dummy-term-secret",
                deepseek_thinking_mode="disabled",
            ),
        )
        self.settings.basic.input_files = {str(self.file)}
        self.settings.validate_settings()

    def test_validated_settings_reversible_without_mutating_endpoints(self):
        request = api.create_native_request(self.settings, self.file)
        self.assertTrue(
            request["settings"]["translate_engine_settings"][
                "deepseek_enable_json_mode"
            ]
        )
        main = self.settings.translate_engine_settings
        self.assertEqual(main.translate_engine_type, "OpenAI")
        self.assertEqual(self.settings.basic.input_files, {str(self.file)})
        main.openai_base_url = "http://127.0.0.1:1/unrelated/v1"
        with self.assertRaisesRegex(ValueError, "safely") as caught:
            api.create_native_request(self.settings, self.file)
        self.assertNotIn("dummy-main-secret", str(caught.exception))
        main._openai_extra_body = None
        request = api.create_native_request(self.settings, self.file)
        body = request["settings"]["translate_engine_settings"]
        self.assertEqual(body["openai_base_url"], main.openai_base_url)

    def test_openai_sdk_default_only_applies_to_unspecified_openai_settings(self):
        gateway = "http://127.0.0.1:9876/custom/v1"
        explicit = "https://explicit.invalid/v1"
        default = api.OpenAISettings(openai_api_key="dummy-key")
        other = api.OpenAISettings(
            openai_api_key="dummy-other", openai_base_url=explicit
        )

        def endpoints(main, terms):
            settings = api.SettingsModel(
                translate_engine_settings=main, term_extraction_engine_settings=terms
            )
            data = api.create_native_request(settings, self.file)["settings"]
            return (
                data["translate_engine_settings"]["openai_base_url"],
                data["term_extraction_engine_settings"]["openai_base_url"],
            )

        with patch.dict(os.environ, OPENAI_BASE_URL=gateway):
            self.assertEqual(endpoints(default, other), (gateway, explicit))
            self.assertEqual(endpoints(other, default), (explicit, gateway))
            self.assertIsNone(default.openai_base_url)
            data = api.create_native_request(self.settings, self.file)["settings"]
            self.assertNotIn(gateway, str(data))
            self.assertEqual(
                data["translate_engine_settings"]["translate_engine_type"], "DeepSeek"
            )
            del os.environ["OPENAI_BASE_URL"]
            self.assertEqual(endpoints(default, other), (None, explicit))
        for value in (
            "",
            " ",
            "file:///tmp",
            "https://key:secret@host/v1",
            "https://host?key=secret",
        ):
            with patch.dict(os.environ, OPENAI_BASE_URL=value):
                self.assertEqual(endpoints(other, other), (explicit, explicit))
                with self.assertRaisesRegex(ValueError, "OPENAI_BASE_URL") as caught:
                    endpoints(other, default)
                self.assertNotIn("secret", str(caught.exception))

    def test_azure_sdk_endpoint_applies_only_to_unconfigured_azure_openai(self):
        azure = api.AzureOpenAISettings(azure_openai_api_key="fixture-azure")
        standard = api.OpenAISettings(openai_api_key="fixture-ordinary")
        explicit = api.AzureOpenAISettings(
            azure_openai_api_key="fixture-custom",
            azure_openai_base_url="https://explicit.invalid",
        )
        azure_url = "http://127.0.0.1:9876/azure"
        ordinary_url = "http://127.0.0.1:9876/ordinary/v1"

        def endpoints(main, terms, *, disabled=False):
            cfg = api.SettingsModel(
                translate_engine_settings=main,
                term_extraction_engine_settings=terms,
            )
            cfg.translation.no_auto_extract_glossary = disabled
            result = api.create_native_request(cfg, self.file)["settings"]
            return result["translate_engine_settings"], result[
                "term_extraction_engine_settings"
            ]

        with patch.dict(
            os.environ,
            AZURE_OPENAI_ENDPOINT=azure_url,
            OPENAI_BASE_URL=ordinary_url,
        ):
            body, terms = endpoints(azure, standard)
            self.assertEqual(body["azure_openai_base_url"], azure_url)
            self.assertEqual(terms["openai_base_url"], ordinary_url)
            body, terms = endpoints(explicit, azure)
            self.assertEqual(body["azure_openai_base_url"], "https://explicit.invalid")
            self.assertEqual(terms["azure_openai_base_url"], azure_url)
            self.assertIsNone(azure.azure_openai_base_url)
            del os.environ["AZURE_OPENAI_ENDPOINT"]
            self.assertIsNone(endpoints(azure, standard)[0]["azure_openai_base_url"])
        with patch.dict(
            os.environ, AZURE_OPENAI_ENDPOINT="https://bad.invalid/?key=secret"
        ):
            body, terms = endpoints(explicit, azure, disabled=True)
            self.assertEqual(body["azure_openai_base_url"], "https://explicit.invalid")
            self.assertIsNone(terms)
            with self.assertRaisesRegex(ValueError, "AZURE_OPENAI_ENDPOINT") as caught:
                endpoints(explicit, azure)
            self.assertNotIn("secret", str(caught.exception))

    def test_disabled_document_terms_do_not_require_or_forward_unused_credentials(self):
        self.settings.translation.no_auto_extract_glossary = True
        terms = self.settings.term_extraction_engine_settings
        # The inactive term profile may have pending edits. Only the body is used.
        terms.openai_base_url = "https://unrelated.invalid/v1"
        request = api.create_native_request(self.settings, self.file)
        self.assertIsNone(request["settings"]["term_extraction_engine_settings"])
        self.assertNotIn("dummy-term-secret", str(request))
        self.assertIs(self.settings.term_extraction_engine_settings, terms)
        self.assertEqual(terms.openai_api_key, "dummy-term-secret")
        self.settings.term_extraction_engine_settings = api.OpenAISettings()
        with patch.dict(os.environ, OPENAI_BASE_URL="invalid"):
            request = api.create_native_request(self.settings, self.file)
        self.assertIsNone(request["settings"]["term_extraction_engine_settings"])
        self.assertTrue(request["settings"]["translation"]["no_auto_extract_glossary"])

    def test_reader_drops_large_frames_while_waiting_and_idle(self):
        self.mode.write_text("memory")
        value = "x" * 2**21
        with api.NativeTranslator(self.settings) as tr, ThreadPoolExecutor(1) as worker:
            tracemalloc.start()
            self.addCleanup(tracemalloc.stop)
            task = worker.submit(tr.translate, value)
            try:
                wait_for(Path("pending").exists)
                wait_for(lambda: tracemalloc.get_traced_memory()[0] < 2**20)
            finally:
                Path("release").touch()
            self.assertTrue(task.result(timeout=30) == value)
            del task
            gc.collect()
            wait_for(lambda: tracemalloc.get_traced_memory()[0] < 2**20)

    def test_term_translation_and_prompt_are_distinct(self):
        self.mode.write_text("terms")
        with api.NativeTranslator(self.settings, _terms=True) as tr:
            self.assertEqual(tr.translate("x"), "term_text")
            self.assertEqual(tr.llm_translate("x"), "term")
            self.assertEqual(tr.token_count.value, 23)
        self.mode.write_text("legacy")
        with api.NativeTranslator(self.settings, _terms=True) as tr:
            self.assertEqual(tr.llm_translate("x"), "term")
            with self.assertRaisesRegex(pdf.SubprocessError, "Update"):
                tr.translate("x")
            with self.assertRaisesRegex(pdf.SubprocessError, "Update"):
                tr.add_cache_impact_parameters("key", "must-not-be-transmitted")

    def test_public_legacy_helpers(self):
        from pdf2zh_next.high_level import get_term_translator, get_translator
        from pdf2zh_next.translator import BaseTranslator, utils

        self.assertIs(get_translator, utils.get_translator)
        self.assertIs(get_term_translator, utils.get_term_translator)
        self.assertEqual(len(api.config.TRANSLATION_ENGINE_METADATA), 24)
        for meta in api.config.TRANSLATION_ENGINE_METADATA:
            setting = meta.setting_model_type
            self.assertIs(getattr(api, setting.__name__), setting)
            self.assertIs(getattr(api.config, setting.__name__), setting)

        class Plugin(BaseTranslator):
            model = "tester"

            def do_translate(self, value, rate_limit_params=None):
                return self._remove_cot_content(value)

        plugin = Plugin(self.settings)
        self.assertEqual(plugin.translate("<think>hidden</think>ok"), "ok")
        self.assertTrue(plugin.prompt("text")[0]["content"].endswith("\n\ntext"))
        self.assertIn(plugin.lang_out, plugin.prompt("text")[0]["content"])
        self.assertIn("tester", str(plugin))

    def test_custom_translator_cache_uses_private_keys_and_reports_real_calls(self):
        from pdf2zh_next.desktop import call_history
        from pdf2zh_next.translator import BaseTranslator, cache

        class Example(BaseTranslator):
            name = "example"
            model = "local-fixture"

            def do_translate(self, value, rate_limit_params=None):
                call_history.report_usage(2, 3)
                return "translated"

        self.settings.translation.ignore_cache = False
        plugin = Example(self.settings)
        plugin.add_cache_impact_parameters("option", {"a": "private-param", "b": 2})
        calls = []
        with patch.object(call_history, "_emit", calls.append):
            self.assertEqual(plugin.translate("private-input"), "translated")
            sibling = Example(self.settings)
            sibling.cache.update_params({"option": {"b": 2, "a": "private-param"}})
            self.assertEqual(sibling.translate("private-input"), "translated")
            self.assertEqual(sibling.translate_cache_call_count, 1)
            sibling.add_cache_impact_parameters("option", 42)
            self.assertEqual(sibling.translate("private-input"), "translated")
            sibling.translate("private-input", ignore_cache=True)
            self.assertEqual(sibling.translate_call_count, 3)
            self.assertEqual(sibling.translate_cache_call_count, 1)
        self.assertEqual(len(calls), 3)
        self.assertTrue(
            all(c["input_tokens"] == 2 and c["output_tokens"] == 3 for c in calls)
        )
        self.assertNotIn("private-", repr(calls))
        path = Path(".cache/pdf2zh/python-plugins.v1.db")
        self.assertNotIn(b"private-", path.read_bytes())
        self.assertFalse(path.with_name("translations.v1.db").exists())
        cache.init_db(remove_exists=True)
        self.assertIsNone(sibling.cache.get("private-input"))

    def test_plugin_thread_pool_has_no_persistent_model_threads_or_databases(self):
        from pdf2zh_next.translator import cache

        values = cache.TranslationCache("parallel", {"model": "m"})
        with ThreadPoolExecutor(8) as pool:

            def check(i):
                key = str(i)
                values.set(key, "answer" + key)
                self.assertEqual(values.get(key), "answer" + key)

            list(pool.map(check, range(64)))
        with patch.object(cache, "_path", return_value=Path("good.pdf/invalid")):
            values.set("will not persist", "answer")
            self.assertIsNone(values.get("will not persist"))
        self.assertEqual(values.get("1"), "answer1")

    def test_imported_cli_exits_without_replacing_its_caller(self):
        from pdf2zh_next.main import cli

        with (
            patch.object(sys, "argv", ["embedded", "--version"]),
            patch("_pdf2zh_native_cli.subprocess.Popen") as start,
            patch("_pdf2zh_native_cli.os.execve") as replace,
        ):
            wait = start.return_value.__enter__.return_value.wait
            for status in (0, 13):
                wait.return_value = status
                with self.assertRaises(SystemExit) as stopped:
                    cli()
                self.assertEqual(stopped.exception.code, status)
                self.assertEqual(start.call_args.args[0][1:], ["--version"])
            replace.assert_not_called()

    def test_http_api_launches_only_the_local_rust_server_and_returns(self):
        from pdf2zh_next import http_api

        self.assertTrue(asyncio.iscoroutinefunction(http_api.app))
        with (
            patch("_pdf2zh_native_cli.subprocess.Popen") as start,
            patch("_pdf2zh_native_cli.os.execve") as replace,
        ):
            wait = start.return_value.__enter__.return_value.wait
            wait.return_value = 0
            self.assertIsNone(http_api.run_server())
            self.assertEqual(
                start.call_args.args[0][1:],
                ["--gui", "--share=false", "--server-port", "7860"],
            )
            for name in ("--port", "--server-port"):
                with patch.object(sys, "argv", ["http_api", name, "0", "--no-browser"]):
                    self.assertEqual(http_api.main(), 0)
                self.assertEqual(
                    start.call_args.args[0][1:],
                    ["--gui", "--share=false", "--server-port", "0"],
                )
            wait.return_value = 13
            with self.assertRaisesRegex(RuntimeError, "13"):
                http_api.run_server(8765)
            replace.assert_not_called()
            start.reset_mock()
            for host in ("0.0.0.0", "localhost", "::1", "127.0.0.2", "example.org"):
                with self.assertRaisesRegex(ValueError, "--share"):
                    http_api.run_server(host=host)
            for port in (-1, 65536, True, "7860"):
                with self.assertRaisesRegex(ValueError, "port"):
                    http_api.run_server(port=port)
            start.assert_not_called()

    def test_asgi_never_starts_a_process_without_optional_dependencies_or_lifespan(
        self,
    ):
        from pdf2zh_next import http_api

        async def check():
            sent = []

            async def receive():
                return {"type": "lifespan.startup"}

            async def send(event):
                sent.append(event)

            with patch.dict(sys.modules, {"httpcore": None}):
                await http_api.app({"type": "lifespan", "state": {}}, receive, send)
            self.assertEqual(sent[0]["type"], "lifespan.startup.failed")
            self.assertIn("[asgi]", sent[0]["message"])
            sent.clear()
            await http_api.app({"type": "http"}, receive, send)
            self.assertEqual(sent[0]["status"], 503)

        with patch("subprocess.Popen") as start:
            asyncio.run(check())
            start.assert_not_called()

    def test_reader_thread_does_not_keep_an_abandoned_client_alive(self):
        tr = api.NativeTranslator(self.settings)
        child = tr._connection._child
        del tr
        gc.collect()
        wait_for(lambda: child.poll() is not None)

    def test_closing_during_a_write_allows_rust_to_clean_up(self):
        tr = api.NativeTranslator(self.settings)
        self.addCleanup(tr.close)
        conn = tr._connection
        with ThreadPoolExecutor(1) as worker:
            # Hold the same lock as a frame writer until close has begun.
            with conn._write:
                closing = worker.submit(tr.close)
                wait_for(lambda: not conn._stop.alive)
            closing.result(timeout=15)
        self.assertEqual(conn._child.returncode, 0)
        self.assertTrue(Path("closed").exists())

    def test_bad_replies_fail_without_disclosing_payloads(self):
        for mode in ("malformed", "oversized"):
            self.mode.write_text(mode)
            with (
                api.NativeTranslator(self.settings) as tr,
                patch.object(text, "MAX_FRAME", 16384),
            ):
                with self.assertRaises(pdf.IPCError) as caught:
                    tr.translate("x")
                self.assertNotIn("dummy-main-secret", str(caught.exception))
            self.assertIsNotNone(tr._connection._child.poll())

    def test_startup_timeout_reaps_child_blocking_the_writer(self):
        self.mode.write_text("stall")
        self.settings.translation.custom_system_prompt = "x" * (2**21)
        children = []
        popen = text.subprocess.Popen

        def start(*args, **kwargs):
            proc = popen(*args, **kwargs)
            children.append(proc)
            return proc

        with (
            patch.object(text.subprocess, "Popen", start),
            patch.object(text, "_STARTUP_TIMEOUT", 0.1),
            patch.object(text, "_SHUTDOWN_TIMEOUT", 0.2),
            self.assertRaisesRegex(pdf.IPCError, "Timed out"),
        ):
            api.NativeTranslator(self.settings)
        self.assertIsNotNone(children[0].poll())

    def test_interrupt_stops_text_requests(self):
        tr = api.NativeTranslator(self.settings)
        self.addCleanup(tr.close)
        with (
            patch.object(text.Future, "result", side_effect=KeyboardInterrupt),
            self.assertRaises(KeyboardInterrupt),
        ):
            tr.translate("interrupted")
        self.assertIsNotNone(tr._connection._child.poll())

    def test_pdf_results_and_batch_failures(self):
        async def run():
            events = [
                event
                async for event in api.do_translate_async_stream(
                    self.settings, self.file
                )
            ]
            self.assertEqual([e["type"] for e in events], ["progress_start", "finish"])
            result = events[-1]["translate_result"]
            self.assertEqual(result.mono_pdf_path, Path("mono.pdf"))
            self.assertEqual(result.no_watermark_mono_pdf_path, result.mono_pdf_path)
            self.assertEqual(result.auto_extracted_glossary_path, Path("terms.csv"))
            self.assertEqual(result.peak_memory_usage, 2)
            self.assertEqual(result.total_valid_text_token_count, 13)
            self.assertTrue(Path("closed").exists())
            Path("bad.pdf").touch()
            self.settings.basic.input_files.add(Path("bad.pdf"))
            self.assertEqual(await api.do_translate_file_async(self.settings, True), 1)

        asyncio.run(run())
        with self.assertRaisesRegex(pdf.BabeldocError, "Bad PDF"):
            api.do_translate_file(self.settings)

    def test_pdf_malformed_and_crashed_workers(self):
        async def run():
            for mode in ("malformed", "oversized", "eof"):
                self.mode.write_text(mode)
                stream = api.do_translate_async_stream(self.settings, self.file)
                failure = pdf.SubprocessCrashError if mode == "eof" else pdf.IPCError
                self.assertEqual((await anext(stream))["error_type"], failure.__name__)
                with self.assertRaises(failure) as caught:
                    await anext(stream)
                self.assertNotIn("dummy-main-secret", str(caught.exception))
                if mode == "eof":
                    self.assertEqual(caught.exception.exit_code, 27)

        asyncio.run(run())

    def test_async_cancel_reaps_a_flooding_child(self):
        children = []
        create = asyncio.create_subprocess_exec

        async def start(*args, **kwargs):
            child = await create(*args, **kwargs)
            children.append(child)
            return child

        async def run():
            self.mode.write_text("flood")
            stream = api.do_translate_async_stream(self.settings, self.file)
            await anext(stream)
            reading = asyncio.create_task(anext(stream))
            await asyncio.sleep(0)
            reading.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await reading
            # The worker may be killed at the shutdown deadline on a busy
            # host. In either case it must have been reaped before returning.
            self.assertIsNotNone(children[0].returncode)
            if children[0].returncode == 0:
                self.assertTrue(Path("closed").exists())

        with patch.object(asyncio, "create_subprocess_exec", start):
            asyncio.run(run())

    def test_cleanup_drains_all_frames_with_bounded_memory(self):
        # Isolate memory accounting from process scheduling and pipe latency.
        remaining = 12 * 2**20

        async def read(size=-1):
            nonlocal remaining
            amount = remaining if size < 0 else min(size, remaining)
            remaining -= amount
            return b"z" * amount

        async def wait():
            child.returncode = 0
            return child.returncode

        child = SimpleNamespace(
            stdin=Mock(), stdout=SimpleNamespace(read=read), wait=wait, returncode=None
        )
        tracemalloc.start()
        try:
            asyncio.run(pdf._close(child))
            self.assertEqual(remaining, 0)
            child.stdin.close.assert_called_once()
            self.assertLess(tracemalloc.get_traced_memory()[1], 6 * 2**20)
        finally:
            tracemalloc.stop()

    def test_pdf_close_reaps_uncooperative_child(self):
        children = []
        create = asyncio.create_subprocess_exec

        async def start(*args, **kwargs):
            child = await create(*args, **kwargs)
            children.append(child)
            return child

        async def run():
            self.mode.write_text("ignore")
            stream = api.do_translate_async_stream(self.settings, self.file)
            await anext(stream)
            await stream.aclose()
            self.assertIsNotNone(children[0].returncode)

        with (
            patch.object(asyncio, "create_subprocess_exec", start),
            patch.object(pdf, "_SHUTDOWN_TIMEOUT", 0.15),
        ):
            asyncio.run(run())

    def test_pdf_request_timeout_reaps_child_blocking_the_writer(self):
        self.mode.write_text("stall")
        self.settings.translation.custom_system_prompt = "x" * (2**21)
        children = []
        create = asyncio.create_subprocess_exec

        async def start(*args, **kwargs):
            child = await create(*args, **kwargs)
            children.append(child)
            return child

        with (
            patch.object(asyncio, "create_subprocess_exec", start),
            patch.object(pdf, "_WRITE_TIMEOUT", 0.1),
            patch.object(pdf, "_SHUTDOWN_TIMEOUT", 0.2),
            self.assertRaisesRegex(pdf.IPCError, "Timed out"),
        ):
            api.do_translate_file(self.settings)
        self.assertIsNotNone(children[0].returncode)

    def test_error_fields_survive_process_boundaries(self):
        for error in (
            pdf.BabeldocError("failed", "original"),
            pdf.IPCError("failed", "details"),
            pdf.SubprocessError("failed", "traceback"),
            pdf.SubprocessCrashError("failed", 27),
        ):
            restored = pickle.loads(pickle.dumps(error))
            self.assertEqual(vars(restored), vars(error))
            self.assertEqual(str(restored), str(error))


if __name__ == "__main__":
    unittest.main()
