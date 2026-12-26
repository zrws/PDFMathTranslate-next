"""Compare cold runs produced by rust-service-bench.py, including split runs.

Use a direct worker invocation on each platform. The worker and model adapter
are separate processes. RSS sums can include shared-library pages more than
once. Keep the concurrent sampled sum separate from each system high-water mark.
"""

import argparse
import csv
import hashlib
import json
import math
import re
from html import escape
from pathlib import Path


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


METRICS = ("worker_high_water_rss", "worker_peak_rss", "worker_plus_adapter_peak_rss")


def verify_samples(folder, summary, charts=None):
    if summary != json.loads((folder / "measurement.json").read_bytes()):
        raise ValueError(f"Inconsistent run summary in {folder}")
    path = folder / "rss.csv"
    if digest(path) != summary["sample_sha256"]:
        raise ValueError(f"Sample digest differs for {path}")
    count = worker = combined = high_water = 0
    elapsed = float(summary["elapsed_seconds"])
    if not math.isfinite(elapsed) or elapsed <= 0:
        raise ValueError(f"Invalid duration for {path}")
    # Store bounded peak buckets rather than every observation. Retain narrow
    # peaks even when most of a long translation is spent waiting for answers.
    width = min(240, positive(summary, "sample_count"))
    series = {key: [None] * width for key in METRICS}
    last = 0
    with path.open(newline="", encoding="utf-8") as f:
        for item in csv.DictReader(f):
            rss = int(item["worker"])
            adapter = int(item["adapter"])
            hwm = int(item["worker_hwm"])
            when = float(item["seconds"])
            if (
                not math.isfinite(when)
                or when < last
                or when > elapsed + 0.001
                or min(rss, hwm, adapter) < 0
            ):
                raise ValueError(f"Invalid sample at {path} row {count + 2}")
            last = when
            count += 1
            worker = max(worker, rss)
            combined = max(combined, rss + adapter)
            high_water = max(high_water, hwm)
            if charts is not None:
                i = min(width - 1, int(min(1, when / elapsed) * width))
                for metric, value in zip(
                    METRICS, (high_water, rss, rss + adapter), strict=True
                ):
                    bins = series[metric]
                    bins[i] = max(bins[i] or 0, value)
    for field, value in (
        ("sample_count", count),
        ("worker_peak_rss", worker),
        ("worker_plus_adapter_peak_rss", combined),
        ("worker_high_water_rss", high_water),
    ):
        if positive(summary, field) != value:
            raise ValueError(f"Cannot reproduce {field} from {path}")
    # The evidence bundle may omit third-party papers, including translations.
    pdf = folder / "dual.pdf"
    if pdf.exists() and digest(pdf) != summary["output_sha256"]:
        raise ValueError(f"PDF digest differs for {pdf}")
    if charts is not None:
        charts[summary["provider"], summary["sha256"], summary["worker"]] = (
            count,
            series,
        )


def rows(paths, verify=False, charts=None):
    for path in paths:
        if path.is_dir():
            path = path / "results.json"
        data = json.loads(path.read_bytes())
        if not isinstance(data, list):
            raise TypeError(f"Expected the full results.json in {path}")
        indices = {"python": 0, "rust": 0}
        for row in data:
            if verify:
                worker = row["worker"]
                indices[worker] += 1
                verify_samples(path.parent / f"{indices[worker]}-{worker}", row, charts)
            yield row


def positive(row, key):
    n = row[key]
    if type(n) is not int or n <= 0:
        raise ValueError(f"Missing positive measurement for {key}")
    return n


