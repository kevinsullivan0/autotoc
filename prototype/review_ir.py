#!/usr/bin/env python3
"""Preview and correct AutoTOC candidates without re-extracting a PDF."""

from __future__ import annotations

import argparse
import json
from pathlib import Path


def candidate_key(item: dict) -> str:
    return item.get("line_id") or f"p{item['page']}:{item['text']}"


def format_tree(candidates: list[dict]) -> str:
    rows = []
    for item in candidates:
        level = int(item.get("level") or 1)
        confidence = item.get("confidence_tier", "low")
        marker = "?" if confidence == "low" else " "
        rows.append(f"{marker}{'  ' * (level - 1)}{item['text']}  p. {item['page']}  {confidence}")
    return "\n".join(rows)


def apply_decisions(data: dict, decisions: dict[str, dict]) -> dict:
    expanded = dict(decisions)
    candidates = data.get("raw_candidates", [])
    by_key = {candidate_key(item): item for item in candidates}
    for key, decision in decisions.items():
        source = by_key.get(key)
        propagation = decision.get("propagate")
        if source is None or propagation not in {"style", "style_and_geometry"}:
            continue
        for item in candidates:
            if not source.get("style_key") or item.get("style_key") != source.get("style_key"):
                continue
            if item.get("role") != source.get("role"):
                continue
            if propagation == "style_and_geometry" and (
                item.get("column_id") != source.get("column_id")
                or abs(float(item.get("x0", 0)) - float(source.get("x0", 0))) > 12
            ):
                continue
            expanded.setdefault(candidate_key(item), decision)
    kept = []
    for item in candidates:
        decision = expanded.get(candidate_key(item), {"action": "keep"})
        if decision.get("action") == "drop":
            continue
        if "level" in decision:
            item["level"] = int(decision["level"])
            item.setdefault("reasons", []).append("manual review hierarchy correction")
            item["hierarchy_confidence"] = 1.0
        kept.append(item)
    data["raw_candidates"] = kept
    kept_keys = {candidate_key(item) for item in kept}
    data["candidates"] = [item for item in data.get("candidates", []) if candidate_key(item) in kept_keys]
    data["review_decisions"] = expanded
    return data


def interactive_decisions(data: dict) -> dict[str, dict]:
    decisions: dict[str, dict] = {}
    for item in data.get("raw_candidates", []):
        if item.get("confidence_tier") == "high":
            continue
        print(f"\n{item['text']} — page {item['page']}, level {item.get('level')}, {item.get('confidence_tier')}")
        print("Evidence:", "; ".join(item.get("reasons", [])))
        answer = input("[Enter] keep, [d] drop, or new level 1-9: ").strip().casefold()
        if answer == "d":
            decisions[candidate_key(item)] = {"action": "drop"}
        elif answer.isdigit() and 1 <= int(answer) <= 9:
            decisions[candidate_key(item)] = {"action": "keep", "level": int(answer)}
    return decisions


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ir_json", type=Path)
    parser.add_argument("--interactive", action="store_true")
    parser.add_argument("--decisions", type=Path, help="apply a saved decisions JSON file")
    parser.add_argument("--output", type=Path, help="new corrected IR path; never overwrites input")
    args = parser.parse_args()
    data = json.loads(args.ir_json.read_text())
    print(format_tree(data.get("candidates", [])))
    if not args.interactive and not args.decisions:
        return
    if args.output is None:
        parser.error("--output is required when applying corrections")
    if args.output.resolve() == args.ir_json.resolve():
        parser.error("--output must differ from the input IR")
    decisions = json.loads(args.decisions.read_text()) if args.decisions else interactive_decisions(data)
    corrected = apply_decisions(data, decisions)
    args.output.write_text(json.dumps(corrected, indent=2, ensure_ascii=False) + "\n")
    decision_path = args.output.with_suffix(".decisions.json")
    decision_path.write_text(json.dumps(decisions, indent=2, ensure_ascii=False) + "\n")
    print(f"Saved corrected IR: {args.output}")
    print(f"Saved reusable decisions: {decision_path}")


if __name__ == "__main__":
    main()
