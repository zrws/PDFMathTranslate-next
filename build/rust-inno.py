"""Compile an unused stage with Inno Setup, on Windows or under Wine."""
import argparse
import importlib
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

stage = importlib.import_module("stage-rust")

# Keep this cap in sync with the Windows desktop updater in src/update.rs.
MAX_UPDATE_BYTES = 2 * 1024 * 1024 * 1024


def native_path(path):
    absolute = str(path.resolve())
    if os.name == "nt":
        return absolute
    return "Z:" + absolute.replace("/", "\\")


def compile_installer(out, compiler, wine=None):
    report_file = out / "build-report.json"
    report = json.loads(stage.runtime.regular(report_file).read_text(encoding="utf-8-sig"))
    if report["target"] != "windows-x64" or report["channel"] not in ("stable", "rust-preview"):
        raise ValueError("Expected a staged Windows desktop build")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", report["version"]):
        raise ValueError("Invalid installer version")
    app = out / "app"
    if app.is_symlink() or getattr(app.lstat(), "st_file_attributes", 0) & 0x400:
        raise ValueError("The application directory must not be a link")
    stage.verify_manifest(app, report)
    version = report["version"]
    flags = []
    stable = report["channel"] == "stable"
    if (app / "rust-preview.marker").is_file() != (not stable):
        raise ValueError("The preview marker does not match the release channel")
    if report["portable"] != (app / "portable.marker").is_file() or (not stable and not report["portable"]):
        raise ValueError("Preview installers require a portable home. Verify portable.marker and the build report.")
    if stable:
        if report["portable"] or report["source_dirty"] or stage.source_revision() != (report["source_commit"], False):
            raise ValueError("Rebuild with --stable --installed from unchanged release sources")
        info = json.loads(stage.runtime.regular(app / "version.json").read_text(encoding="utf-8-sig"))
        if info.get("version") != version or info.get("channel") != "stable" or info.get("modified") is not False:
            raise ValueError("The installed version does not match the stable release report")
        flags.append("/DRustStable=1")
    else:
        version += "-rust-preview"
        flags.extend(("/DRustPreview=1", "/DAppGuid=PDFMathTranslateNext-Rust-Preview",
                      "/DAppGroup=PDFMathTranslate Rust Preview"))
    if "vc143" in report["runtime_archives"]:
        flags.append("/DRustLocalCRT=1")
    setup = out / f"PDFMathTranslate-Setup-{version}.exe"
    latest = out / "latest.json"
    if latest.exists() or latest.is_symlink():
        raise FileExistsError("Use a fresh stage without a pre-existing latest.json")
    if setup.exists() or setup.is_symlink():
        raise FileExistsError(f"Installer already exists: {setup}")
    program = [str(stage.runtime.regular(compiler).resolve())]
    if os.name != "nt":
        program.insert(0, wine or os.environ.get("WINE", "wine"))
    # Publish the installer only when compilation succeeded and no files in
    # the staged tree changed while the compiler was reading the source.
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        pending = Path(tmp)
        subprocess.run([
            *program, "/Q", *flags, f"/DAppVersion={version}",
            f"/DPayloadRoot={native_path(app)}", f"/DInstallerOutputDir={native_path(pending)}",
            native_path(stage.BUILD / "installer.iss"),
        ], cwd=stage.REPO, check=True)
        stage.verify_manifest(app, report)
        if stable and stage.source_revision() != (report["source_commit"], False):
            raise ValueError("Release sources changed while compiling the installer")
        result = stage.runtime.regular(pending / setup.name)
        report.update(installer_sha256=stage.digest(result), installer_bytes=result.stat().st_size)
        if stable:
            if not 0 < report["installer_bytes"] <= MAX_UPDATE_BYTES:
                raise ValueError("Installer size outside the supported desktop update range")
            # Only produce a local file. Both desktop generations discover
            # this asset in the latest GitHub Release, never in the app tree.
            stage.write_report(pending / latest.name, {
                "version": version,
                "url": f"{stage.REPOSITORY}/releases/download/v{version}/{setup.name}",
                "sha256": report["installer_sha256"],
                "size": report["installer_bytes"],
                "notes": f"PDFMathTranslate {version}",
            })
            report["latest_sha256"] = stage.digest(pending / latest.name)
        stage.write_report(pending / "report", report)
        result.rename(setup)
        (pending / "report").replace(report_file)
        if stable:
            (pending / latest.name).rename(latest)
    return setup


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage", required=True, type=Path, help="Folder with app/ and build-report.json")
    parser.add_argument("--iscc", required=True, type=Path, help="Inno Setup compiler ISCC.exe")
    parser.add_argument("--wine", help="Optional Wine binary on Linux (defaults to WINE or wine)")
    args = parser.parse_args()
    print(compile_installer(args.stage, args.iscc, args.wine))


if __name__ == "__main__":
    main()
