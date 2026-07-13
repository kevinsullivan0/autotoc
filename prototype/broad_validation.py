#!/usr/bin/env python3
"""Run bounded, opt-in validation against locally copied real PDFs.

The PDF directory is gitignored. Missing files are reported and skipped, so this
script is safe in a public checkout that does not contain the private corpus.
"""

from __future__ import annotations

import json
import subprocess
from collections import Counter
from pathlib import Path

from evaluate import Entry, evaluate, normalize_title, read_outline, similarity


ROOT = Path(__file__).resolve().parents[1]
PDFS = ROOT / "test_pdfs" / "broad_validation"
BINARY = ROOT / "target" / "debug" / "autotoc"
CASES = [
    ("pleasant", "Pleasant - 2006 - The Science behind the Three Sisters Mound System.pdf", 1, 9),
    ("orus", "Orus - 2014 - A Practical Introduction to Tensor Networks Matrix Product States and Projected Entangled Pair Stat.pdf", 1, 15),
    ("lund", "Lund et al. - 2023 - ChatGPT and a New Academic Reality Artificial Intelligence-Written Research Papers and the Ethics o.pdf", 1, 15),
    ("fox", "Fox et al. - 2026 - Semiclassical Gravity Efficiently Solves $mathsf{NP}$-Complete Problems.pdf", 1, 15),
    ("hatcher-front", "Allen Hatcher - Algebraic Topology.pdf", 1, 15),
    ("field-emitters", "2017 - Field emitters.pdf", 1, 15),
    ("hall-front", "Hall - 2013 - Quantum Theory for Mathematicians.pdf", 1, 15),
    ("greensite-front", "Greensite - Lecture Notes on Quantum Mechanics.pdf", 1, 15),
]


def run_json(*arguments: str) -> object:
    return json.loads(
        subprocess.run(
            [str(BINARY), *arguments], check=True, capture_output=True, text=True
        ).stdout
    )


def selected(candidates: list[dict]) -> list[Entry]:
    entries = [
        Entry(item["text"], item["page"], item.get("level") or 1)
        for item in candidates
        if item.get("role", "heading")
        not in {"document_title", "abstract", "contents", "detail"}
    ]
    result = []
    previous = 0
    for item in entries:
        level = 1 if not previous else min(item.level, previous + 1)
        result.append(Entry(item.title, item.page, level))
        previous = level
    return result


def policy_truth(truth: list[Entry], candidates: list[dict]) -> tuple[list[Entry], list[dict]]:
    """Separate explicit publisher-policy omissions from detector misses."""
    kept: list[Entry] = []
    omitted: list[dict] = []
    excluded_roles = {"document_title", "abstract", "contents", "detail"}
    for index, expected in enumerate(truth):
        normalized = normalize_title(expected.title)
        reason = None
        if normalized in {"abstract", "contents", "table of contents"}:
            reason = normalized
        else:
            nearby = [
                item
                for item in candidates
                if abs(item["page"] - expected.page) <= 1
                and item.get("role", "heading") in excluded_roles
            ]
            best = max(
                nearby,
                key=lambda item: similarity(expected.title, item["text"]),
                default=None,
            )
            if best and similarity(expected.title, best["text"]) >= 0.65:
                reason = best.get("role", "detail")
            elif index == 0 and expected.page == 1:
                truth_compact = "".join(normalized.split())
                fragments = {
                    "".join(normalize_title(item["text"]).split())
                    for item in nearby
                    if item.get("role") in {"document_title", "detail"}
                }
                covered = sum(len(fragment) for fragment in fragments if fragment in truth_compact)
                if truth_compact and covered / len(truth_compact) >= 0.50:
                    reason = "document_title_fragments"
        if reason:
            omitted.append({"title": expected.title, "page": expected.page, "reason": reason})
        else:
            kept.append(expected)
    return kept, omitted


def main() -> None:
    report: dict[str, object] = {
        "schema_version": "autotoc-broad-validation-v1",
        "backend": "pdfium",
        "cases": [],
    }
    for identifier, filename, first, last in CASES:
        pdf = PDFS / filename
        if not pdf.exists():
            report["cases"].append({"id": identifier, "status": "missing"})
            continue
        inspection = run_json("inspect", str(pdf))
        candidates = run_json(
            "infer", str(pdf), "--pages", f"{first}-{last}", "--backend", "pdfium"
        )
        assert isinstance(inspection, dict) and isinstance(candidates, list)
        titles = [item["text"] for item in candidates]
        normalized = ["".join(character.lower() for character in title if character.isalnum()) for title in titles]
        duplicates = sorted(title for title, count in Counter(normalized).items() if title and count > 1)
        case: dict[str, object] = {
            "id": identifier,
            "status": "tested",
            "pages": [first, last],
            "document_pages": inspection["page_count"],
            "has_outline": inspection["has_outline"],
            "candidate_count": len(candidates),
            "selected_count": len(selected(candidates)),
            "roles": dict(sorted(Counter(item.get("role", "heading") for item in candidates).items())),
            "duplicate_normalized_titles": duplicates,
        }
        if inspection["has_outline"]:
            truth = read_outline(pdf, first, last)
            predictions = selected(candidates)
            raw_metrics = evaluate(truth, predictions)
            filtered_truth, intentional = policy_truth(truth, candidates)
            metrics = evaluate(filtered_truth, predictions)
            case["raw_outline_metrics"] = {
                key: value
                for key, value in raw_metrics.items()
                if key not in {"matches", "missed", "extra"}
            }
            case["policy_outline_metrics"] = {
                key: value
                for key, value in metrics.items()
                if key not in {"matches", "missed", "extra"}
            }
            case["intentional_policy_omissions"] = intentional
            case["missed"] = [item["title"] for item in metrics["missed"]]
            case["extra"] = [item["title"] for item in metrics["extra"]]
        report["cases"].append(case)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
