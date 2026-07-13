#!/usr/bin/env python3
"""Run the bounded synthetic AutoTOC benchmark and check its baseline."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

from evaluate import Entry, evaluate
from pypdf import PdfReader


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_MANIFEST = ROOT / "test_fixtures" / "manifest.json"
DEFAULT_BASELINE = ROOT / "prototype" / "baseline.synthetic.json"
METRICS = ("precision", "recall", "f1", "exact_page_accuracy", "hierarchy_accuracy")


def expected_entries(outline: list) -> list[Entry]:
    return [
        Entry(str(item["title"]), int(item["page"]), int(item["level"]))
        if isinstance(item, dict) else Entry(str(item[1]), 0, int(item[0]))
        for item in outline
    ]


def prediction_entries(data: dict, policy: str) -> list[Entry]:
    items = data.get("raw_candidates", data["candidates"])
    if policy == "minimal":
        items = [item for item in items if item["level"] == 1]
    elif policy == "publisher":
        items = [
            item for item in items
            if (
                item["level"] is not None
                or item["page"] > 1
                or item["top"] > item["page_height"] * 0.30
                or item["text"].casefold() in {"contents", "table of contents"}
            )
            and "decimal child in appendix column" not in item.get("reasons", [])
            and item["text"].strip().casefold() not in {"contents", "table of contents"}
            and item.get("role", "heading") not in {"document_title", "abstract", "contents"}
        ]
    return [Entry(item["text"], int(item["page"]), int(item["level"] or 1)) for item in items]


def run_fixture(fixture: dict, fixture_dir: Path, policy: str) -> dict:
    pdf = fixture_dir / fixture["pdf"]
    page_count = len(PdfReader(pdf).pages)
    if page_count > 50:
        raise ValueError(f"refusing unbounded synthetic fixture {pdf} ({page_count} pages)")
    command = [
        sys.executable, str(ROOT / "prototype" / "autotoc_prototype.py"),
        str(pdf), "--pages", f"1-{page_count}", "--policy", policy,
    ]
    completed = subprocess.run(command, check=True, capture_output=True, text=True)
    prediction = json.loads(completed.stdout)
    metrics = evaluate(
        expected_entries(fixture["outline"]), prediction_entries(prediction, policy)
    )
    return {
        "id": fixture["id"],
        "traits": fixture.get("traits", []),
        **metrics,
        **prediction.get("performance", {}),
    }


def aggregate(results: list[dict]) -> dict:
    truth = sum(item["ground_truth_count"] for item in results)
    predicted = sum(item["prediction_count"] for item in results)
    matched = sum(item["matched_count"] for item in results)
    precision = matched / predicted if predicted else 0.0
    recall = matched / truth if truth else 0.0
    f1 = 2 * precision * recall / (precision + recall) if precision + recall else 0.0
    return {
        "fixture_count": len(results),
        "ground_truth_count": truth,
        "prediction_count": predicted,
        "matched_count": matched,
        "micro_precision": round(precision, 4),
        "micro_recall": round(recall, 4),
        "micro_f1": round(f1, 4),
        "macro_f1": round(sum(item["f1"] for item in results) / len(results), 4),
        "macro_exact_page_accuracy": round(sum(item["exact_page_accuracy"] for item in results) / len(results), 4),
        "macro_hierarchy_accuracy": round(sum(item["hierarchy_accuracy"] for item in results) / len(results), 4),
        "runtime_seconds": round(sum(item["runtime_seconds"] for item in results), 4),
        "max_peak_memory_mb": max(item["peak_memory_mb"] for item in results),
    }


def regressions(current: dict, baseline: dict, tolerance: float) -> list[str]:
    failures = []
    old = {item["id"]: item for item in baseline["fixtures"]}
    for item in current["fixtures"]:
        if item["id"] not in old:
            continue
        for metric in METRICS:
            drop = old[item["id"]][metric] - item[metric]
            if drop > tolerance:
                failures.append(f"{item['id']}: {metric} dropped {drop:.4f}")
    return failures


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--policy", choices=("minimal", "publisher", "detailed"), default="publisher")
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--no-check", action="store_true")
    parser.add_argument("--tolerance", type=float, default=0.02)
    parser.add_argument("--pretty", action="store_true")
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    results = [run_fixture(item, args.manifest.parent, args.policy) for item in manifest["fixtures"]]
    report = {
        "schema_version": 1,
        "manifest_version": manifest["version"],
        "policy": args.policy,
        "fixtures": results,
        "aggregate": aggregate(results),
    }
    if args.write_baseline:
        args.baseline.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    failures = []
    if not args.no_check and args.baseline.exists() and not args.write_baseline:
        failures = regressions(report, json.loads(args.baseline.read_text()), args.tolerance)
        report["baseline_check"] = {"passed": not failures, "failures": failures}
    print(json.dumps(report, indent=2 if args.pretty else None, ensure_ascii=False))
    if failures:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
