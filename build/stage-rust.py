"""Stage the Rust desktop from the locked 2.9.3 runtime without user data."""
import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SITE = Path("uv-tools/pdf2zh-next/Lib/site-packages")
BASELINE = REPO / "docs/verification/native-desktop/windows-2.9.3/build-report.json"
LOADER_SHA = "86545B66CDB0603BC26B626FB9AD610CB6E71F28D468F5EA66DF23B03DDA96D5"


def digest(path, algorithm="sha256"):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algorithm).hexdigest().upper()


def copy(source, target, expected=None):
    target.parent.mkdir(parents=True, exist_ok=True)
    if not source.is_file() or source.is_symlink() or target.exists():
        raise ValueError(f"invalid source or duplicate target {target}")
    shutil.copyfile(source, target)
    if expected and digest(target) != expected.upper():
        raise ValueError(f"hash mismatch {target}")


def runtime(source, app):
    manifest = source / "owned-files.tsv"
    baseline = json.loads(BASELINE.read_text(encoding="utf-8-sig"))
    if digest(manifest) != baseline["owned_manifest_sha256"]:
        raise ValueError("Expected the original 2.9.3 owned-files.tsv")
    for line in manifest.read_text(encoding="utf-8-sig").splitlines():
        name, sha = line.split("|")
        rel = Path(name)
        if rel.is_relative_to(SITE / "pdf2zh_next"):
            continue  # Current product source is staged separately.
        if rel.parts[0] in {"uv-python", "uv-tools"} or rel.as_posix() in {
            "LICENSE", "licenses/WebView2-LICENSE.txt", "licenses/WebView2-NOTICE.txt"
        }:
            copy(source / rel, app / rel, sha)
    return baseline


def rust_components(app, meta, binary):
    copy(binary, app / "PDFMathTranslate.exe")
    copy(binary.with_name("pdfmath_core.dll"), app / SITE / "pdf2zh_next/desktop/pdfmath_core.dll")
    notices = app / "licenses/rust-dependencies.txt"
    with notices.open("w", encoding="utf-8") as output:
        for pkg in meta["packages"]:
            if not pkg["source"]:
                continue
            root = Path(pkg["manifest_path"]).parent
            if pkg["name"] == "webview2-com-sys":
                copy(root / "x64/WebView2Loader.dll", app / "WebView2Loader.dll", LOADER_SHA)
            print(pkg["name"], pkg["version"], pkg["license"], pkg["repository"] or "", file=output)
            licenses = sorted(f for f in root.iterdir() if f.is_file()
                              and f.name.lower().startswith(("license", "licence", "copying", "notice")))
            if pkg["name"].startswith("webview2-com"):
                licenses.append(REPO / "build/licenses/webview2-rs-MIT.txt")
            if not licenses:
                raise ValueError(f"missing license for {root.name}")
            for path in licenses:
                print(path.read_text(encoding="utf-8-sig"), file=output)
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    copy(sysroot / "share/doc/rust/COPYRIGHT-library.html", app / "licenses/COPYRIGHT-library.html")


PREVIEW_WHEEL_SHA = "fc88938046c92a2db33bd1b861046d5286531759f14b1e7b1b4554839bac1c55"
# PyMuPDF 1.26.7 cp310-abi3 Windows x64, pinned to the published PyPI wheel.
PREVIEW_PYMUPDF_SHA = "425b1befe40d41b72eb0fe211711c7ae334db5eb60307e9dd09066ed060cceba"


def stage_rust_il(preview, wheel, pymupdf_wheel):
    """Install the preview-only dependency alongside BabelDOC, not in the base runtime."""
    import zipfile

    for source, prefixes in (
        (wheel, ("babeldoc/", "babeldoc-0.8.2.dist-info/")),
        (pymupdf_wheel, ("pymupdf/", "fitz/", "pymupdf.libs/", "pymupdf-1.26.7.dist-info/")),
    ):
        with zipfile.ZipFile(source) as archive:
            for item in archive.namelist():
                if item.startswith(prefixes):
                    archive.extract(item, preview)
    for required in ("babeldoc/__init__.py", "babeldoc/_rust_il.pyd",
                     "pymupdf/__init__.py", "pymupdf/_extra.pyd",
                     "pymupdf/_mupdf.pyd", "pymupdf/mupdfcpp64.dll",
                     "pymupdf-1.26.7.dist-info/METADATA"):
        if not (preview / required).is_file():
            raise ValueError(f"missing Rust preview dependency: {required}")
    (preview / "rust-il-ready").touch()


