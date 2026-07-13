#!/usr/bin/env python3
"""Evaluate prototype heading JSON against an existing PDF bookmark outline."""

from __future__ import annotations

import argparse
import json
import re
import unicodedata
from dataclasses import dataclass
from difflib import SequenceMatcher
from pathlib import Path

from pypdf import PdfReader


LEADING_MARKER = re.compile(
    r"^\s*(?:(?:appendix|section|chapter|part|article)\s+)?"
    r"(?:\d+(?:\.\d+)*|[IVXLCDM]+|[A-Z])\.?\s+",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Entry:
    title: str
    page: int
    level: int


def normalize_title(title: str) -> str:
    text = unicodedata.normalize("NFKD", title).casefold()
    text = "".join(ch for ch in text if not unicodedata.combining(ch))
    text = LEADING_MARKER.sub("", text)
    text = re.sub(r"[^a-z0-9]+", " ", text)
    return re.sub(r"\s+", " ", text).strip()


def similarity(left: str, right: str) -> float:
    a, b = normalize_title(left), normalize_title(right)
    if not a or not b:
        return 0.0
    if a == b:
        return 1.0
    return SequenceMatcher(None, a, b).ratio()


def read_outline(pdf: Path, first: int, last: int) -> list[Entry]:
    reader = PdfReader(pdf)
    result: list[Entry] = []

    def walk(items: list, level: int = 1) -> None:
        for item in items:
            if isinstance(item, list):
                walk(item, level + 1)
                continue
            page = reader.get_destination_page_number(item) + 1
            if first <= page <= last:
                result.append(Entry(str(item.title), page, level))

    walk(reader.outline)
    return result


def read_predictions(path: Path, policy_override: str | None = None) -> tuple[Path, int, int, str, list[Entry]]:
    data = json.loads(path.read_text())
    first, last = data["pages"]
    policy = policy_override or data.get("policy", "legacy")
    items = data.get("raw_candidates", data["candidates"])
    if policy == "minimal":
        items = [item for item in items if item["level"] == 1]
    elif policy == "publisher":
        items = [
            item
            for item in items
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
    elif policy != "detailed" and policy != "legacy":
        raise ValueError(f"unknown policy: {policy}")
    predictions = [
        Entry(item["text"], int(item["page"]), int(item["level"] or 1))
        for item in items
    ]
    return Path(data["pdf"]), first, last, policy, predictions


def match_entries(
    truth: list[Entry], predictions: list[Entry], threshold: float = 0.72
) -> list[tuple[int, int, float]]:
    """Greedy maximum-score matching with page proximity as a hard guard."""
    possible: list[tuple[float, int, int]] = []
    for truth_index, expected in enumerate(truth):
        for prediction_index, actual in enumerate(predictions):
            page_distance = abs(expected.page - actual.page)
            if page_distance > 1:
                continue
            title_score = similarity(expected.title, actual.title)
            if title_score < threshold:
                continue
            score = title_score - 0.08 * page_distance
            possible.append((score, truth_index, prediction_index))

    matches: list[tuple[int, int, float]] = []
    used_truth: set[int] = set()
    used_predictions: set[int] = set()
    for score, truth_index, prediction_index in sorted(possible, reverse=True):
        if truth_index in used_truth or prediction_index in used_predictions:
            continue
        used_truth.add(truth_index)
        used_predictions.add(prediction_index)
        matches.append((truth_index, prediction_index, score))
    return sorted(matches)


def evaluate(truth: list[Entry], predictions: list[Entry]) -> dict:
    matches = match_entries(truth, predictions)
    matched_truth = {truth_index for truth_index, _, _ in matches}
    matched_predictions = {prediction_index for _, prediction_index, _ in matches}
    true_positive = len(matches)
    precision = true_positive / len(predictions) if predictions else 0.0
    recall = true_positive / len(truth) if truth else 0.0
    f1 = 2 * precision * recall / (precision + recall) if precision + recall else 0.0
    exact_pages = sum(truth[t].page == predictions[p].page for t, p, _ in matches)
    exact_levels = sum(truth[t].level == predictions[p].level for t, p, _ in matches)
    offsets = [truth[t].level - predictions[p].level for t, p, _ in matches]
    best_offset = max(set(offsets), key=offsets.count) if offsets else 0
    offset_levels = sum(
        truth[t].level == predictions[p].level + best_offset for t, p, _ in matches
    )
    return {
        "ground_truth_count": len(truth),
        "prediction_count": len(predictions),
        "matched_count": true_positive,
        "precision": round(precision, 4),
        "recall": round(recall, 4),
        "f1": round(f1, 4),
        "exact_page_accuracy": round(exact_pages / true_positive, 4) if true_positive else 0.0,
        "raw_absolute_hierarchy_accuracy": round(exact_levels / true_positive, 4) if true_positive else 0.0,
        "hierarchy_level_offset": best_offset,
        "hierarchy_accuracy": round(offset_levels / true_positive, 4) if true_positive else 0.0,
        "matches": [
            {
                "truth": truth[t].__dict__,
                "prediction": predictions[p].__dict__,
                "score": round(score, 4),
            }
            for t, p, score in matches
        ],
        "missed": [truth[index].__dict__ for index in range(len(truth)) if index not in matched_truth],
        "extra": [
            predictions[index].__dict__
            for index in range(len(predictions))
            if index not in matched_predictions
        ],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prediction_json", type=Path)
    parser.add_argument("--policy", choices=("minimal", "publisher", "detailed"))
    parser.add_argument("--pretty", action="store_true")
    args = parser.parse_args()
    pdf, first, last, policy, predictions = read_predictions(args.prediction_json, args.policy)
    truth = read_outline(pdf, first, last)
    result = {"pdf": str(pdf), "pages": [first, last], "policy": policy, **evaluate(truth, predictions)}
    print(json.dumps(result, indent=2 if args.pretty else None, ensure_ascii=False))


if __name__ == "__main__":
    main()
