#!/usr/bin/env python3
"""Evaluate native Rust publisher selections directly against manifest v2."""

from __future__ import annotations

import argparse
import json
import subprocess
from pathlib import Path

from benchmark import expected_entries
from evaluate import Entry, evaluate
from pypdf import PdfReader


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BASELINE = ROOT / "prototype" / "baseline.rust.synthetic.json"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / "autotoc")
    parser.add_argument("--backend", choices=("auto","pdfium","poppler"), default="auto")
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--write-baseline", action="store_true")
    args = parser.parse_args()
    manifest = json.loads((ROOT / "test_fixtures" / "manifest.json").read_text())
    results = []
    for fixture in manifest["fixtures"]:
        pdf = ROOT / "test_fixtures" / fixture["pdf"]
        page_count = len(PdfReader(pdf).pages)
        completed = subprocess.run(
            [str(args.binary.resolve()), "infer", str(pdf), "--pages", f"1-{page_count}", "--backend", args.backend, "--apply-policy"],
            check=True, capture_output=True, text=True,
        )
        candidates = json.loads(completed.stdout)
        predictions = [Entry(item["text"], item["page"], item.get("level") or 1) for item in candidates]
        result = {"id": fixture["id"], **evaluate(expected_entries(fixture["outline"]), predictions)}
        results.append(result)
    matched = sum(item["matched_count"] for item in results)
    expected = sum(item["ground_truth_count"] for item in results)
    predicted = sum(item["prediction_count"] for item in results)
    report = {
        "schema_version": "autotoc-rust-inference-benchmark-v1",
        "fixtures": results,
        "aggregate": {
            "expected": expected, "predicted": predicted, "matched": matched,
            "precision": round(matched / predicted, 4) if predicted else 0,
            "recall": round(matched / expected, 4) if expected else 0,
        },
    }
    if args.write_baseline:
        args.baseline.write_text(json.dumps(report, indent=2) + "\n")
    elif args.baseline.exists():
        baseline = json.loads(args.baseline.read_text())
        failures = []
        old = {item["id"]: item for item in baseline["fixtures"]}
        for item in results:
            previous = old.get(item["id"])
            if not previous:
                continue
            for metric in ("precision", "recall", "exact_page_accuracy", "hierarchy_accuracy"):
                if previous[metric] - item[metric] > 0.02:
                    failures.append(f"{item['id']}: {metric} regressed")
        report["baseline_check"] = {"passed": not failures, "failures": failures}
        if failures:
            print(json.dumps(report, indent=2))
            raise SystemExit(1)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
