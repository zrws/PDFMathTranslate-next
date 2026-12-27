"""Stage a native Windows desktop or Linux CLI from a Cargo release directory.

Run rust-runtime.py first. This step is offline, uses Python 3.11+ standard
library and Cargo metadata, and reads only a fixed list of payload files.
"""

import argparse
import importlib
import json
import mmap
import shutil
import struct
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path

runtime = importlib.import_module("rust-runtime")
BUILD = Path(__file__).resolve().parent
REPO = BUILD.parent
HOST = REPO / "desktop/RustHost"
WEB = REPO / "desktop/EasyUi.Web"
ASSETS = REPO / "source/pdf2zh_next/desktop/assets.lock.json"
OCR = HOST / "service/src/ocr.lock.json"
REPOSITORY = "https://github.com/zrws/PDFMathTranslate-next"
TARGETS = {
    "windows-x64": "x86_64-pc-windows-gnu",
    "linux-x64": "x86_64-unknown-linux-gnu",
}
SOURCE_ZIP = "licenses/source.zip"

# Only the native application and its build inputs. Explicitly name binary
# resources even in source directories, never an entire checkout or a dist tree.
SOURCE_FILES = frozenset(
    [
        ".gitattributes",
        ".gitignore",
        "README.md",
        "LICENSE",
        "SOURCES.md",
        "使用说明.md",
        "build-portable-exe.ps1",
        "pdf2zh-portable.ps1",
        "start-gui.ps1",
        "start-gui-direct.py",
        "start-webui.py",
        "bindings/python/README.md",
        "bindings/python/pyproject.toml",
        "bindings/python/_pdf2zh_native_cli.py",
        "build/build-release.ps1",
        "build/build-rust.ps1",
        "build/generate-icon.ps1",
        "build/installer.iss",
        "build/languages/ChineseSimplified.isl",
        "build/assets/wizard-dark.png",
        "build/assets/wizard-light.png",
        "build/licenses/webview2-rs-MIT.txt",
        "build/RUST_NOTICES.md",
        "build/rust-OFL.txt",
        "build/rust-RapidOCR-MODEL_LICENSES.md",
        "build/rust-fonts.txt",
        "build/rust-cmaps.py",
        "build/rust-distribution.md",
        "build/rust-inno.py",
        "build/rust-quickstart.txt",
        "build/rust-runtime.lock.json",
        "build/rust-runtime.py",
        "build/seed-rust-assets.py",
        "build/stage-rust.py",
        "launcher/Assets/app.ico",
        "source/LICENSE",
        # Only source inputs needed by the optional compatibility wheel and
        # its settings tests. Do not include the obsolete Python PDF worker.
        "source/pdf2zh_next/config/__init__.py",
        "source/pdf2zh_next/config/cli_env_model.py",
        "source/pdf2zh_next/config/main.py",
        "source/pdf2zh_next/config/model.py",
        "source/pdf2zh_next/config/translate_engine_model.py",
        "source/pdf2zh_next/const.py",
        "source/pdf2zh_next/desktop/__init__.py",
        "source/pdf2zh_next/desktop/call_history.py",
        "source/pdf2zh_next/desktop/policy.py",
        "source/pdf2zh_next/translator/base_rate_limiter.py",
        "source/pdf2zh_next/translator/rate_limiter/qps_rate_limiter.py",
        "source/pdf2zh_next/desktop/assets.lock.json",
        "desktop/README.md",
        "desktop/EasyUi.Web/EASYUI-LICENSE",
        "desktop/EasyUi.Web/collect-licenses.mjs",
        "desktop/EasyUi.Web/index.html",
        "desktop/EasyUi.Web/installer-artwork/image.tsx",
        "desktop/EasyUi.Web/installer-artwork/index.html",
        "desktop/EasyUi.Web/package.json",
        "desktop/EasyUi.Web/package-lock.json",
        "desktop/EasyUi.Web/src/assets/app-mark.png",
        "desktop/EasyUi.Web/tailwind.config.js",
        "desktop/EasyUi.Web/tsconfig.json",
        "desktop/EasyUi.Web/upstream.json",
        "desktop/EasyUi.Web/vite.config.ts",
        "desktop/RustHost/.cargo/config.toml",
        "desktop/RustHost/Cargo.lock",
        "desktop/RustHost/Cargo.toml",
        "desktop/RustHost/README.md",
        "desktop/RustHost/app.rc",
        "desktop/RustHost/build.rs",
        "desktop/RustHost/engine/Cargo.toml",
        "desktop/RustHost/service/Cargo.toml",
        "desktop/RustHost/service/providers.md",
        "desktop/RustHost/service/settings.md",
        "desktop/RustHost/service/webui.md",
        "desktop/RustHost/service/src/ocr.lock.json",
        "desktop/RustHost/service/src/settings/defaults.json",
        "desktop/RustHost/service/src/settings/fixtures/python-snapshot.json",
        "desktop/RustHost/service/src/settings/languages.json",
        "desktop/RustHost/resources/symbols/NotoSansMath-Regular.ttf",
        "desktop/RustHost/resources/symbols/NotoSansSymbols2-Regular.ttf",
        "desktop/RustHost/resources/symbols/notosansmath-OFL.txt",
        "desktop/RustHost/resources/symbols/notosanssymbols2-OFL.txt",
        "desktop/RustHost/vendor/brayer/Cargo.toml",
        "desktop/RustHost/vendor/brayer/LICENSE-ADOBE-CMAP",
        "desktop/RustHost/vendor/brayer/LICENSE-APACHE",
        "desktop/RustHost/vendor/brayer/LICENSE-MIT",
        "desktop/RustHost/vendor/brayer/NOTICE",
        "desktop/RustHost/vendor/brayer/UPSTREAM.md",
        "desktop/RustHost/vendor/brayer/resources/adobe-cmaps.bin",
        "desktop/RustHost/vendor/brayer/tests/fixtures/math-page.pdf",
        "desktop/RustHost/vendor/brayer/tests/fixtures/math-page.tex",
        "desktop/RustHost/vendor/brayer/tests/fixtures/sample-scan.pdf",
        "desktop/RustHost/vendor/brayer/tests/fixtures/sample.pdf",
        "tests/native/easyui-layout.cjs",
        "tests/native/easyui-interactions.cjs",
        "tests/native/easyui-safety.cjs",
        "tests/native/easyui-reader-safety.cjs",
        "tests/native/easyui-model-safety.cjs",
        "tests/native/rust-easyui.cjs",
        "tests/native/rust-easyui-scenario.cjs",
        "tests/native/rust-legacy-easyui.cjs",
        "tests/native/rust-window.ps1",
        "tests/native/rust-workflow.py",
        "tests/native/rust-webview.cjs",
        "tests/native/rust-easyui.md",
        "tests/native/rust-distribution.py",
        "tests/native/rust-distribution.ps1",
        "tests/native/rust-bindings.py",
        "tests/native/rust-binding-asgi.py",
        "tests/native/rust-binding-contracts.py",
        "tests/native/rust-cli.py",
        "tests/native/rust-cli-aliases.py",
        "tests/native/rust-cli-migration.py",
        "tests/native/rust-documents.py",
        "tests/native/rust-cli-assets.py",
        "tests/native/rust-cli-glossary.py",
        "webui/README.md",
        "webui/app.js",
        "webui/i18n.js",
        "webui/index.html",
        "webui/styles.css",
        "webui/ui.css",
    ]
)
SOURCE_DIRS = {
    "bindings/python/pdf2zh_next/": (".py",),
    "desktop/EasyUi.Web/src/": (".ts", ".tsx", ".css"),
    "desktop/RustHost/src/": (".rs",),
    "desktop/RustHost/engine/src/": (".rs",),
    "desktop/RustHost/service/src/": (".rs",),
    "desktop/RustHost/vendor/brayer/src/": (".rs",),
}
digest = runtime.digest


