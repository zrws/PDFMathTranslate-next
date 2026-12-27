"""Offline distribution checks. No compiler or pre-existing user data required."""

import hashlib
import importlib
import json
import posixpath
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "build"))
stage = importlib.import_module("stage-rust")
seed = importlib.import_module("seed-rust-assets")
runtime = importlib.import_module("rust-runtime")
inno = importlib.import_module("rust-inno")


class Distribution(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.app = self.root / "app"
        self.app.mkdir()
        self.inputs = self.root / "inputs"
        self.inputs.mkdir()

    def test_both_targets_only_ship_known_native_files(self):
        for target in runtime.TARGETS:
            deps = runtime.components(target)
            paths = [row["path"] for pkg in deps.values() for row in pkg["files"]]
            self.assertTrue(
                all(
                    p.startswith("licenses/") or p.endswith((".dll", ".so"))
                    for p in paths
                )
            )
            self.assertEqual(len(paths), len(set(paths)))
            self.assertNotIn("msvcp140.dll", paths)
            if target == "windows-x64":
                self.assertIn("WebView2Loader.dll", paths)
                self.assertIn("onnxruntime.dll", paths)
                crt = runtime.components(target, True)["vc143"]["files"]
                self.assertEqual(len(crt), 4)
                self.assertTrue(
                    all("/x64/Microsoft.VC143.CRT/" in row["member"] for row in crt)
                )
            else:
                self.assertIn("libonnxruntime.so", paths)

    def test_included_source_requires_clean_checkout_and_unchanged_commit(self):
        args = SimpleNamespace(
            installed=False,
            stable=False,
            include_source=True,
            archive=False,
            assets=None,
            target="linux-x64",
            app_local_crt=False,
            ocr=None,
            out=self.root / "stage",
        )
        clean = ("a" * 40, False)
        for invalid in [(None, True), ("b" * 40, True)]:
            with patch.object(stage, "source_revision", return_value=invalid):
                with self.assertRaisesRegex(
                    ValueError, "clean, committed Git checkout"
                ):
                    stage.stage(args)
                self.assertFalse(args.out.exists())
        with (
            patch.object(
                stage, "source_revision", side_effect=[clean, ("b" * 40, False)]
            ),
            patch.object(stage, "stage_components", return_value={}),
            patch.object(stage, "metadata", return_value=[]),
            patch.object(stage, "rust_licenses"),
            patch.object(stage, "source_archive", return_value={}),
            self.assertRaisesRegex(ValueError, "changed while staging"),
        ):
            stage.stage(args)
        self.assertEqual(list(args.out.iterdir()), [])

    @unittest.skipUnless(
        (stage.REPO / ".git").exists(), "requires committed Git sources"
    )
    def test_native_source_is_complete_and_excludes_history_and_local_data(self):
        # The actual Git tree is read-only. Simulate the clean checkout gate
        # so this test can run during development, with local edits.
        head = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=stage.REPO, text=True
        ).strip()
        args = SimpleNamespace(
            installed=False,
            stable=False,
            include_source=True,
            archive=False,
            assets=None,
            target="windows-x64",
            app_local_crt=False,
            ocr=None,
            out=self.root / "stage 源码",
        )
        with (
            patch.object(stage, "source_revision", return_value=(head, False)),
            patch.object(stage, "stage_components", return_value={}),
            patch.object(stage, "metadata", return_value=[]),
            patch.object(stage, "rust_licenses"),
        ):
            report = stage.stage(args)
        app = args.out / "app"
        source = app / "licenses/source.zip"
        info = json.loads((app / "version.json").read_bytes())
        self.assertEqual(info["local_source"], "licenses/source.zip")
        self.assertEqual(info["commit"], head)
        self.assertFalse(info["modified"])
        self.assertEqual(report["source_archive"]["bytes"], source.stat().st_size)
        self.assertEqual(report["source_archive"]["sha256"], runtime.digest(source))
        self.assertIn(b"licenses\\source.zip|", stage.verify_manifest(app, report))
        with zipfile.ZipFile(source) as archive:
            self.assertEqual(archive.comment, head.encode("ascii"))
            self.assertIsNone(archive.testzip())
            prefix = f"PDFMathTranslate-{head[:12]}/"
            files = {
                f.filename.removeprefix(prefix)
                for f in archive.infolist()
                if not f.is_dir()
            }
            self.assertEqual(report["source_archive"]["files"], len(files))
            required = {
                "LICENSE",
                "SOURCES.md",
                "source/LICENSE",
                "bindings/python/README.md",
                "bindings/python/pdf2zh_next/high_level.py",
                "bindings/python/pdf2zh_next/main.py",
                "bindings/python/pdf2zh_next/native_translator.py",
                "bindings/python/pyproject.toml",
                "start-gui-direct.py",
                "start-webui.py",
                "tests/native/rust-cli-aliases.py",
                "tests/native/easyui-layout.cjs",
                "tests/native/easyui-interactions.cjs",
                "tests/native/easyui-safety.cjs",
                "tests/native/easyui-reader-safety.cjs",
                "tests/native/easyui-model-safety.cjs",
                "tests/native/rust-legacy-easyui.cjs",
                "tests/native/rust-window.ps1",
                "tests/native/rust-workflow.py",
                "build/stage-rust.py",
                "build/rust-runtime.lock.json",
                "source/pdf2zh_next/desktop/assets.lock.json",
                "launcher/Assets/app.ico",
                "desktop/RustHost/Cargo.lock",
                "desktop/RustHost/.cargo/config.toml",
                "desktop/RustHost/src/main.rs",
                "desktop/RustHost/service/src/main.rs",
                "desktop/RustHost/engine/src/lib.rs",
                "desktop/RustHost/vendor/brayer/src/lib.rs",
                "desktop/RustHost/vendor/brayer/resources/adobe-cmaps.bin",
                "desktop/EasyUi.Web/src/main.tsx",
                "desktop/EasyUi.Web/src/DocumentPreview.tsx",
                "desktop/EasyUi.Web/src/PendingDocuments.tsx",
                "desktop/EasyUi.Web/package-lock.json",
                "webui/index.html",
                "webui/app.js",
            }
            self.assertFalse(required - files)
            # Rebuilding the optional wheel also needs the original, shared
            # settings types outside bindings/python. No old worker or SDK.
            project = tomllib.loads(
                archive.read(prefix + "bindings/python/pyproject.toml").decode()
            )
            wheel = project["tool"]["hatch"]["build"]["targets"]["wheel"]
            for source_path in wheel["force-include"]:
                name = posixpath.normpath("bindings/python/" + source_path)
                self.assertIn(name, files)
            self.assertNotIn("source/pdf2zh_next/main.py", files)
            self.assertNotIn("source/pdf2zh_next/high_level.py", files)
            self.assertNotIn("source/pdf2zh_next/desktop/server.py", files)
            for path in files:
                self.assertFalse(
                    path.startswith(
                        ("docs/", "home/", "source/.github/", "build/legacy/")
                    ),
                    path,
                )
                self.assertFalse(
                    path.endswith(
                        (".log", ".exe", ".dll", ".pyc", ".zip", ".whl", ".onnx")
                    ),
                    path,
                )
                self.assertFalse(
                    {"target", "node_modules", ".local", "dist", ".git"}.intersection(
                        Path(path).parts
                    )
                )

    def test_source_rejects_links_and_missing_inputs(self):
        with (
            patch.object(
                stage.subprocess,
                "check_output",
                return_value=b"120000 blob a\tsource/LICENSE\0",
            ),
            self.assertRaisesRegex(ValueError, "regular source file"),
        ):
            stage.source_archive(self.app, "a" * 40)
        with (
            patch.object(
                stage.subprocess,
                "check_output",
                return_value=b"100644 blob a\tsource/LICENSE\0",
            ),
            self.assertRaisesRegex(ValueError, "Incomplete source tree"),
        ):
            stage.source_archive(self.app, "a" * 40)
        self.assertFalse((self.app / stage.SOURCE_ZIP).exists())

    def test_web_icons_and_jpeg_credits_ship_without_node_modules(self):
        sysroot = self.inputs / "share/doc/rust"
        sysroot.mkdir(parents=True)
        (sysroot / "COPYRIGHT-library.html").write_text("stdlib", encoding="utf-8")
        with patch.object(
            stage.subprocess, "check_output", return_value=str(self.inputs)
        ):
            stage.rust_licenses(self.app, "linux-x64", [])
        notice = (self.app / "THIRD_PARTY_NOTICES.md").read_text(encoding="utf-8")
        self.assertIn("Lucide Contributors", notice)
        self.assertIn("Cole Bemis", notice)
        self.assertIn("based in part on the work of the Independent JPEG Group", notice)
        self.assertIn(stage.SOURCE_ZIP, notice)
        self.assertIn(
            "GNU AFFERO GENERAL PUBLIC LICENSE",
            (self.app / "LICENSE").read_text(encoding="utf-8"),
        )

    def test_runtime_checks_archive_and_individual_members(self):
        src = self.inputs / "fixture.zip"
        with zipfile.ZipFile(src, "w") as z:
            z.writestr("lib/a.so", b"kernel")
            z.writestr("../escape", b"outside")
            z.writestr("lib/test.pyd", b"must never ship")
        entry = {
            "url": "https://invalid/fixture.zip",
            "bytes": src.stat().st_size,
            "sha256": runtime.digest(src),
            "files": [
                {
                    "member": "lib/a.so",
                    "path": "a.so",
                    "sha256": hashlib.sha256(b"kernel").hexdigest(),
                }
            ],
        }
        with patch.object(runtime, "components", return_value={"fixture": entry}):
            runtime.prepare("linux-x64", self.app, self.inputs, True, False)
            file = self.app / "linux-x64/a.so"
            self.assertEqual(file.read_bytes(), b"kernel")
            self.assertEqual(len(list(file.parent.iterdir())), 1)
            self.assertFalse((self.app / "escape").exists())
            file.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                runtime.prepare("linux-x64", self.app, self.inputs, True, False)
            src.write_bytes(b"bad archive")
            with self.assertRaises(ValueError):
                runtime.get_archive(entry, self.inputs, True)

    def test_windows_manifest_has_inno_paths_and_no_runtime_home(self):
        dll = self.app / "native/宿主.dll"
        dll.parent.mkdir()
        dll.write_bytes(b"payload")
        stats = stage.manifest(self.app, "windows-x64")
        manifest = self.app / "owned-files.tsv"
        self.assertEqual(stats["payload_files"], 2)
        self.assertEqual(
            manifest.read_bytes().decode("utf-8-sig"),
            "native\\宿主.dll|" + runtime.digest(dll).upper() + "\r\n",
        )
        for directory in ["home", "Config", "CACHE", "pdf2zh_files", "outputs"]:
            with (
                self.subTest(directory=directory),
                tempfile.TemporaryDirectory() as tmp,
            ):
                root = Path(tmp)
                (root / directory).mkdir()
                (root / directory / "config.v3.toml").touch()
                with self.assertRaises(ValueError):
                    stage.manifest(root, "windows-x64")

    def test_preview_cannot_share_the_stable_data_root(self):
        with self.assertRaisesRegex(ValueError, "portable home"):
            stage.stage(SimpleNamespace(installed=True, stable=False))
        compiler = self.inputs / "compiler.exe"
        compiler.touch()
        for channel, preview, portable, reported in [
            ("rust-preview", True, False, False),
            ("rust-preview", True, False, True),
            ("rust-preview", False, True, True),
            ("stable", True, False, False),
        ]:
            with self.subTest(
                channel=channel, preview=preview, portable=portable, reported=reported
            ):
                for name, present in [
                    ("rust-preview.marker", preview),
                    ("portable.marker", portable),
                ]:
                    path = self.app / name
                    if present:
                        path.touch()
                    else:
                        path.unlink(missing_ok=True)
                stage.write_report(
                    self.root / "build-report.json",
                    {
                        "target": "windows-x64",
                        "channel": channel,
                        "version": "2.11.0",
                        "portable": reported,
                        **stage.manifest(self.app, "windows-x64"),
                    },
                )
                with self.assertRaisesRegex(ValueError, "marker"):
                    inno.compile_installer(self.root, compiler)

    def test_installer_preserves_paths_and_rechecks_ownership_after_compile(self):
        out = self.root / "空格 路径"
        out.mkdir()
        app = self.app.rename(out / "app")
        (app / "pdf2zh.exe").write_bytes(b"service")
        (app / "PDFMathTranslate.exe").write_bytes(b"host")
        (app / "portable.marker").touch()
        (app / "rust-preview.marker").touch()
        compiler = self.inputs / "模拟 编译器.exe"
        compiler.touch()
        report_file = out / "build-report.json"
        stage.write_report(
            report_file,
            {
                "target": "windows-x64",
                "channel": "rust-preview",
                "version": "2.11.0",
                "portable": True,
                "runtime_archives": {"vc143": "test"},
                **stage.manifest(app, "windows-x64"),
            },
        )
        setup_name = "PDFMathTranslate-Setup-2.11.0-rust-preview.exe"
        expected = out / setup_name
        change = True

        def compile_preview(command, **options):
            self.assertTrue(options["check"])
            self.assertIn(f"/DPayloadRoot={app}", command)
            self.assertIn("/DRustPreview=1", command)
            self.assertIn("/DRustLocalCRT=1", command)
            dest = next(
                arg.split("=", 1)[1]
                for arg in command
                if arg.startswith("/DInstallerOutputDir=")
            )
            (Path(dest) / setup_name).write_bytes(b"installer")
            if change:
                (app / "home").mkdir()

        with (
            patch.object(inno, "native_path", str),
            patch.object(inno.subprocess, "run", compile_preview),
        ):
            with self.assertRaises(ValueError):
                inno.compile_installer(out, compiler)
            self.assertFalse(expected.exists())
            (app / "home").rmdir()
            change = False
            self.assertEqual(inno.compile_installer(out, compiler), expected)
            with self.assertRaises(FileExistsError):
                inno.compile_installer(out, compiler)
        report = json.loads(report_file.read_text(encoding="utf-8"))
        self.assertEqual(report["installer_sha256"], runtime.digest(expected))
        self.assertNotIn("latest_sha256", report)
        self.assertFalse((out / "latest.json").exists())

    def test_stable_update_manifest_only_after_verified_installer(self):
        out = self.root
        report_file = out / "build-report.json"
        latest = out / "latest.json"
        compiler = self.inputs / "ISCC.exe"
        compiler.touch()
        info = {"version": "2.11.0", "channel": "stable", "modified": False}
        stage.write_report(self.app / "version.json", info)
        for file in ["PDFMathTranslate.exe", "pdf2zh.exe"]:
            (self.app / file).write_bytes(b"native")
        report = {
            "target": "windows-x64",
            "channel": "stable",
            "version": info["version"],
            "portable": False,
            "runtime_archives": {},
            "source_dirty": False,
            "source_commit": "a" * 40,
            **stage.manifest(self.app, "windows-x64"),
        }
        stage.write_report(report_file, report)
        installer = out / "PDFMathTranslate-Setup-2.11.0.exe"

        def compile_stable(command, **options):
            self.assertTrue(options["check"])
            self.assertIn("/DRustStable=1", command)
            self.assertNotIn("/DRustPreview=1", command)
            self.assertFalse(latest.exists())
            dest = next(
                arg.split("=", 1)[1]
                for arg in command
                if arg.startswith("/DInstallerOutputDir=")
            )
            (Path(dest) / installer.name).write_bytes(b"verified Windows installer")

        clean = (report["source_commit"], False)
        with (
            patch.object(inno, "native_path", str),
            patch.object(inno.subprocess, "run", compile_stable),
        ):
            with (
                patch.object(
                    stage, "source_revision", side_effect=[clean, (clean[0], True)]
                ),
                self.assertRaisesRegex(ValueError, "changed"),
            ):
                inno.compile_installer(out, compiler)
            self.assertFalse(installer.exists())
            self.assertFalse(latest.exists())
            self.assertEqual(
                json.loads(report_file.read_text(encoding="utf-8")), report
            )
            with patch.object(stage, "source_revision", return_value=clean):
                with (
                    patch.object(inno, "MAX_UPDATE_BYTES", 1),
                    self.assertRaisesRegex(ValueError, "size"),
                ):
                    inno.compile_installer(out, compiler)
                self.assertFalse(latest.exists())
                stage.write_report(report_file, {**report, "version": "2.12.0"})
                with self.assertRaisesRegex(ValueError, "version"):
                    inno.compile_installer(out, compiler)
                stage.write_report(report_file, report)
                self.assertEqual(inno.compile_installer(out, compiler), installer)
                with self.assertRaisesRegex(FileExistsError, "latest.json"):
                    inno.compile_installer(out, compiler)
        self.assertFalse((self.app / "latest.json").exists())
        self.assertEqual(
            json.loads(latest.read_text(encoding="utf-8")),
            {
                "version": "2.11.0",
                "notes": "PDFMathTranslate 2.11.0",
                "url": "https://github.com/zrws/PDFMathTranslate-next/releases/download/v2.11.0/"
                + installer.name,
                "size": installer.stat().st_size,
                "sha256": runtime.digest(installer),
            },
        )
        self.assertEqual(
            json.loads(report_file.read_text(encoding="utf-8"))["latest_sha256"],
            runtime.digest(latest),
        )

    def test_pin_count_matches_native_layout_and_ocr(self):
        rows = list(stage.inventory())
        self.assertEqual(sum(1 for _, _, algo in rows if algo == "sha3_256"), 35)
        self.assertEqual(sum(1 for _, _, algo in rows if algo == "sha256"), 3)
        self.assertEqual(sum(bool(row.get("source")) for _, row, _ in rows), 3)
        self.assertTrue(
            all(path.parts[0] in ("fonts", "models") for path, _, _ in rows)
        )

    def test_offline_assets_accept_layout_only_and_reject_partial_ocr(self):
        model = Path("models/layout.onnx")
        (self.inputs / "models").mkdir()
        (self.inputs / model).write_bytes(b"layout")
        rows = [
            (
                model,
                {"bytes": 6, "sha3_256": hashlib.sha3_256(b"layout").hexdigest()},
                "sha3_256",
            )
        ]
        entry = {
            "bytes": 3,
            "source": "fixture",
            "sha256": hashlib.sha256(b"ocr").hexdigest(),
        }
        rows.extend((Path(f"models/ocr{n}.onnx"), entry, "sha256") for n in range(3))
        with patch.object(stage, "inventory", return_value=rows):
            self.assertEqual(
                stage.stage_assets(self.app, self.inputs), {"files": 1, "bytes": 6}
            )
            (self.inputs / rows[1][0]).write_bytes(b"ocr")
            with self.assertRaisesRegex(ValueError, "Incomplete OCR"):
                stage.stage_assets(self.root / "partial", self.inputs)
            for path, *_ in rows[2:]:
                (self.inputs / path).write_bytes(b"ocr")
            expected = {"files": 4, "bytes": 15}
            self.assertEqual(
                stage.stage_assets(self.root / "full", self.inputs), expected
            )
            self.assertEqual(
                stage.stage_assets(
                    self.root / "other", self.inputs, self.inputs / "models"
                ),
                expected,
            )
            (self.inputs / rows[2][0]).write_bytes(b"bad")
            with self.assertRaisesRegex(ValueError, "sha256"):
                stage.stage_assets(self.root / "corrupt", self.inputs)

    def test_math_fallbacks_and_licenses(self):
        stage.stage_symbols(self.app)
        self.assertEqual(len(list((self.app / "resources/symbols").glob("*.ttf"))), 2)
        self.assertEqual(
            len(list((self.app / "licenses/resources").glob("*-OFL.txt"))), 2
        )

    def test_seed_validates_bytes_and_never_recurses_into_a_user_cache(self):
        path = Path("models/model.onnx")
        row = {"bytes": 4, "sha256": hashlib.sha256(b"tiny").hexdigest()}
        (self.inputs / path).parent.mkdir()
        (self.inputs / path).write_bytes(b"fake")
        (self.inputs / "keyfile").write_text("private", encoding="utf-8")
        (self.app / "portable.marker").touch()
        stage.stage_symbols(self.app)
        report = {
            "portable": True,
            "target": "linux-x64",
            **stage.manifest(self.app, "linux-x64"),
        }
        stage.write_report(self.root / "build-report.json", report)
        with patch.object(stage, "inventory", return_value=[(path, row, "sha256")]):
            with self.assertRaises(ValueError):
                seed.seed(self.app, self.inputs, None)
            self.assertFalse((self.app / "resources/babeldoc").exists())
            (self.inputs / path).write_bytes(b"tiny")
            (self.app / "history").touch()
            with self.assertRaises(ValueError):
                seed.seed(self.app, self.inputs, None)
            (self.app / "history").unlink()
            self.assertEqual(
                seed.seed(self.app, self.inputs, None), {"files": 1, "bytes": 4}
            )
        self.assertEqual((self.app / "resources/babeldoc" / path).read_bytes(), b"tiny")
        self.assertFalse((self.app / "resources/babeldoc/keyfile").exists())
        self.assertTrue(
            (self.app / "resources/symbols/NotoSansMath-Regular.ttf").is_file()
        )
        new = json.loads((self.root / "build-report.json").read_text(encoding="utf-8"))
        self.assertEqual(
            new["owned_manifest_sha256"], runtime.digest(self.app / "owned-files.tsv")
        )


if __name__ == "__main__":
    unittest.main()
