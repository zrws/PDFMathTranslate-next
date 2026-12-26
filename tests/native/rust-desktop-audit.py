"""Audit an isolated desktop run from its process traces and downloaded files."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import statistics
from itertools import pairwise
from pathlib import Path

import pymupdf as pdf


def medians(rows):
    starts = [x["elapsed_s"] for x in rows.values()]
    gaps = [(b - a) * 1000 for a, b in pairwise(starts)]
    return [
        round(x, 1)
        for x in (
            statistics.median(gaps),
            statistics.quantiles(gaps, n=20)[-1],
            max(gaps),
        )
    ]


def parse(path, summary):
    rows = {}
    peaks = {}
    with (path / "samples.csv").open(encoding="utf-8", newline="") as f:
        for value in csv.DictReader(f):
            seq = int(value["sample"])
            role = value["role"]
            assert int(value["rss"]) >= int(value["pss"]) >= 0
            row = rows.setdefault(
                seq,
                {
                    "elapsed_s": float(value["elapsed_s"]),
                    "phase": value["phase"],
                    "rss": 0,
                    "pss": 0,
                    "roles": {},
                    "rss_without_helpers": 0,
                },
            )
            assert (
                row["elapsed_s"] == float(value["elapsed_s"])
                and row["phase"] == value["phase"]
                and role not in row["roles"]
            )
            metrics = {k: int(value[k]) for k in ("rss", "pss", "hwm")}
            peak = peaks.setdefault(
                role,
                {
                    "rss": 0,
                    "pss": 0,
                    "hwm": 0,
                    "samples": 0,
                    "first_phase": value["phase"],
                },
            )
            peak["samples"] += 1
            for k, reading in metrics.items():
                peak[k] = max(peak[k], reading)
            row["roles"][role] = metrics
            for k in ("rss", "pss"):
                row[k] += metrics[k]
            if role == "controller" or role.startswith("worker_"):
                row["rss_without_helpers"] += metrics["rss"]
    assert list(rows) == list(range(1, summary["complete_samples"] + 1))
    assert peaks == summary["processes"]
    assert all("controller" in x["roles"] for x in rows.values())
    assert any(k.startswith("worker_") for k in peaks)
    for k in ("rss", "pss"):
        sample = max(rows, key=lambda s: rows[s][k])
        total = summary["observed_tree_peak"][k]
        row = rows[sample]
        assert sample == total["sample"] and row[k] == total["bytes"]
        assert {role: v[k] for role, v in row["roles"].items()} == total["components"]
    for kind in ("mono", "dual"):
        doc = path / (kind + ".pdf")
        assert doc.stat().st_size == summary["outputs"][kind]["bytes"]
        with doc.open("rb") as stream:
            assert (
                hashlib.file_digest(stream, "sha256").hexdigest()
                == summary["outputs"][kind]["sha256"]
            )
    helper_roles = [k for k in peaks if k.startswith("helper_")]
    return {
        "complete_samples": len(rows),
        "gap_ms_median_p95_max": medians(rows),
        "sampled_preview_pids": len([k for k in peaks if k.startswith("preview_")]),
        "sampled_fork_pids": len(helper_roles),
        "samples_with_helpers": sum(
            any(h in r["roles"] for h in helper_roles) for r in rows.values()
        ),
        "controller_hwm_bytes": peaks["controller"]["hwm"],
        "worker_hwm_bytes": max(
            v["hwm"] for k, v in peaks.items() if k.startswith("worker_")
        ),
        "observed_tree_rss_peak_bytes": max(r["rss"] for r in rows.values()),
        "observed_tree_pss_peak_bytes": max(r["pss"] for r in rows.values()),
        "observed_controller_worker_rss_peak_bytes": max(
            r["rss_without_helpers"] for r in rows.values()
        ),
    }


def regions(source, dest):
    boxes = json.loads(
        Path(__file__).with_name("handout").joinpath("areas.json").read_bytes()
    )
    out = {}
    with pdf.open(source) as original, pdf.open(dest) as translated:
        assert len(original) == len(translated) == 1
        text = translated[0].get_text()
        out["labels"] = all(
            s in text for s in ("测量科学", "测量次数", "标准误", "确定样本量")
        )
        for name, box in boxes.items():
            opts = {"clip": pdf.Rect(box), "matrix": pdf.Matrix(2, 2)}
            before = original[0].get_pixmap(**opts).samples
            after = translated[0].get_pixmap(**opts).samples
            assert min(before) < 128
            out[name] = {
                "same": before == after,
                "reference_sha256": hashlib.sha256(before).hexdigest(),
                "download_sha256": hashlib.sha256(after).hexdigest(),
            }
    return out


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument(
        "directory", type=Path, help="completed rust-desktop-flow.py output"
    )
    cli.add_argument(
        "handout", type=Path, help="original LaTeX handout PDF used in that run"
    )
    args = cli.parse_args()
    root = args.directory
    results = json.loads((root / "result.json").read_bytes())
    assert (
        hashlib.sha256(args.handout.read_bytes()).hexdigest()
        == results["method"]["input_sha256"]
    )
    out = {}
    rendered = {}
    for backend in ("python", "rust"):
        summary = json.loads((root / backend / "measurement.json").read_bytes())
        # The individual file is written before the cross-run PDF checks.
        # Recompute those two fields so the full result can be compared.
        for kind in ("mono", "dual"):
            with pdf.open(root / backend / f"{kind}.pdf") as doc:
                assert len(doc) == 1 and not doc.is_repaired
                page = doc[0]
                bounds = page.rect
                if kind == "dual":
                    bounds.x0 = bounds.width / 2
                text = page.get_text(clip=bounds)
                count = sum("\u3400" <= ch <= "\u9fff" for ch in text)
                assert count >= 80
                summary["outputs"][kind].update(
                    pages=len(doc), translated_chinese_characters=count
                )
        assert summary == results[backend]
        out[backend] = parse(root / backend, summary)
        rendered[backend] = regions(args.handout, root / backend / "mono.pdf")
    out["reduction_pct"] = {
        k: round(100 * (1 - out["rust"][k] / v), 2)
        for k, v in out["python"].items()
        if k.endswith("_bytes")
    }
    for kind in ["rss", "pss"]:
        assert (
            out["reduction_pct"][f"observed_tree_{kind}_peak_bytes"]
            == results["peak_reduction_percent"][kind]
        )
    report = rendered["rust"]
    assert report["labels"] and all(
        check["same"] for k, check in report.items() if k != "labels"
    )
    print(json.dumps({"trace": out, "regions": rendered}, indent=2))


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions must be enabled")
    main()
