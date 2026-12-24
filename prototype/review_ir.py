#!/usr/bin/env python3
"""Preview and correct AutoTOC candidates without re-extracting a PDF."""

from __future__ import annotations

import argparse
import json
from pathlib import Path


def candidate_key(item: dict) -> str:
    return item.get("line_id") or f"p{item['page']}:{item['text']}"


def uncertain_level(item: dict) -> bool:
    return (
        len(item.get("hierarchy_alternatives", [])) > 1
        and item.get("hierarchy_confidence", 1.0) < 0.65
    )


def single_line(text: str) -> str:
    return "".join(c if c.isprintable() else " " for c in text)


def format_tree(candidates: list[dict]) -> str:
    rows = []
    for item in candidates:
        level = int(item.get("level") or 1)
        confidence = item.get("confidence_tier", "low")
        marker = "?" if confidence == "low" else " "
        nesting = "  [check level]" if uncertain_level(item) else ""
        rows.append(
            f"{marker}{'  ' * (level - 1)}{single_line(item['text'])}  p. {item['page']}  {confidence}{nesting}"
        )
    return "\n".join(rows)


def apply_decisions(data: dict, decisions: dict[str, dict]) -> dict:
    if not isinstance(decisions, dict) or any(
        not isinstance(v, dict) for v in decisions.values()
    ):
        raise ValueError("decisions must map candidate identifiers to objects")
    expanded = dict(decisions)
    candidates = data.get("raw_candidates", [])
    by_key = {candidate_key(item): item for item in candidates}
    for key, decision in decisions.items():
        if key not in by_key:
            raise ValueError(f"unknown candidate {key!r}. Replay on the original IR")
        source = by_key[key]
        propagation = decision.get("propagate")
        if not propagation:
            continue
        if propagation not in {"style", "style_and_geometry"}:
            raise ValueError(f"unknown propagation mode {propagation!r}")
        if "title" in decision:
            raise ValueError("a title correction applies to one heading only")
        for item in candidates:
            if not source.get("style_key") or item.get("style_key") != source.get(
                "style_key"
            ):
                continue
            if item.get("role") != source.get("role"):
                continue
            if propagation == "style_and_geometry" and (
                item.get("column_id") != source.get("column_id")
                or abs(float(item.get("x0", 0)) - float(source.get("x0", 0))) > 12
            ):
                continue
            expanded.setdefault(candidate_key(item), decision)

    def apply(item: dict) -> dict | None:
        decision = expanded.get(candidate_key(item), {})
        action = decision.get("action", "keep")
        if action == "drop":
            return None
        if action != "keep":
            raise ValueError(f"unknown review action {action!r}")
        if "level" not in decision and "title" not in decision:
            return item
        result = {**item, "reasons": list(item.get("reasons", []))}
        if "title" in decision:
            title = decision["title"]
            if (
                not isinstance(title, str)
                or not title.strip()
                or single_line(title) != title
            ):
                raise ValueError(
                    "a corrected title must contain one nonempty printable line"
                )
            result["text"] = title.strip()
            result["char_count"] = len(result["text"])
            result["reasons"].append("manual review title correction")
        if "level" in decision:
            level = decision["level"]
            if type(level) is not int or not 1 <= level <= 255:
                raise ValueError(
                    "reviewed hierarchy levels must be integers from 1 to 255"
                )
            result.update(
                level=level, hierarchy_confidence=1.0, hierarchy_alternatives=[level]
            )
            result["reasons"].append("manual review hierarchy correction")
        return result

    # The two arrays become distinct objects when a saved IR is reopened.
    # Respect existing policy membership and correct the level in both.
    kept = [result for item in candidates if (result := apply(item)) is not None]
    data["raw_candidates"] = kept
    kept_by_id = {candidate_key(item): item for item in kept}
    kept_keys = kept_by_id.keys()
    data["candidates"] = [
        result
        for item in data.get("candidates", [])
        if candidate_key(item) in kept_keys and (result := apply(item)) is not None
    ]
    if "multiline_blocks" in data:
        sources = {line for item in kept for line in item.get("source_line_ids", [])}
        data["multiline_blocks"] = [
            block
            for block in data["multiline_blocks"]
            if set(block["source_line_ids"]) <= sources
        ]
    if "policy_report" in data:
        report = data["policy_report"]
        omitted = [
            {**row, "text": kept_by_id[candidate_key(row)]["text"]}
            for row in report.get("omitted", [])
            if candidate_key(row) in kept_keys
        ]
        report.update(
            detected_count=len(kept),
            included_count=len(data["candidates"]),
            omitted_count=len(omitted),
            omitted=omitted,
        )
    data["review_decisions"] = {**data.get("review_decisions", {}), **expanded}
    return data


def interactive_decisions(data: dict) -> dict[str, dict]:
    decisions: dict[str, dict] = {}
    for item in data.get("raw_candidates", []):
        if item.get("confidence_tier") == "high" and not uncertain_level(item):
            continue
        print(
            f"\n{single_line(item['text'])} — page {item['page']}, level {item.get('level')}, {item.get('confidence_tier')}"
        )
        print("Evidence", single_line(", ".join(item.get("reasons", []))))
        if uncertain_level(item):
            print(
                "Plausible levels", ", ".join(map(str, item["hierarchy_alternatives"]))
            )
        answer = (
            input("[Enter] keep, [d] drop, [r] rename, or new level 1-9 > ")
            .strip()
            .casefold()
        )
        if answer == "d":
            decisions[candidate_key(item)] = {"action": "drop"}
        elif answer == "r":
            title = input("Corrected title > ").strip()
            if title:
                decisions[candidate_key(item)] = {"action": "keep", "title": title}
        elif answer in "123456789" and len(answer) == 1:
            decisions[candidate_key(item)] = {"action": "keep", "level": int(answer)}
    return decisions


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ir_json", type=Path)
    parser.add_argument("--interactive", action="store_true")
    parser.add_argument(
        "--decisions", type=Path, help="apply a saved decisions JSON file"
    )
    parser.add_argument(
        "--output", type=Path, help="new corrected IR path; never overwrites input"
    )
    args = parser.parse_args()
    data = json.loads(args.ir_json.read_text())
    print(format_tree(data.get("candidates", [])))
    if not args.interactive and not args.decisions:
        return
    if args.output is None:
        parser.error("--output is required when applying corrections")
    decision_path = args.output.with_suffix(".decisions.json")
    for path in (args.output, decision_path):
        if path.exists() or path.is_symlink():
            parser.error(f"refusing to overwrite {path}")
    try:
        decisions = (
            json.loads(args.decisions.read_text())
            if args.decisions
            else interactive_decisions(data)
        )
        corrected = apply_decisions(data, decisions)
    except ValueError as exc:
        parser.error(str(exc))
    for path, payload in ((args.output, corrected), (decision_path, decisions)):
        with path.open("x", encoding="utf-8") as destination:
            json.dump(payload, destination, indent=2, ensure_ascii=False)
            destination.write("\n")
    print(f"Saved corrected IR: {args.output}")
    print(f"Saved reusable decisions: {decision_path}")


if __name__ == "__main__":
    main()
