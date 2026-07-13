#!/usr/bin/env python3
"""Compare Rust IR validation and publisher policy with the Python oracle."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from pypdf import PdfReader


ROOT = Path(__file__).resolve().parents[1]


def signature(items: list[dict]) -> list[tuple[str, int, int | None]]:
    return [(item["text"], int(item["page"]), item.get("level")) for item in items]


def check_fixture(fixture: dict, binary: Path) -> dict:
    pdf = ROOT / "test_fixtures" / fixture["pdf"]
    pages = len(PdfReader(pdf).pages)
    if pages > 50:
        raise ValueError(f"refusing parity fixture over 50 pages: {pdf}")
    with tempfile.TemporaryDirectory(prefix="autotoc-parity-") as directory:
        ir_path = Path(directory) / "python-ir.json"
        prediction = subprocess.run(
            [sys.executable, str(ROOT / "prototype" / "autotoc_prototype.py"), str(pdf), "--pages", f"1-{pages}", "--policy", "publisher"],
            check=True, capture_output=True, text=True,
        )
        ir_path.write_text(prediction.stdout)
        data = json.loads(prediction.stdout)
        validation = subprocess.run([str(binary), "validate", str(ir_path)], capture_output=True, text=True)
        rust_policy = subprocess.run(
            [str(binary), "policy", str(ir_path), "--policy", "publisher"],
            check=True, capture_output=True, text=True,
        )
        rust_candidates = json.loads(rust_policy.stdout)
        return {
            "id": fixture["id"],
            "validation_passed": validation.returncode == 0,
            "policy_parity": signature(data["candidates"]) == signature(rust_candidates),
            "python_count": len(data["candidates"]),
            "rust_count": len(rust_candidates),
        }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "debug" / "autotoc")
    args = parser.parse_args()
    if not args.binary.exists():
        parser.error(f"Rust binary not found: {args.binary}; run cargo build --offline")
    manifest = json.loads((ROOT / "test_fixtures" / "manifest.json").read_text())
    fixtures = [check_fixture(item, args.binary.resolve()) for item in manifest["fixtures"]]
    report = {"schema_version": "autotoc-rust-parity-v1", "fixtures": fixtures, "passed": all(item["validation_passed"] and item["policy_parity"] for item in fixtures)}
    print(json.dumps(report, indent=2))
    if not report["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