def validate(row):
    if row["worker"] not in {"rust", "python"}:
        raise ValueError("Unknown worker")
    if not re.fullmatch(r"[a-f0-9]{64}", row["sha256"]):
        raise ValueError("Input hash missing")
    if (
        row["engine_cache"]
        or row["wine"]
        or row.get("replay_opus")
        or row.get("page_selection")
        or row.get("mono_sha256")
        or not row["isolated_adapter"]
    ):
        raise ValueError("Expected full dual-only cold runs with a fresh adapter")
    if row["provider"] == "opus":
        positive(row, "inference_calls")
    elif row["provider"] != "fixture":
        raise ValueError("Unidentified benchmark adapter")
    for key in ("worker_peak_rss", "worker_high_water_rss", "output_bytes", "requests"):
        positive(row, key)
    if positive(row, "worker_plus_adapter_peak_rss") < row["worker_peak_rss"]:
        raise ValueError("Combined RSS cannot be lower than the concurrent worker RSS")
    if (
        row["disconnected"]
        or row["leaked_placeholder_pages"]
        or positive(row, "pages") != row["pages_with_chinese"]
        or row.get("skipped_scans", 0)
        or row.get("unplaced_lines", 0)
    ):
        raise ValueError(f"Check translation and connection quality for {row['input']}")


def comparison(before, after):
    return {
        "python_bytes": before,
        "rust_bytes": after,
        "saving_percent": round(100 * (1 - after / before), 2),
    }


def compare(data):
    pairs = {}
    for row in data:
        validate(row)
        key = row["provider"], row["sha256"]
        group = pairs.setdefault(key, {})
        if row["worker"] in group:
            raise ValueError(f"Duplicate worker measurement for {row['input']}")
        group[row["worker"]] = row
    if not pairs:
        raise ValueError("No measurements")
    result = []
    for (provider, digest), group in sorted(pairs.items()):
        if set(group) != {"python", "rust"}:
            raise ValueError(f"Unpaired {provider} run for {digest}")
        a, b = group["python"], group["rust"]
        for key in ("policy", "timeout_override", "pages", "input"):
            if a[key] != b[key]:
                raise ValueError(f"Different {key} for {a['input']}")
        result.append(
            {
                "input": a["input"],
                "sha256": digest,
                "pages": a["pages"],
                "provider": provider,
                "policy": a["policy"],
                **{
                    k: comparison(a[k], b[k])
                    for k in (
                        "worker_high_water_rss",
                        "worker_peak_rss",
                        "worker_plus_adapter_peak_rss",
                        "output_bytes",
                    )
                },
            }
        )
    return sorted(result, key=lambda r: (r["provider"], r["input"]))


def mib(n):
    return f"{n / 2**20:,.1f}"


