#!/usr/bin/env python3
"""Compare PDFium and Poppler on established bounded real-PDF samples."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

from evaluate import Entry, evaluate, read_outline
from local_samples import samples


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target" / "debug" / "autotoc"


def predictions(pdf: Path, first: int, last: int, backend: str) -> list[Entry]:
    completed = subprocess.run(
        [str(BINARY), "infer", str(pdf), "--pages", f"{first}-{last}", "--backend", backend, "--apply-policy"],
        check=True,
        capture_output=True,
        text=True,
    )
    return [
        Entry(item["text"], item["page"], item.get("level") or 1)
        for item in json.loads(completed.stdout)
    ]


def main() -> None:
    report = {"schema_version": "autotoc-rust-backend-parity-v1", "cases": []}
    failures = []
    cases = samples("backends")
    if not cases:
        raise SystemExit("No local backend cases. See prototype/README.md for validation.local.json")
    for identifier, pdf, first, last in cases:
        truth = read_outline(pdf, first, last)
        results = {
            backend: evaluate(truth, predictions(pdf, first, last, backend))
            for backend in ("poppler", "pdfium")
        }
        compact = {
            backend: {
                key: value for key, value in result.items()
                if key not in {"matches", "missed", "extra"}
            }
            for backend, result in results.items()
        }
        report["cases"].append({"id": identifier, "pages": [first, last], "backends": compact})
        for metric in ("precision", "recall", "exact_page_accuracy", "hierarchy_accuracy"):
            if results["poppler"][metric] - results["pdfium"][metric] > 0.02:
                failures.append(f"{identifier}: PDFium {metric} trails Poppler by over 2%")
    report["passed"] = not failures
    report["failures"] = failures
    print(json.dumps(report, indent=2))
    if failures:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