def copy(source, target, expected=None, algorithm="sha256", executable=False):
    runtime.regular(source)
    target.parent.mkdir(parents=True, exist_ok=True)
    with source.open("rb") as src, target.open("xb") as out:
        shutil.copyfileobj(src, out, 1024 * 1024)
    if expected and digest(target, algorithm) != expected.lower():
        raise ValueError(f"Invalid {algorithm} for {source}")
    target.chmod(0o755 if executable else 0o644)


def inventory():
    rows = [
        (row, "sha3_256")
        for row in json.loads(ASSETS.read_text(encoding="utf-8"))
        if row["path"].startswith(("fonts/", "models/"))
    ]
    rows.extend((row, "sha256") for row in json.loads(OCR.read_text(encoding="utf-8")))
    seen = set()
    for row, algorithm in rows:
        path = Path(row["path"])
        if (
            path.anchor
            or len(path.parts) != 2
            or ".." in path.parts
            or path.parts[0] not in ("fonts", "models")
            or path.suffix not in (".ttf", ".onnx")
            or path.name.casefold() in seen
        ):
            raise ValueError(f"Invalid resource path in lock file: {path}")
        seen.add(path.name.casefold())
        yield path, row, algorithm


def stage_assets(app, assets, ocr=None):
    """Copy only pinned font/model files, never a cache tree or user profile."""
    # A normal --warmup cache has all layout assets but no OCR models.
    # Treat the optional model set as a unit, as the native importer does.
    files = list(inventory())
    models = [assets / path for path, entry, _ in files if entry.get("source")]
    if ocr is None and models:
        found = [path.exists() or path.is_symlink() for path in models]
        if any(found) and not all(found):
            raise ValueError(
                "Incomplete OCR model set. Use --warmup --ocr or supply --ocr."
            )
        if not any(found):
            files = [row for row in files if not row[1].get("source")]
    rows = []
    for path, entry, algorithm in files:
        source = ocr / path.name if ocr and entry.get("source") else assets / path
        if runtime.regular(source).stat().st_size != entry["bytes"]:
            raise ValueError(f"Resource has unexpected size: {source}")
        copy(source, app / "resources/babeldoc" / path, entry[algorithm], algorithm)
        rows.append(entry)
    return {"files": len(rows), "bytes": sum(row["bytes"] for row in rows)}


