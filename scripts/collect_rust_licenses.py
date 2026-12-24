#!/usr/bin/env python3
"""Collect license and notice files for every locked third-party Cargo package."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlparse


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "dist" / "rust-licenses"
PATTERNS = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*")


def manifest_directory(url: str) -> Path:
    parsed = urlparse(url)
    if not parsed.scheme:
        return Path(url).parent
    if parsed.scheme != "file":
        raise RuntimeError(f"unsupported manifest URL: {url}")
    return Path(unquote(parsed.path)).parent


def main() -> None:
    if OUTPUT.exists() or OUTPUT.is_symlink():
        raise SystemExit(f"refusing to replace an existing directory: {OUTPUT}")
    host = next(
        line.split(":", 1)[1].strip()
        for line in subprocess.run(
            ["rustc", "-vV"], check=True, capture_output=True, text=True
        ).stdout.splitlines()
        if line.startswith("host:")
    )
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    tree = subprocess.run(
        [
            "cargo",
            "tree",
            "--locked",
            "--target",
            host,
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    shipped = {
        (parts[0], parts[1].removeprefix("v"))
        for line in tree.splitlines()
        if len(parts := line.split()) >= 2 and parts[1].startswith("v")
    }
    OUTPUT.mkdir(parents=True)
    missing: list[str] = []
    packages = [
        package
        for package in metadata["packages"]
        if package.get("source") and (package["name"], package["version"]) in shipped
    ]
    for package in sorted(packages, key=lambda item: (item["name"], item["version"])):
        source = manifest_directory(package["manifest_path"])
        files = sorted(
            {path for pattern in PATTERNS for path in source.glob(pattern) if path.is_file()}
        )
        if not files:
            missing.append(
                f"{package['name']} {package['version']} ({package.get('license') or 'unknown'})"
            )
            continue
        destination = OUTPUT / f"{package['name']}-{package['version']}"
        destination.mkdir()
        for path in files:
            shutil.copy2(path, destination / path.name)
    if missing:
        raise SystemExit("missing dependency license files:\n" + "\n".join(missing))
    print(f"collected licenses for {len(packages)} Cargo packages in {OUTPUT}")


if __name__ == "__main__":
    main()
