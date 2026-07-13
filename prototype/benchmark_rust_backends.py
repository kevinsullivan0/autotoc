#!/usr/bin/env python3
"""Compare PDFium and Poppler on established bounded real-PDF samples."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

from evaluate import Entry, evaluate, read_outline


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target" / "debug" / "autotoc"
CASES = [
    ("iolius", "iOlius et al. - 2024 - Decoding algorithms for surface codes.pdf", 20),
    ("mckenzie", "McKenzie - 2026 - Emergence from physics to biology, sociology, and computer science.pdf", 30),
    ("nixon", "Nixon et al. - 2026 - Vine Codes Low-Overhead Quantum LDPC Codes on a Planar Square Grid.pdf", 14),
]


def predictions(pdf: Path, last: int, backend: str) -> list[Entry]:
    completed = subprocess.run(
        [str(BINARY), "infer", str(pdf), "--pages", f"1-{last}", "--backend", backend],
        check=True,
        capture_output=True,
        text=True,
    )
    candidates = json.loads(completed.stdout)
    selected = [
        item for item in candidates
        if item.get("role", "heading") not in {"document_title", "abstract", "contents", "detail"}
        and "decimal child in appendix column" not in item.get("reasons", [])
    ]
    return [Entry(item["text"], item["page"], item.get("level") or 1) for item in selected]


def main() -> None:
    report = {"schema_version": "autotoc-rust-backend-parity-v1", "cases": []}
    failures = []
    for identifier, filename, last in CASES:
        pdf = ROOT / "test_pdfs" / filename
        truth = read_outline(pdf, 1, last)
        results = {
            backend: evaluate(truth, predictions(pdf, last, backend))
            for backend in ("poppler", "pdfium")
        }
        compact = {
            backend: {
                key: value for key, value in result.items()
                if key not in {"matches", "missed", "extra"}
            }
            for backend, result in results.items()
        }
        report["cases"].append({"id": identifier, "pages": [1, last], "backends": compact})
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