def metadata(target):
    output = subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
            "--filter-platform",
            TARGETS[target],
        ],
        cwd=HOST,
    )
    meta = json.loads(output)
    names = {"pdfmath-service"}
    if target == "windows-x64":
        names.add("pdfmathtranslate-host")
    # cargo metadata returns the entire workspace, including the Windows host
    # for a Linux CLI build. Follow just this target's dependency graph.
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    pending = [
        key
        for key, pkg in packages.items()
        if pkg["name"] in names and not pkg["source"]
    ]
    if len(pending) != len(names):
        raise ValueError("Missing workspace package in Cargo metadata")
    seen = set()
    while pending:
        key = pending.pop()
        if key in seen:
            continue
        seen.add(key)
        for dep in nodes[key]["deps"]:
            if any(d["kind"] != "dev" for d in dep["dep_kinds"]):
                pending.append(dep["pkg"])
    return [packages[key] for key in sorted(seen) if packages[key]["source"]]


def stage_symbols(app):
    # Google Fonts d50d12f162efc7bde4ce60f64b03949c56c9f317, ofl/notosans{math,symbols2}.
    files = {
        "NotoSansMath-Regular.ttf": "3f495fe933c06786e4d5f6d86b8ee70b6753a68ee3b9d87528726de0f6e2c47d",
        "NotoSansSymbols2-Regular.ttf": "7d5fb73b7ca67a6798101741f5d280a3d016a56a197afcd4199dbb57b4b82a21",
    }
    for name, digest in files.items():
        copy(
            HOST / "resources/symbols" / name, app / "resources/symbols" / name, digest
        )
    for name in ("notosansmath-OFL.txt", "notosanssymbols2-OFL.txt"):
        copy(HOST / "resources/symbols" / name, app / "licenses/resources" / name)


