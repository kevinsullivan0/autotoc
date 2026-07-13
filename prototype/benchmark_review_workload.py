#!/usr/bin/env python3
"""Measure bounded human-review workload on difficult synthetic fixtures."""

from __future__ import annotations

import json
import subprocess
import sys
from difflib import SequenceMatcher
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "test_fixtures"


def normalized(value: str) -> str:
    return "".join(character.lower() for character in value if character.isalnum() or character.isspace()).strip()


def title_match(left: str, right: str) -> bool:
    left = normalized(left)
    right = normalized(right)
    return left in right or right in left or SequenceMatcher(None, left, right).ratio() >= 0.82


def main() -> None:
    manifest = json.loads((FIXTURES / "manifest.json").read_text())
    wanted = {"inconsistent_typography", "ocr_scan"}
    reports = []
    for fixture in manifest["fixtures"]:
        if fixture["id"] not in wanted:
            continue
        last_page = max(item["page"] for item in fixture["outline"])
        completed = subprocess.run(
            [
                sys.executable,
                str(ROOT / "prototype" / "autotoc_prototype.py"),
                str(FIXTURES / fixture["pdf"]),
                "--pages",
                f"1-{last_page}",
                "--policy",
                "publisher",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        result = json.loads(completed.stdout)
        uncertain = [item for item in result["review"] if item["confidence_tier"] != "high"]
        accepted = [item for item in result["raw_candidates"]]
        unmatched_predictions = [
            item for item in accepted
            if not any(item["page"] == truth["page"] and title_match(item["text"], truth["title"]) for truth in fixture["outline"])
        ]
        missed_truth = [
            truth for truth in fixture["outline"]
            if not any(item["page"] == truth["page"] and title_match(item["text"], truth["title"]) for item in accepted)
        ]
        reports.append(
            {
                "id": fixture["id"],
                "ground_truth": len(fixture["outline"]),
                "accepted": len(accepted),
                "uncertain_presented": len(uncertain),
                "uncertain_per_heading": round(len(uncertain) / len(fixture["outline"]), 3),
                "corrections_required": len(unmatched_predictions) + len(missed_truth),
            }
        )
    report = {"schema_version": "autotoc-review-workload-v1", "fixtures": reports}
    print(json.dumps(report, indent=2))
    if any(item["corrections_required"] for item in reports):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
