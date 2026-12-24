"""Opt-in lists of local PDF ranges, never a directory traversal."""

from __future__ import annotations

import json
from pathlib import Path

MANIFEST = Path(__file__).resolve().parents[1] / "validation.local.json"


def samples(suite: str, path: Path = MANIFEST) -> list[tuple[str, Path, int, int]]:
    if not path.is_file():
        return []
    records = json.loads(path.read_text(encoding="utf-8")).get(suite, [])
    seen = set()
    result = []
    for record in records:
        label, pdf = record["id"], record["pdf"]
        first, last = record["pages"]
        if not isinstance(label, str) or not label or label in seen:
            raise ValueError(f"{suite} requires distinct nonempty sample IDs")
        if type(first) is not int or type(last) is not int or not 1 <= first <= last < first + 30:
            raise ValueError(f"{label} requires a one-based range of at most 30 pages")
        seen.add(label)
        result.append((label, path.parent / Path(pdf).expanduser(), first, last))
    return result
