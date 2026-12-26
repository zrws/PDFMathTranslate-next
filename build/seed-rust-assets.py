"""Add the verified fonts and models to an unused staged native distribution.

Prefer stage-rust.py --assets during creation. This compatibility command
updates the ownership manifest, release report and optional archive together.
"""
import argparse
import importlib
import json
import tempfile
from pathlib import Path

stage = importlib.import_module("stage-rust")


def seed(app, assets, ocr):
    app = app.resolve()
    out = app.parent
    report_file = out / "build-report.json"
    report = json.loads(stage.runtime.regular(report_file).read_text(encoding="utf-8-sig"))
    if not report.get("portable") or "installer_sha256" in report or (app / "resources/babeldoc").exists():
        raise ValueError("Expected an unused portable staging directory without a compiled installer")
    ownership = app / "owned-files.tsv"
    original = stage.verify_manifest(app, report)
    old_archive = report.get("archive")
    if old_archive:
        name = old_archive["file"]
        if Path(name).name != name:
            raise ValueError("Invalid archive name")
        stage.runtime.verify(out / name, old_archive["sha256"])

    with tempfile.TemporaryDirectory(dir=out) as tmp:
        pending = Path(tmp)
        report["resources"] = stage.stage_assets(pending, assets, ocr)
        (app / "resources").mkdir(exist_ok=True)
        (pending / "resources/babeldoc").rename(app / "resources/babeldoc")
        replaced = None
        try:
            report.update(stage.manifest(app, report["target"]))
            if old_archive:
                updated = stage.bundle(app, pending, report)
                if updated["file"] != old_archive["file"]:
                    raise ValueError("Archive name and build information disagree")
                report["archive"] = updated
                path = out / old_archive["file"]
                path.rename(pending / "before")
                replaced = path
                (pending / updated["file"]).rename(path)
            stage.write_report(pending / "report", report)
            (pending / "report").replace(report_file)
        except BaseException:
            if replaced:
                (pending / "before").replace(replaced)
            (app / "resources/babeldoc").rename(pending / "resources/babeldoc")
            ownership.write_bytes(original)
            raise
    return report["resources"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--assets", required=True, type=Path)
    parser.add_argument("--ocr", type=Path)
    args = parser.parse_args()
    stats = seed(args.app, args.assets, args.ocr)
    print(f"Verified {stats['files']} assets, {stats['bytes']} bytes")


if __name__ == "__main__":
    main()