def stage_engines(app, wheel, pymupdf_wheel):
    """Local, non-distributable comparison build. Never installed by stable."""
    import os

    sha = "d45e6480f967d2ef297143c93582a11942a15f87"
    if digest(wheel).lower() != PREVIEW_WHEEL_SHA:
        raise ValueError("expected BabelDOC 0.8.2 cp311-abi3-win_amd64")
    if digest(pymupdf_wheel).lower() != PREVIEW_PYMUPDF_SHA:
        raise ValueError("expected PyMuPDF 1.26.7 cp310-abi3-win_amd64")
    checkout = REPO / ".local" / app.parent.name / "brayer"
    git = ["git", "-c", "core.autocrlf=false"]
    mirror = REPO / ".local/rust-audit-0"
    remote = str(mirror) if mirror.is_dir() else "https://github.com/Snowyyyyyy1/brayer.git"
    checkout.mkdir(parents=True)
    for args in (["init"], ["fetch", "--depth=1", remote, sha], ["checkout", "--detach", sha],
                 ["apply", REPO / "build/patches/brayer-desktop.patch"]):
        subprocess.run([*git, *args], cwd=checkout, check=True)
    worker = REPO / "desktop/RustHost/brayer-worker.rs"
    copy(worker.parent / "engine/src/matrix_core.rs", checkout / "src/engine/text_engine/matrix_core.rs")
    copy(worker, checkout / "src/bin/pdfmath-brayer.rs")
    copy(worker.with_name("navigation.rs"), checkout / "src/bin/navigation/mod.rs")
    env = dict(os.environ, RUSTUP_TOOLCHAIN="stable-x86_64-pc-windows-gnu",
               RUSTFLAGS="-C linker=rust-lld.exe", CARGO_PROFILE_DEV_DEBUG="0")
    subprocess.run(["cargo", "--config", "profile.dev.package.brayer.opt-level=2", "build", "--locked", "--bin", "pdfmath-brayer", "-j", "3"],
                   cwd=checkout, env=env, check=True)
    preview = app / SITE / "pdf2zh_next/desktop/rust-preview"
    binary = "pdfmath-brayer.exe"
    copy(Path(env["CARGO_TARGET_DIR"]) / "debug" / binary, preview / binary)
    for name in ("LICENSE-APACHE", "LICENSE-MIT", "NOTICE"):
        copy(checkout / name, app / "licenses/brayer" / name)
    stage_rust_il(preview, wheel, pymupdf_wheel)
    (preview / "enabled").touch()
    return {"brayer": sha, "worker_sha256": digest(preview / binary),
            "babeldoc_wheel": PREVIEW_WHEEL_SHA, "pymupdf_wheel": PREVIEW_PYMUPDF_SHA}


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--payload", type=Path, required=True)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--stable", action="store_true")
    cli.add_argument("--preview-engines", type=Path, metavar="BABELDOC_WHEEL")
    cli.add_argument("--preview-pymupdf", type=Path, metavar="PYMUPDF_WHEEL")
    args = cli.parse_args()
    if bool(args.preview_engines) != bool(args.preview_pymupdf):
        cli.error("--preview-engines and --preview-pymupdf must be provided together")
    if args.stable and args.preview_engines:
        cli.error("experimental engines require a local preview")
    source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=REPO, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain", "-uno"], cwd=REPO))
    if args.stable and dirty:
        raise ValueError("Commit the release sources before building stable")
    out = args.out.resolve()
    if not out.is_relative_to((REPO / "dist").resolve()) or out.drive.upper() == "C:":
        raise ValueError("choose a fresh output on a non-system volume under dist")
    app = out / "app"
    app.mkdir(parents=True, exist_ok=False)
    baseline = runtime(args.payload.resolve(), app)
    product = REPO / ".local" / out.name / "pdf2zh_next"
    subprocess.run([sys.executable, "-B", REPO / "build/copy-product-source.py", "--target", product,
                    "--report", out / "product-source.json"], check=True)
    shutil.copytree(product, app / SITE / product.name)
    patch_lock = REPO / "build/patches/babeldoc/patch-lock.json"
    patch_digest = digest(patch_lock)
    subprocess.run([sys.executable, "-B", REPO / "build/apply-engine-patches.py",
                    "--site-packages", app / SITE], check=True, stdout=subprocess.DEVNULL)
    host = REPO / "desktop/RustHost"
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--offline",
         "--filter-platform", "x86_64-pc-windows-gnu"], cwd=host))
    rust_components(app, meta, args.binary)
    web = REPO / "desktop/EasyUi.Web"
    if (web / "dist/index.html").read_bytes() not in args.binary.read_bytes():
        raise ValueError("Missing embedded UI")
    copy(web / "dist/THIRD-PARTY-LICENSES.txt", app / "licenses/THIRD-PARTY-LICENSES.txt")
    copy(web / "EASYUI-LICENSE", app / "licenses/EASYUI-LICENSE")
    copy(REPO / "build/RUST_NOTICES.md", app / "THIRD_PARTY_NOTICES.md")
    version = tomllib.loads((host / "Cargo.toml").read_text(encoding="utf8"))["package"]["version"]
    channel = "stable" if args.stable else "preview"
    (app / "version.json").write_text(json.dumps({"version": version, "channel": channel}) + "\n", encoding="utf8")
    if not args.stable:
        for name in ("portable.marker", "rust-preview.marker"):
            (app / name).touch()
    engines = stage_engines(app, args.preview_engines, args.preview_pymupdf) if args.preview_engines else None
    files = sorted(f for f in app.rglob("*") if f.is_file())
    manifest = app / "owned-files.tsv"
    with manifest.open("w", encoding="utf-8-sig") as output:
        for path in files:
            print(f"{path.relative_to(app)}|{digest(path)}", file=output)
    report = {
        "channel": "stable" if args.stable else "rust-preview",
        "version": version,
        "source_commit": source,
        "preview_engines": engines,
        "source_dirty": dirty,
        "runtime_manifest_sha256": baseline["owned_manifest_sha256"],
        "cargo_lock_sha256": digest(host / "Cargo.lock"),
        "patch_lock_sha256": patch_digest,
        "host_sha256": digest(app / "PDFMathTranslate.exe"),
        "core_sha256": digest(app / SITE / "pdf2zh_next/desktop/pdfmath_core.dll"),
        "host_bytes": (app / "PDFMathTranslate.exe").stat().st_size,
        "owned_manifest_sha256": digest(manifest),
        "payload_files": len(files) + 1,
        "payload_bytes": sum(p.stat().st_size for p in [*files, manifest]),
        "baseline_payload_bytes": int(baseline["payload_bytes"]),
        "baseline_installer_bytes": baseline["installer_bytes"],
    }
    if digest(patch_lock) != patch_digest:
        raise ValueError("engine patch lock changed while packaging")
    (out / "build-report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