def rust_licenses(app, target, packages):
    dest = app / "licenses"
    dest.mkdir(exist_ok=True)
    copy(REPO / "source/LICENSE", app / "LICENSE")
    copy(BUILD / "RUST_NOTICES.md", app / "THIRD_PARTY_NOTICES.md")
    copy(BUILD / "rust-quickstart.txt", app / "START-HERE.txt")
    copy(HOST / "Cargo.lock", dest / "Cargo.lock")
    copy(runtime.LOCK, dest / runtime.LOCK.name)
    for filename in (
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "LICENSE-ADOBE-CMAP",
        "NOTICE",
        "UPSTREAM.md",
    ):
        copy(HOST / "vendor/brayer" / filename, dest / "brayer" / filename)
    # Licenses also travel with the small package: the application can install
    # the locked resources on demand at first use.
    for source, name in (
        (ASSETS, "assets.lock.json"),
        (OCR, "ocr.lock.json"),
        (BUILD / "rust-OFL.txt", "OFL.txt"),
        (BUILD / "rust-fonts.txt", "fonts.txt"),
        (BUILD / "rust-RapidOCR-MODEL_LICENSES.md", "RapidOCR-MODEL_LICENSES.md"),
    ):
        copy(source, dest / "resources" / name)
    roots = {pkg["name"]: Path(pkg["manifest_path"]).parent for pkg in packages}
    with (dest / "rust-dependencies.txt").open("x", encoding="utf-8") as output:
        for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
            root = Path(pkg["manifest_path"]).parent
            print(
                pkg["name"],
                pkg["version"],
                pkg["license"] or "",
                pkg["repository"] or "",
                file=output,
            )
            notices = {
                p
                for p in root.iterdir()
                if p.is_file()
                and p.name.lower().startswith(
                    ("license", "licence", "copying", "notice", "copyright")
                )
            }
            if pkg["license_file"]:
                notices.add(root / pkg["license_file"])
            # Some split crates exclude upstream repository licenses when
            # publishing the prebuilt import libraries to crates.io.
            if pkg["name"].startswith("webview2-com"):
                notices.add(BUILD / "licenses/webview2-rs-MIT.txt")
            if pkg["name"] == "winapi-x86_64-pc-windows-gnu":
                notices.update(
                    roots["winapi"] / name for name in ("LICENSE-MIT", "LICENSE-APACHE")
                )
            if not notices:
                raise ValueError(f"License not found for {root.name}")
            for path in sorted(notices):
                print(
                    path.name,
                    path.read_text(encoding="utf-8-sig"),
                    sep="\n",
                    file=output,
                )
    sysroot = Path(
        subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    )
    copy(
        sysroot / "share/doc/rust/COPYRIGHT-library.html",
        dest / "COPYRIGHT-library.html",
    )
    if target == "windows-x64":
        dll = roots["webview2-com-sys"] / "x64/WebView2Loader.dll"
        runtime.verify(app / dll.name, digest(dll))
        copy(WEB / "dist/THIRD-PARTY-LICENSES.txt", dest / "THIRD-PARTY-LICENSES.txt")
        copy(WEB / "EASYUI-LICENSE", dest / "EASYUI-LICENSE")


def check_binary(path, target, host=False):
    """Identify the binary without executing cross-compiled artifacts."""
    with (
        runtime.regular(path).open("rb") as src,
        mmap.mmap(src.fileno(), 0, access=mmap.ACCESS_READ) as data,
    ):
        if target == "windows-x64":
            if data[:2] != b"MZ" or len(data) < 64:
                raise ValueError(f"Missing Windows PE header: {path}")
            pe = struct.unpack_from("<I", data, 60)[0]
            if data[pe : pe + 6] != b"PE\0\0\x64\x86":
                raise ValueError(f"Expected x64 Windows program: {path}")
            if host:
                web = WEB / "dist"
                for asset in (web / "index.html", *sorted((web / "assets").iterdir())):
                    if data.find(runtime.regular(asset).read_bytes()) == -1:
                        raise ValueError(f"Rebuild host after changing EasyUI: {asset}")
        elif data[:6] != b"\x7fELF\x02\x01" or data[18:20] != b"\x3e\x00":
            raise ValueError(f"Expected x64 Linux program: {path}")


def stage_components(app, args):
    windows = args.target == "windows-x64"
    release = args.release_dir
    service = "pdf2zh.exe" if windows else "pdf2zh"
    check_binary(release / service, args.target)
    copy(release / service, app / service, executable=True)
    report = {
        "service_sha256": digest(app / service),
        "service_bytes": (app / service).stat().st_size,
    }
    if windows:
        host = "PDFMathTranslate.exe"
        check_binary(release / host, args.target, host=True)
        copy(release / host, app / host, executable=True)
        report.update(
            host_sha256=digest(app / host), host_bytes=(app / host).stat().st_size
        )
    deps = (
        args.runtime / args.target
        if (args.runtime / args.target).is_dir()
        else args.runtime
    )
    components = runtime.components(args.target, args.app_local_crt)
    for component in components.values():
        for row in component["files"]:
            path = Path(row["path"])
            copy(deps / path, app / path, row["sha256"])
    stage_symbols(app)
    report["runtime_archives"] = {key: row["sha256"] for key, row in components.items()}
    return report


