"""Unit checks for the cold-run report using deliberately small artificial traces."""

import hashlib
import json
import runpy
import tempfile
import unittest
from pathlib import Path

tools = runpy.run_path(str(Path(__file__).with_name("rust-memory-report.py")))
HEADER = "seconds,worker,adapter,worker_hwm\n"


class MemoryReport(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def trace(self, kind, times=(0, 0.1, 0.2, 1), **updates):
        # The service peak and tree peak occur at different times. Their
        # simultaneous sum peaks at 13, not 12+9. The last HWM is zero after exit.
        values = ((4, 9, 4), (12, 1, 10), (4, 1, 10), (0, 1, 0))
        data = HEADER + "".join(
            f"{t},{r},{a},{m}\n" for t, (r, a, m) in zip(times, values, strict=True)
        )
        subdir = self.root / ("1-" + kind)
        subdir.mkdir(exist_ok=True)
        blob = data.encode()
        (subdir / "rss.csv").write_bytes(blob)
        row = {
            "worker": kind,
            "elapsed_seconds": 1,
            "sample_count": 4,
            "sample_sha256": hashlib.sha256(blob).hexdigest(),
            "worker_peak_rss": 12,
            "worker_high_water_rss": 10,
            "worker_plus_adapter_peak_rss": 13,
            "pages": 1,
            "pages_with_chinese": 1,
            "requests": 1,
            "provider": "fixture",
            "engine_cache": False,
            "isolated_adapter": True,
            "wine": False,
            "policy": {},
            "timeout_override": 60,
            "input": "<script>.pdf",
            "sha256": "a" * 64,
            "output_bytes": 1,
            "output_sha256": "c" * 64,
            "disconnected": 0,
            "leaked_placeholder_pages": [],
        }
        row.update(updates)
        (subdir / "measurement.json").write_text(json.dumps(row), encoding="utf-8")
        return row

    def test_uneven_sampling_retains_short_peak_and_gaps(self):
        results = [self.trace(kind) for kind in ("python", "rust")]
        (self.root / "results.json").write_text(json.dumps(results), encoding="utf-8")
        charts = {}
        report = tools["compare"](tools["rows"]([self.root], True, charts))
        n, series = charts["fixture", "a" * 64, "rust"]
        self.assertEqual(n, 4)
        self.assertEqual(series["worker_high_water_rss"], [10, None, None, 10])
        self.assertEqual(series["worker_peak_rss"], [12, None, None, 0])
        self.assertEqual(series["worker_plus_adapter_peak_rss"], [13, None, None, 1])
        html = tools["html_report"](report, charts=charts)
        self.assertEqual(html.count("<svg"), 6)
        self.assertIn("&lt;script&gt;.pdf", html)
        self.assertNotIn("<script>", html)
        self.assertNotIn("<svg", tools["html_report"](report))

    def test_rejects_changed_digest_peak_count_duration_or_times(self):
        for changes in (
            {"sample_sha256": "d" * 64},
            {"sample_count": 5},
            {"worker_plus_adapter_peak_rss": 21},
            {"worker_high_water_rss": 12},
            {"worker_peak_rss": 10},
            {"elapsed_seconds": "nan"},
            {"times": (0, 0.4, 0.3, 1)},
            {"times": (0, 0.4, 0.7, 1.02)},
            {"times": (0, 0.4, "nan", 1)},
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                tools["verify_samples"](
                    self.root / "1-rust", self.trace("rust", **changes), {}
                )

    def test_different_policies_and_partial_runs_cannot_be_paired(self):
        for fields in (
            {"policy": {"tier": "eco"}},
            {"isolated_adapter": False},
            {"page_selection": "1"},
            {"mono_sha256": "f" * 64},
            {"replay_opus": True},
            {"engine_cache": True},
            {"disconnected": 1},
            {"pages_with_chinese": 0},
            {"unplaced_lines": 1},
        ):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                tools["compare"]([self.trace("python"), self.trace("rust", **fields)])


if __name__ == "__main__":
    unittest.main()
