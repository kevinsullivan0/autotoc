#!/usr/bin/env python3
"""Bounded validation for ignored, authoritative public legal PDFs."""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PDFS = ROOT / "test_pdfs" / "legal_validation"
BINARY = ROOT / "target" / "debug" / "autotoc"
CASES = [
    {
        "id": "scotus-goldey",
        "file": "Goldey v. Fields - 2025.pdf",
        "pages": "1-6",
        "expected_rules": [],
        "expected_selected": 0,
    },
    {
        "id": "federal-rules-evidence",
        "file": "Federal Rules of Evidence - 2024.pdf",
        "pages": "1-20",
        "expected_rules": [
            "101", "102", "103", "104", "105", "106", "107", "201",
            "301", "302", "401", "402", "403", "404", "405", "406",
        ],
    },
    {
        "id": "federal-rules-civil",
        "file": "Federal Rules of Civil Procedure - 2024.pdf",
        "pages": "1-20",
        "expected_rules": ["1", "2", "3", "4"],
    },
]


def infer(pdf: Path, pages: str) -> list[dict]:
    return json.loads(
        subprocess.run(
            [str(BINARY), "infer", str(pdf), "--pages", pages, "--backend", "pdfium"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )


def main() -> None:
    results = []
    passed = True
    for case in CASES:
        pdf = PDFS / case["file"]
        if not pdf.exists():
            results.append({"id": case["id"], "status": "missing"})
            continue
        candidates = infer(pdf, case["pages"])
        selected = [item for item in candidates if item["role"] == "heading"]
        rules = []
        for item in selected:
            match = re.match(r"Rule\s+(\d+)\.", item["text"], re.IGNORECASE)
            if match:
                rules.append(match.group(1))
        missing = sorted(set(case["expected_rules"]) - set(rules), key=int)
        extra = sorted(set(rules) - set(case["expected_rules"]), key=int)
        case_passed = not missing and not extra
        if "expected_selected" in case:
            case_passed &= len(selected) == case["expected_selected"]
        passed &= case_passed
        results.append(
            {
                "id": case["id"],
                "status": "tested",
                "pages": case["pages"],
                "selected_count": len(selected),
                "rule_markers": rules,
                "missing_rule_markers": missing,
                "extra_rule_markers": extra,
                "passed": case_passed,
            }
        )
    print(json.dumps({"schema_version": "autotoc-legal-validation-v1", "cases": results, "passed": passed}, indent=2))
    if not passed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
