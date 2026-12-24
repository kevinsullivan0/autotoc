"""Assemble a local AutoTOC build without exposing partial or stale bundles."""

from __future__ import annotations

import hashlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def checksums(directory: Path) -> str:
    rows = []
    for path in sorted(directory.rglob("*")):
        if path.is_file() and path != directory / "SHA256SUMS":
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            rows.append(f"{digest}  {path.relative_to(directory).as_posix()}\n")
    return "".join(rows)


def package(binary: Path, parent: Path) -> Path:
    binary = binary.resolve(strict=True)
    version = subprocess.check_output([binary, "--version"], text=True).split()[1]
    rust = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line[6:] for line in rust.splitlines() if line.startswith("host: "))
    output = parent / f"autotoc-{version}-{host}"
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".autotoc-", dir=parent) as temp:
        stage = Path(temp) / "bundle"
        stage.mkdir()
        shutil.copy2(binary, stage / "autotoc")
        for name in (
            "LICENSE",
            "CHANGELOG.md",
            "README.md",
            "ROADMAP.md",
            "docs/how-it-works.md",
            "docs/architecture/0001-pdf-backends.md",
            "docs/legal-validation.md",
            "prototype/schema/README.md",
            "prototype/README.md",
        ):
            (stage / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, stage / name)
        # These two files are intentionally source-only. The bundled guide
        # names them without linking to paths that aren't installed.
        readme = stage / "README.md"
        guide = readme.read_text(encoding="utf-8")
        for path in ("reference/autotoc", "contrib/skills/autotoc/SKILL.md"):
            guide = guide.replace(f"[`{path}`]({path})", f"`{path}`")
        readme.write_text(guide, encoding="utf-8")
        with (stage / "USAGE.txt").open("wb") as usage:
            for command in ([], ["generate"], ["toc-links"]):
                subprocess.run(
                    [binary, "--color", "never", *command, "--help"],
                    stdout=usage,
                    check=True,
                )
        subprocess.run(
            [
                sys.executable,
                ROOT / "scripts/collect_rust_licenses.py",
                stage / "licenses/rust",
            ],
            check=True,
        )
        if sys.platform == "darwin":
            vendor = ROOT / "vendor/pdfium"
            shutil.copy2(vendor / "lib/libpdfium.dylib", stage)
            notices = stage / "licenses/pdfium"
            shutil.copytree(vendor / "licenses", notices)
            shutil.copy2(vendor / "LICENSE", notices / "LICENSE")
        manifest = checksums(stage)
        (stage / "SHA256SUMS").write_text(manifest, encoding="utf-8")
        if output.is_symlink() or output.exists():
            if (
                not output.is_symlink()
                and (output / "SHA256SUMS").is_file()
                and (output / "SHA256SUMS").read_text(encoding="utf-8") == manifest
                and checksums(output) == manifest
            ):
                return output
            raise SystemExit(
                f"refusing to replace a different bundle at {output}. "
                "Choose a new AUTOTOC_DIST_DIR."
            )
        stage.rename(output)
    return output


if __name__ == "__main__":
    print(package(Path(sys.argv[1]), Path(sys.argv[2])))