def manifest(app, target):
    # Inno's SafeOwnedPath expects Windows separators and a UTF-8 BOM also
    # when cross-staging the Windows installer from Linux.
    win = target == "windows-x64"
    output = app / "owned-files.tsv"
    files = sorted(path for path in app.rglob("*") if path.is_file() and path != output)
    rows = []
    for path in files:
        name = path.relative_to(app).as_posix()
        root = name.partition("/")[0].casefold()
        if root in {
            "home",
            "config",
            ".config",
            "work",
            "cache",
            ".cache",
            "logs",
            "downloads",
            "outputs",
            "pdf2zh_files",
        }:
            raise ValueError(f"Unexpected user data file: {name}")
        if path.suffix.lower() in {".pyd", ".py", ".pyc", ".whl", ".nupkg", ".vsix"}:
            raise ValueError(f"Unexpected build input in runtime: {name}")
        if win:
            name = name.replace("/", "\\")
        rows.append(name + "|" + digest(runtime.regular(path)).upper())
    output.write_text(
        "\n".join(rows) + "\n",
        encoding="utf-8-sig" if win else "utf-8",
        newline="\r\n" if win else "\n",
    )
    return {
        "owned_manifest_sha256": digest(output),
        "payload_files": len(files) + 1,
        "payload_bytes": sum(p.stat().st_size for p in [*files, output]),
    }


def verify_manifest(app, report):
    ownership = app / "owned-files.tsv"
    runtime.verify(ownership, report["owned_manifest_sha256"])
    # Never publish a live app directory. Reject symlinks and both unknown
    # and modified files before passing the directory to Inno Setup.
    original = ownership.read_bytes()
    rows = {}
    for row in original.decode("utf-8-sig").splitlines():
        name, expected = row.split("|")
        rows[name.replace("\\", "/")] = expected.lower()
    for path in app.rglob("*"):
        if (
            path.name == "home"
            or path.is_symlink()
            or getattr(path.lstat(), "st_file_attributes", 0) & 0x400
        ):
            raise ValueError(f"Not a clean staging directory: {path}")
        if path.is_file() and path != ownership:
            key = path.relative_to(app).as_posix()
            runtime.verify(path, rows.pop(key, None))
    if rows:
        raise ValueError("Missing files in staging directory")
    return original


def source_revision():
    if not (REPO / ".git").exists():
        return None, True
    head = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=REPO, text=True
    ).strip()
    dirty = bool(
        subprocess.check_output(
            ["git", "status", "--porcelain", "--untracked-files=normal"], cwd=REPO
        )
    )
    return head, dirty


def source_archive(app, commit):
    """Archive selected blobs from the build's commit, not mutable working files."""
    records = subprocess.check_output(
        [
            "git",
            "ls-tree",
            "-r",
            "-z",
            commit,
            "--",
            *sorted(SOURCE_FILES),
            *SOURCE_DIRS,
        ],
        cwd=REPO,
    )
    files = set()
    for record in records.split(b"\0"):
        if not record:
            continue
        metadata, raw_name = record.split(b"\t", 1)
        name = raw_name.decode("utf-8")
        if name not in SOURCE_FILES and not any(
            name.startswith(folder) and name.endswith(suffixes)
            for folder, suffixes in SOURCE_DIRS.items()
        ):
            continue
        if metadata.split()[0] not in (b"100644", b"100755") or "\\" in name:
            raise ValueError(f"Expected a regular source file: {name}")
        files.add(name)
    missing = SOURCE_FILES - files
    if missing or any(
        not any(path.startswith(folder) for path in files) for folder in SOURCE_DIRS
    ):
        raise ValueError(f"Incomplete source tree in {commit}: {sorted(missing)}")
    path = app / SOURCE_ZIP
    path.parent.mkdir(exist_ok=True)
    prefix = f"PDFMathTranslate-{commit[:12]}/"
    with path.open("xb") as output:
        subprocess.run(
            [
                "git",
                "--literal-pathspecs",
                "archive",
                "--format=zip",
                "-1",
                f"--prefix={prefix}",
                commit,
                "--",
                *sorted(files),
            ],
            cwd=REPO,
            stdout=output,
            check=True,
        )
    with zipfile.ZipFile(path) as archive:
        names = {info.filename for info in archive.infolist() if not info.is_dir()}
        if archive.comment != commit.encode("ascii") or names != {
            prefix + name for name in files
        }:
            raise ValueError("Source archive differs from the requested Git tree")
    return {
        "file": SOURCE_ZIP,
        "bytes": path.stat().st_size,
        "sha256": digest(path),
        "files": len(files),
    }


def write_report(path, report):
    path.write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )


def bundle(app, out, report):
    prefix = f"PDFMathTranslate-{report['version']}-{report['target']}"
    if report["channel"] == "rust-preview":
        prefix += "-preview"
    if report["target"] == "windows-x64":
        path = out / (prefix + ".zip")
        with zipfile.ZipFile(
            path, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as archive:
            for file in sorted(app.rglob("*")):
                if file.is_file():
                    archive.write(file, prefix + "/" + file.relative_to(app).as_posix())
    else:
        path = out / (prefix + ".tar.gz")

        def permissions(info):
            # A portable tarball must not inherit the build machine's account
            # names, private umask, or filesystem ownership.
            info.uid = info.gid = 0
            info.uname = info.gname = "root"
            info.mode = (
                0o755 if info.isdir() or info.name == prefix + "/pdf2zh" else 0o644
            )
            return info

        with tarfile.open(path, "x:gz", compresslevel=6) as archive:
            archive.add(app, arcname=prefix, filter=permissions)
    return {"file": path.name, "bytes": path.stat().st_size, "sha256": digest(path)}


def stage(args):
    if args.installed and not args.stable:
        raise ValueError(
            "Preview builds need a portable home. Use --installed only with --stable."
        )
    commit, dirty = source_revision()
    if args.include_source and (not commit or dirty):
        raise ValueError(
            "Use --include-source only from a clean, committed Git checkout"
        )
    if args.stable and dirty:
        raise ValueError("Build stable releases only from a clean checkout")
    if args.target != "windows-x64" and args.app_local_crt:
        raise ValueError("The optional Microsoft CRT applies to Windows only")
    if args.ocr and not args.assets:
        raise ValueError("--ocr requires --assets")
    version = tomllib.loads((HOST / "service/Cargo.toml").read_text(encoding="utf-8"))[
        "package"
    ]["version"]
    if (
        version
        != tomllib.loads((HOST / "Cargo.toml").read_text(encoding="utf-8"))["package"][
            "version"
        ]
    ):
        raise ValueError("The CLI and desktop version must match")
    out = args.out.absolute()
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        raise ValueError(f"Use a new or empty output directory: {out}")
    report = {
        "version": version,
        "target": args.target,
        "channel": "stable" if args.stable else "rust-preview",
        "source_commit": commit,
        "source_dirty": dirty,
        "cargo_lock_sha256": digest(HOST / "Cargo.lock"),
        "runtime_lock_sha256": digest(runtime.LOCK),
        "portable": not args.installed,
    }
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        root = Path(tmp)
        app = root / "app"
        app.mkdir()
        report.update(stage_components(app, args))
        rust_licenses(app, args.target, metadata(args.target))
        if args.include_source:
            report["source_archive"] = source_archive(app, commit)
        if args.assets:
            report["resources"] = stage_assets(app, args.assets, args.ocr)
        write_report(
            app / "version.json",
            {
                "version": version,
                "channel": "stable" if args.stable else "preview",
                "source": f"{REPOSITORY}/tree/{commit}"
                if commit and args.stable
                else REPOSITORY,
                "commit": commit,
                "modified": dirty,
                **({"local_source": SOURCE_ZIP} if args.include_source else {}),
            },
        )
        if not args.installed:
            (app / "portable.marker").touch()
        if not args.stable:
            (app / "rust-preview.marker").touch()
        report.update(manifest(app, args.target))
        if args.archive:
            report["archive"] = bundle(app, root, report)
        if args.include_source and source_revision() != (commit, False):
            raise ValueError(
                "Source checkout changed while staging. Rebuild from a clean commit"
            )
        write_report(root / "build-report.json", report)
        for path in root.iterdir():
            path.rename(out / path.name)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument(
        "--runtime", type=Path, required=True, help="Output from rust-runtime.py"
    )
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--assets",
        type=Path,
        help="Include verified layout assets and any complete OCR set",
    )
    parser.add_argument(
        "--ocr",
        type=Path,
        help="Optional separate directory of the three OCR model files",
    )
    parser.add_argument(
        "--app-local-crt",
        action="store_true",
        help="Include the Microsoft VC143 native runtime",
    )
    parser.add_argument(
        "--archive",
        action="store_true",
        help="Also produce a zip (Windows) or tar.gz (Linux)",
    )
    parser.add_argument(
        "--include-source",
        action="store_true",
        help="Bundle licenses/source.zip from a clean Git commit",
    )
    parser.add_argument("--stable", action="store_true")
    parser.add_argument(
        "--installed",
        action="store_true",
        help="Use the OS data location (requires --stable)",
    )
    report = stage(parser.parse_args())
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
