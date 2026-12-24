#!/usr/bin/env python3
"""Measure Rust wall time and process-tree peak RSS on bounded inputs."""

from __future__ import annotations

import argparse
import json
import os
import sys
import statistics
import subprocess
import time
from pathlib import Path

from local_samples import samples


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BASELINE = ROOT / "prototype" / "baseline.rust.performance.pdfium.json"


def process_tree_rss(root_pid: int) -> int:
    output = subprocess.run(["ps", "-axo", "ppid=,pid=,rss="], check=True, capture_output=True, text=True).stdout
    rows = [tuple(map(int, line.split())) for line in output.splitlines() if len(line.split()) == 3]
    descendants = {root_pid}
    changed = True
    while changed:
        changed = False
        for parent, pid, _ in rows:
            if parent in descendants and pid not in descendants:
                descendants.add(pid)
                changed = True
    return sum(rss for _, pid, rss in rows if pid in descendants)


def measure(command: list[str]) -> dict:
    started = time.perf_counter()
    process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    peak_kib = 0
    while process.poll() is None:
        peak_kib = max(peak_kib, process_tree_rss(process.pid))
        time.sleep(0.01)
    if process.returncode:
        raise RuntimeError(f"command failed with {process.returncode}")
    return {"seconds": time.perf_counter() - started, "peak_rss_mib": peak_kib / 1024}


def measure_pdfium(command: list[str]) -> dict:
    """Read peak RSS at exit. Sampling ps misses short in-process PDFium runs."""
    started = time.perf_counter()
    with subprocess.Popen(command, stdout=subprocess.DEVNULL) as process:
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        if process.returncode:
            raise RuntimeError(f"command failed with {process.returncode}")
    mib = usage.ru_maxrss / (1024**2 if sys.platform == "darwin" else 1024)
    return {"seconds": time.perf_counter() - started, "peak_rss_mib": mib}


def compare_binaries(previous: Path, current: Path, cases: list, count: int) -> None:
    """Compare like-for-like runs without overwriting historical ps baselines."""
    results = []
    failures = []
    for name, pdf, pages in cases:
        binaries = {"previous": previous, "current": current}
        samples = {key: [] for key in binaries}
        for i in range(count + 1):
            # Discard a single warmup for each binary and alternate the order.
            for key in (list(binaries) if i % 2 else list(reversed(binaries))):
                command = [str(binaries[key].resolve()), "infer", str(pdf), "--pages", pages, "--backend", "pdfium"]
                sample = measure_pdfium(command)
                if i:
                    samples[key].append(sample)
        row = {"name": name, "pages": pages}
        for metric in ("seconds", "peak_rss_mib"):
            values = {
                key: statistics.median(run[metric] for run in measurements)
                for key, measurements in samples.items()
            }
            row[metric] = values
            if values["current"] > values["previous"] * 1.30:
                failures.append(f"{name} {metric} regressed over 30%")
        results.append(row)
    print(json.dumps({
        "schema_version": "autotoc-paired-pdfium-v1", "runs": count,
        "results": results, "passed": not failures, "failures": failures,
    }, indent=2))
    if failures:
        raise SystemExit(1)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "release" / "autotoc")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--backend", choices=("pdfium", "poppler", "auto"), default="pdfium")
    parser.add_argument("--compare-binary", type=Path, help="Compare to a previous PDFium binary using wait4 peak RSS")
    parser.add_argument("--sample", type=Path, help="Include a local PDF in paired mode (first 30 pages only)")
    args = parser.parse_args()
    if args.runs <= 0:
        parser.error("--runs must be positive")
    if args.sample and not args.compare_binary:
        parser.error("--sample requires --compare-binary")
    if args.compare_binary:
        if args.write_baseline or args.backend != "pdfium" or not hasattr(os, "wait4"):
            parser.error("paired mode requires PDFium and wait4 without --write-baseline")
        paired = [("synthetic_printed_toc", ROOT / "test_fixtures" / "printed_toc.pdf", "1-10")]
        if args.sample:
            paired.append(("local_sample", args.sample, "1-30"))
        compare_binaries(args.compare_binary, args.binary, paired, args.runs)
        return
    cases = [("synthetic_printed_toc", ROOT / "test_fixtures" / "printed_toc.pdf", "1-10")]
    cases.extend(
        (label, pdf, f"{first}-{last}") for label, pdf, first, last in samples("performance")
    )
    results = []
    for name, pdf, pages in cases:
        runs = [measure([str(args.binary), "infer", str(pdf), "--pages", pages, "--backend", args.backend]) for _ in range(args.runs)]
        results.append({
            "name": name, "pages": pages, "runs": runs,
            "median_seconds": round(statistics.median(item["seconds"] for item in runs), 4),
            "median_peak_rss_mib": round(statistics.median(item["peak_rss_mib"] for item in runs), 2),
            "max_peak_rss_mib": round(max(item["peak_rss_mib"] for item in runs), 2),
        })
    report = {"schema_version": "autotoc-rust-performance-v1", "backend": args.backend, "results": results}
    if args.write_baseline:
        args.baseline.write_text(json.dumps(report, indent=2) + "\n")
    elif args.baseline.exists():
        previous = {item["name"]: item for item in json.loads(args.baseline.read_text())["results"]}
        failures = []
        for item in results:
            old = previous.get(item["name"])
            if not old:
                continue
            if item["median_seconds"] > old["median_seconds"] * 1.30:
                failures.append(f"{item['name']}: runtime regressed over 30%")
            if item["median_peak_rss_mib"] > old["median_peak_rss_mib"] * 1.30:
                failures.append(f"{item['name']}: memory regressed over 30%")
        report["baseline_check"] = {"passed": not failures, "failures": failures}
        if failures:
            print(json.dumps(report, indent=2))
            raise SystemExit(1)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
