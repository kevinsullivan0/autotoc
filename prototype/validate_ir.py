#!/usr/bin/env python3
"""Validate AutoTOC IR v1 invariants without third-party schema dependencies."""

from __future__ import annotations

import argparse
import json
from pathlib import Path


REQUIRED_TOP_LEVEL = {
    "schema_version", "pdf", "pages", "line_count", "policy", "policy_options",
    "page_roles", "page_templates", "regions", "words", "style_runs",
    "multiline_blocks", "candidates", "raw_candidates", "review", "performance",
}


def validate(data: dict) -> list[str]:
    errors: list[str] = []
    missing = REQUIRED_TOP_LEVEL - set(data)
    if missing:
        errors.append(f"missing top-level fields: {sorted(missing)}")
    if data.get("schema_version") != "autotoc-ir-v1":
        errors.append("schema_version must be autotoc-ir-v1")

    words = data.get("words", [])
    word_ids = [word.get("word_id") for word in words]
    if len(word_ids) != len(set(word_ids)):
        errors.append("word identifiers are not unique")
    word_id_set = set(word_ids)

    raw = data.get("raw_candidates", [])
    line_ids = {line.get("line_id") for line in raw}
    for line in raw:
        label = line.get("line_id", "<missing>")
        if not set(line.get("source_word_ids", [])) <= word_id_set:
            errors.append(f"{label}: unknown source_word_id")
        if line.get("x0", 0) > line.get("x1", 0) or line.get("top", 0) > line.get("bottom", 0):
            errors.append(f"{label}: inverted geometry")
        level = line.get("level")
        if level is not None and (isinstance(level, bool) or not isinstance(level, int) or level < 1):
            errors.append(f"{label}: invalid hierarchy level")
        confidence = line.get("confidence", -1)
        if isinstance(confidence, bool) or not isinstance(confidence, (int, float)) or not 0 <= confidence <= 1:
            errors.append(f"{label}: invalid confidence")

    for run in data.get("style_runs", []):
        if not set(run.get("source_word_ids", [])) <= word_id_set:
            errors.append(f"{run.get('run_id', '<missing>')}: unknown source_word_id")
    source_line_ids = {source for line in raw for source in line.get("source_line_ids", [])}
    for block in data.get("multiline_blocks", []):
        if not block.get("source_line_ids"):
            errors.append(f"{block.get('block_id', '<missing>')}: empty source_line_ids")
        elif not set(block["source_line_ids"]) <= source_line_ids:
            errors.append(f"{block.get('block_id', '<missing>')}: unknown source_line_id")

    raw_signatures = {(line.get("text"), line.get("page")) for line in raw}
    for candidate in data.get("candidates", []):
        label = candidate.get("line_id", "<missing>")
        signature = (candidate.get("text"), candidate.get("page"))
        if signature not in raw_signatures:
            errors.append(f"policy candidate not present in raw_candidates: {signature}")
        level = candidate.get("level")
        if level is not None and (isinstance(level, bool) or not isinstance(level, int) or level < 1):
            errors.append(f"{label}: invalid hierarchy level")
        confidence = candidate.get("confidence", -1)
        if isinstance(confidence, bool) or not isinstance(confidence, (int, float)) or not 0 <= confidence <= 1:
            errors.append(f"{label}: invalid confidence")
    if not line_ids and raw:
        errors.append("raw candidates are missing line identifiers")
    return errors


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ir_json", type=Path)
    args = parser.parse_args()
    errors = validate(json.loads(args.ir_json.read_text()))
    if errors:
        for error in errors:
            print(error)
        raise SystemExit(1)
    print("valid autotoc-ir-v1")


if __name__ == "__main__":
    main()