def show(report):
    print(
        "| 测试 | 文件 | 页数 | Python 主进程 MiB | Rust 主进程 MiB | 主进程降幅 |"
        " 进程树采样降幅 | 进程树含适配器采样降幅 |"
    )
    print("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for row in report:
        m = row["worker_high_water_rss"]
        tree = row["worker_peak_rss"]
        combined = row["worker_plus_adapter_peak_rss"]
        print(
            f"| {row['provider']} | {row['input']} | {row['pages']} |"
            f" {mib(m['python_bytes'])} | {mib(m['rust_bytes'])} |"
            f" {m['saving_percent']:.1f}% | {tree['saving_percent']:.1f}% |"
            f" {combined['saving_percent']:.1f}% |"
        )


def history(row, metric, charts):
    """An offline rendering of peaks in equal-duration intervals of each run."""
    if not charts:
        return ""
    peak = max(row[metric][k] for k in ("python_bytes", "rust_bytes"))
    pieces = [
        "<details><summary>查看任务期间的内存变化</summary>",
        (
            "<p>两次运行按各自耗时等分。每段取最高记录，空白表示未采到数据。"
            f"图中纵轴从 0 到 {mib(peak)} MiB，横轴从启动到退出。两次运行的耗时不同。</p>"
        ),
    ]
    if metric == "worker_high_water_rss":
        pieces.append(
            "<p>高水位表示截至该时间点观察到的历史峰值，释放内存后仍保留。</p>"
        )
    for engine in ("Python", "Rust"):
        count, series = charts[row["provider"], row["sha256"], engine.lower()]
        bins = series[metric]
        top = bins.index(max(v for v in bins if v is not None))
        if bins[top] != row[metric][engine.lower() + "_bytes"]:
            raise ValueError("Chart peak disagrees with the report")
        segments = "".join(
            f"M{i} 100V{100 * (1 - value / peak):.2f}h1V100Z"
            for i, value in enumerate(bins)
            if value is not None
        )
        pieces.append(
            f'<figure class="{engine.lower()}"><figcaption>{engine} · {count:,} 次采样'
            f" · 最高 {mib(bins[top])} MiB</figcaption>"
            f'<svg viewBox="0 0 {len(bins)} 100" role="img" preserveAspectRatio="none" '
            f'aria-label="{engine} 内存变化，首次达到峰值在任务耗时的第 {top + 1} 段，共 {len(bins)} 段">'
            f'<path d="{segments}"/></svg></figure>'
        )
    pieces.append("</details>")
    return "".join(pieces)


def bar_pair(title, subhead, record, ceiling, timeline=""):
    change = record["saving_percent"]
    direction = "降低" if change > 0 else "增加" if change < 0 else "变化"
    lines = [
        (
            f'<div class="case"><div><b>{escape(title)} <span>· {escape(subhead)}</span></b>'
            f"<strong>{direction} {abs(change):.1f}%</strong></div>"
        )
    ]
    for name in ("Python", "Rust"):
        value = record[name.lower() + "_bytes"]
        width = 100 * value / ceiling
        lines.append(
            f'<div class="bar">{name}<i aria-hidden="true"><b class="{name.lower()}" '
            f'style="width:{width:.4f}%"></b></i><output>{mib(value)} MiB</output></div>'
        )
    return "".join(lines) + timeline + "</div>"


def desktop_section(flow):
    """One independent, paired Linux measurement from rust-desktop-flow.py."""
    method = flow["method"]
    if (
        method["unit"] != "bytes"
        or method["ignore_cache"] is not True
        or method["policy"]["tier"] != "eco"
        or "Linux" not in method["platform"]
        or method["provider"]
        != "loopback Ollama fixed translation, no provider credentials"
        or not re.fullmatch(r"[0-9a-f]{64}", method["input_sha256"])
    ):
        raise ValueError("Unexpected desktop benchmark settings")
    totals = {"pss": [], "rss": []}
    counts = []
    for key in ("python", "rust"):
        run = flow[key]
        fixture = run["fixture"]
        if (
            run["checked"]["saved_and_downloaded_sha256"] is not True
            or run["checked"]["no_resident_children"] is not True
            or run["checked"]["effective_policy"] is not True
            or run["checked"]["frozen_options"] is not True
            or fixture["errors"]
            or fixture["disconnected"]
            or fixture["unique_matches"] != positive(fixture, "reference_items")
        ):
            raise ValueError("Desktop output or settings were not verified")
        counts.append(positive(run, "complete_samples"))
        for metric, pair in totals.items():
            peak = run["observed_tree_peak"][metric]
            value = positive(peak, "bytes")
            if sum(peak["components"].values()) != value:
                raise ValueError(f"Invalid {metric} component sum")
            pair.append(value)
        if totals["pss"][-1] > totals["rss"][-1]:
            raise ValueError("PSS cannot exceed RSS for the same samples")
    scale = max(totals["rss"])
    pss = bar_pair("分摊共享页", "PSS", comparison(*totals["pss"]), scale)
    rss = bar_pair("按进程求和", "RSS", comparison(*totals["rss"]), scale)
    return (
        '<section class="m3"><h2>从导入到下载的后台内存</h2>'
        "<p>Linux 桌面服务，节能档。两版处理同一页讲义，使用相同的固定中文译文。"
        "统计控制服务及其子进程，包括预览、翻译和文件处理。浏览器、测试客户端和固定译文服务另计。</p>"
        "<article><h3>后台进程树的采样峰值</h3>"
        "<p>多个进程可能使用同一块内存。PSS 按比例分摊这些共享页，"
        "更适合估算后台实际占用。直接相加各进程的 RSS 可能重复计入共享页。</p>"
        f"{pss}{rss}</article><p>原版共 {counts[0]:,} 次有效采样，Rust 版共 {counts[1]:,} 次。"
        "短时峰值可能漏采。两版均已检查原文与译文预览，自动保存和下载的文件内容一致。"
        "本项使用独立样例，与其他选项中的论文数据分开统计。</p></section>"
    )


def html_report(report, flow=None, charts=None):
    """Render an inert, offline comparison from numeric data and escaped filenames."""
    sections = []
    metrics = [
        (
            "worker_high_water_rss",
            "工作进程峰值",
            "由系统记录单个文档工作进程的驻留内存高水位。",
        ),
        (
            "worker_peak_rss",
            "工作进程与子进程",
            "同时采样翻译进程和它启动的子进程，取最高合计值。共享页可能重复计入。",
        ),
        (
            "worker_plus_adapter_peak_rss",
            "文档进程树与本地翻译服务",
            "同时计入单独提供译文的进程。运行 OPUS 时包含其模型和推理内存。共享页可能重复计入。",
        ),
    ]
    scenarios = [
        ("opus", "本地机器翻译", "使用 OPUS 英译中模型实译。"),
        (
            "fixture",
            "固定译文对照",
            "本地服务返回受控文本，用于观察排版与文档处理的内存。",
        ),
    ]
    for idx, (field, title, note) in enumerate(metrics):
        ceiling = max(
            r[field][k] for r in report for k in ("python_bytes", "rust_bytes")
        )
        sections.append(f'<section class="m{idx}"><h2>{title}</h2><p>{note}</p>')
        for provider, heading, detail in scenarios:
            group = sorted(
                (r for r in report if r["provider"] == provider),
                key=lambda r: r["pages"],
            )
            if not group:
                continue
            sections.append(f"<article><h3>{heading}</h3><p>{detail}</p>")
            for row in group:
                sections.append(
                    bar_pair(
                        row["input"],
                        f"{row['pages']} 页",
                        row[field],
                        ceiling,
                        history(row, field, charts),
                    )
                )
            sections.append("</article>")
        sections.append("</section>")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    if flow is not None:
        sections.append(desktop_section(flow))
        template = template.replace(
            "<!-- desktop tab -->",
            '<input id="m3" name="scope" type="radio"><label for="m3">单页后台流程</label>',
        )
    return template.replace("<!-- measurements -->", "\n".join(sections))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("runs", type=Path, nargs="+", help="A directory or results.json")
    cli.add_argument("--json", type=Path)
    cli.add_argument(
        "--desktop-flow",
        type=Path,
        help="Add a separate rust-desktop-flow.py result.json to the HTML report",
    )
    cli.add_argument("--html", type=Path, help="Write a self-contained Chinese report")
    cli.add_argument(
        "--min-saving", type=float, help="Minimum per-document reduction in percent"
    )
    cli.add_argument(
        "--verify-samples",
        action="store_true",
        help="Recompute all three peaks from the full per-document CSV timelines",
    )
    args = cli.parse_args()
    if args.desktop_flow and not args.html:
        cli.error("--desktop-flow requires --html")
    charts = {} if args.verify_samples and args.html else None
    report = compare(rows(args.runs, args.verify_samples, charts))
    show(report)
    if args.json:
        with args.json.open("x", encoding="utf8") as f:
            json.dump(report, f, ensure_ascii=False, indent=2)
            f.write("\n")
    if args.html:
        flow = json.loads(args.desktop_flow.read_bytes()) if args.desktop_flow else None
        html = html_report(report, flow, charts)
        with args.html.open("x", encoding="utf-8") as f:
            f.write(html)
    if args.min_saving is not None:
        for item in report:
            for metric in ("worker_high_water_rss", "worker_peak_rss"):
                if item[metric]["saving_percent"] < args.min_saving:
                    raise SystemExit(
                        f"Memory target missed on {item['input']} ({metric})"
                    )
