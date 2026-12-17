"""Exercise preview routing and package staging without Windows or network."""

import runpy
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from zipfile import ZipFile

from pdf2zh_next.desktop import engine

ROOT = Path(__file__).resolve().parents[2]
STAGE = runpy.run_path(str(ROOT / "build/stage-rust.py"))


class PreviewRuntime(unittest.TestCase):
    def test_rust_il_requires_complete_overlay(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            preview = root / "rust-preview"
            (preview / "babeldoc").mkdir(parents=True)
            (preview / "pymupdf").mkdir()
            for file in ("enabled", "babeldoc/_rust_il.pyd"):
                (preview / file).touch()
            settings = {
                "translation": {"no_auto_extract_glossary": True},
                "pdf": {
                    "watermark_output_mode": "no_watermark",
                    "translate_table_text": False,
                },
            }
            with patch.object(engine, "__file__", str(root / "engine.py")):
                self.assertNotIn("--rust-il", engine.worker_command(settings))
                (preview / "rust-il-ready").touch()
                self.assertNotIn("--rust-il", engine.worker_command(settings))
                (preview / "pymupdf/_mupdf.pyd").touch()
                self.assertNotIn("--rust-il", engine.worker_command(settings))
                (preview / "pymupdf/mupdfcpp64.dll").touch()
                for name in ("babeldoc/__init__.py", "pymupdf/__init__.py",
                             "pymupdf/_extra.pyd", "pymupdf-1.26.7.dist-info/METADATA"):
                    self.assertNotIn("--rust-il", engine.worker_command(settings))
                    (preview / name).parent.mkdir(exist_ok=True)
                    (preview / name).touch()
                self.assertIn("--rust-il", engine.worker_command(settings))
                for file in list(preview.rglob("*")):
                    if file.is_file():
                        file.unlink()
                        self.assertNotIn("--rust-il", engine.worker_command(settings), file)
                        file.touch()
                settings["pdf"]["translate_table_text"] = True
                self.assertNotIn("--rust-il", engine.worker_command(settings))

    def test_native_mono_opt_in(self):
        settings = {
            "translation": {"no_auto_extract_glossary": True, "lang_in": "en", "lang_out": "zh-CN"},
            "translate_engine_settings": {
                "translate_engine_type": "OpenAICompatible",
                "openai_compatible_model": "fixture",
                "openai_compatible_api_key": "local-only",
                "openai_compatible_base_url": "http://127.0.0.1:1234/v1",
            },
            "pdf": {"watermark_output_mode": "no_watermark", "no_mono": False, "no_dual": True},
        }
        with TemporaryDirectory() as folder:
            root = Path(folder)
            preview = root / "rust-preview"
            preview.mkdir()
            worker = preview / "pdfmath-brayer.exe"
            worker.touch()
            (preview / "enabled").touch()
            with patch.object(engine, "__file__", str(root / "engine.py")):
                self.assertNotEqual(engine.worker_command(settings), [str(worker)])
                (preview / "native-mono-enabled").touch()
                for mono, dual in ((True, False), (False, True), (False, False)):
                    settings["pdf"].update(no_mono=mono, no_dual=dual)
                    self.assertEqual(engine.worker_command(settings), [str(worker)])
                settings["pdf"]["pages"] = "2-3"
                self.assertNotEqual(engine.worker_command(settings), [str(worker)])

    def test_build_overlay_sets_marker_only_when_complete(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            babeldoc, pymupdf = root / "babeldoc.whl", root / "pymupdf.whl"
            with ZipFile(babeldoc, "w") as archive:
                archive.writestr("babeldoc/__init__.py", b"")
                archive.writestr("babeldoc/_rust_il.pyd", b"extension")
            with ZipFile(pymupdf, "w") as archive:
                archive.writestr("pymupdf/__init__.py", b"")
                archive.writestr(
                    "pymupdf-1.26.7.dist-info/METADATA", b"Version: 1.26.7"
                )
                archive.writestr("unrelated/module.py", b"")
            failed, complete = root / "failed", root / "complete"
            with self.assertRaisesRegex(ValueError, "missing Rust preview dependency"):
                STAGE["stage_rust_il"](failed, babeldoc, pymupdf)
            self.assertFalse((failed / "rust-il-ready").exists())
            with ZipFile(pymupdf, "a") as archive:
                archive.writestr("pymupdf/_extra.pyd", b"extension")
                archive.writestr("pymupdf/_mupdf.pyd", b"extension")
                archive.writestr("pymupdf/mupdfcpp64.dll", b"library")
            STAGE["stage_rust_il"](complete, babeldoc, pymupdf)
            self.assertTrue((complete / "rust-il-ready").is_file())
            self.assertEqual(
                (complete / "pymupdf/mupdfcpp64.dll").read_bytes(), b"library"
            )
            self.assertFalse((complete / "unrelated").exists())


if __name__ == "__main__":
    unittest.main()
