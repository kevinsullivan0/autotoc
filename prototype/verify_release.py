#!/usr/bin/env python3
"""Verify the shipped CLI on generated PDFs. Never traverse a private corpus."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from jsonschema import Draft202012Validator
from pypdf import PdfReader, PdfWriter
from pypdf.generic import DictionaryObject, NameObject, DecodedStreamObject

from evaluate import Entry, read_outline
from review_ir import apply_decisions
from validate_ir import validate

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "test_fixtures"


def normalize_title(title: str) -> str:
    # Drop printed decimal markers while retaining articles such as "A".
    text = re.sub(r"^(?:chapter\s+)?\d+(?:\.\d+)*\.?\s+", "", title.casefold())
    return " ".join(re.findall(r"\w+", text))


def check(condition: bool, message: str) -> None:
    if not condition:
        raise RuntimeError(message)


def text(x: int, y: int, size: int, title: str, font: str = "F") -> str:
    return f"BT /{font} {size} Tf {x} {y} Td ({title}) Tj ET"


def page(writer: PdfWriter, ops: list[str]) -> None:
    fonts = DictionaryObject()
    for key, name in [("F", "Helvetica"), ("B", "Helvetica-Bold")]:
        fonts[NameObject("/" + key)] = DictionaryObject(
            {
                NameObject("/Type"): NameObject("/Font"),
                NameObject("/Subtype"): NameObject("/Type1"),
                NameObject("/BaseFont"): NameObject("/" + name),
            }
        )
    pg = writer.add_blank_page(612, 792)
    pg[NameObject("/Resources")] = DictionaryObject({NameObject("/Font"): fonts})
    stream = DecodedStreamObject()
    stream.set_data("\n".join(ops).encode("ascii"))
    pg[NameObject("/Contents")] = writer._add_object(stream)


def write_handbook(pdf: Path, *, instructions: bool) -> list[Entry]:
    # A one-point change in size needs the bold face. A whole sentence
    # starting with an integer is a list item even if it uses that face.
    writer = PdfWriter()
    expected = []
    groups = [
        ("Getting started", "Equipment", "First measurements"),
        ("Building a prototype", "Sizing the container", "Choosing a pump"),
        ("Filling the reservoir", "Monitoring the water", "Filters and valves"),
        ("Taking measurements", "Results", "Future work"),
    ]
    for n, group in enumerate(groups, 1):
        ops = [text(66, 746, 10, "Field work handbook"), text(304, 31, 10, str(n))]
        for j, label in enumerate(group):
            y = 689 - j * 207
            if not instructions:
                ops.append(text(66, y, 12 if j else 14, label, "B"))
                expected.append(Entry(label, n, 2 if j else 1))
            for k in range(9):
                body = "Pipes carry water from one container to another. Check the pipe before starting."
                bold = instructions and k == 0
                if bold:
                    body = f"{3 * (n - 1) + j + 1}. Check the tube and place the clamp on the rim of the container."
                ops.append(text(66, y - 25 - k * 14, 11, body, "B" if bold else "F"))
        page(writer, ops)
    writer.write(pdf)
    return expected


def write_excerpt(pdf: Path) -> list[tuple[str, int, int]]:
    # Three aligned TOC columns share baselines. One printed leaf and all
    # three of its links are absent, but printed numbering still includes it.
    writer = PdfWriter()
    topics = ["Ash", "Cedar", "Larch", "Maple", "Birch", "Oak", "Pine", "Fir", "Alder"]
    front = [text(38, 739, 20, "Contents")]
    body = []
    expected = []
    for i, topic in enumerate(topics):
        folio = i + 11
        x = 36 + 184 * (i // 3)
        y = 676 - (i % 3) * 130
        chapter = [text(510, 30, 9, str(folio))]
        for j, label in enumerate(
            [topic + " forests", topic + " habitat", topic + " notes"]
        ):
            size = [12, 10, 10][j]
            front.extend(
                [
                    text(
                        x,
                        y - j * 28,
                        size,
                        ("> " if j == 2 else "") + label + " ........",
                    ),
                    text(x + 146, y - j * 28, size, str(folio)),
                ]
            )
            if folio == 15:
                continue
            chapter.append(text(55, 700 - j * 185, 21 - j * 2, label))
            for k in range(6):
                chapter.append(
                    text(
                        55,
                        670 - j * 185 - 16 * k,
                        10,
                        "Observations of new growth are recorded in a survey each spring.",
                    )
                )
            expected.append((label, 2 + len(body), j + 1))
        if folio != 15:
            body.append(chapter)
    page(writer, front)
    for ops in body:
        page(writer, ops)
    writer.write(pdf)
    return expected


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/autotoc")
    parser.add_argument(
        "--backend", choices=["auto", "pdfium", "poppler"], default="auto"
    )
    args = parser.parse_args()
    schema = json.loads(
        (ROOT / "prototype/schema/autotoc-ir-v1.schema.json").read_text()
    )
    Draft202012Validator.check_schema(schema)
    validator = Draft202012Validator(schema)
    manifest = json.loads((FIXTURES / "manifest.json").read_text())

    def run(*command: str | Path, data: str | None = None) -> str:
        return subprocess.run(
            [args.binary.resolve(), "--color", "never", *command],
            input=data,
            text=True,
            stdout=subprocess.PIPE,
            check=True,
        ).stdout

    count = 0
    for fixture in manifest["fixtures"]:
        name = fixture["id"]
        pdf = FIXTURES / fixture["pdf"]
        original = hashlib.sha256(pdf.read_bytes()).digest()
        ir_text = run(
            "infer", pdf, "--pages", "all", "--backend", args.backend, "--format", "ir"
        )
        ir = json.loads(ir_text)
        validator.validate(ir)
        check(ir["source_sha256"] == original.hex(), f"{name} wrong PDF fingerprint")
        check(
            len(ir["review"]) == len(ir["raw_candidates"]),
            f"{name} review is incomplete",
        )
        report = ir["policy_report"]
        check(
            report["detected_count"] == len(ir["raw_candidates"])
            and report["included_count"] == len(ir["candidates"])
            and report["included_count"] + report["omitted_count"]
            == report["detected_count"]
            and len(report["omitted"]) == report["omitted_count"],
            f"{name} inconsistent policy report",
        )
        errors = validate(ir)
        check(not errors, f"{name} invalid IR {errors}")
        run("validate", "-", data=ir_text)
        regions = {(r["page"], r["region_id"]) for r in ir["regions"]}
        check(
            all((c["page"], c["region_id"]) in regions for c in ir["raw_candidates"]),
            f"{name} orphaned layout evidence",
        )
        expected = [
            (normalize_title(item["title"]), item["page"], item["level"])
            for item in fixture["outline"]
        ]
        actual = [
            (normalize_title(c["text"]), c["page"], c["level"])
            for c in ir["candidates"]
        ]
        check(
            actual == expected,
            f"{name} ordered publisher outline differs\n{expected}\n{actual}",
        )
        selected = [Entry(c["text"], c["page"], c["level"]) for c in ir["candidates"]]
        with TemporaryDirectory(prefix="autotoc-verify-") as directory:
            output = Path(directory) / "generated.pdf"
            run(
                "generate-from-ir",
                "-",
                pdf,
                "--output",
                output,
                "--replace-existing",
                data=ir_text,
            )
            pages = len(PdfReader(pdf).pages)
            check(len(PdfReader(output).pages) == pages, f"{name} page count changed")
            check(
                read_outline(output, 1, pages) == selected,
                f"{name} saved outline differs from IR",
            )
            sidecar = run("sidecar", "-", "--output", "-", data=ir_text)
            direct_sidecar = run(
                "infer",
                pdf,
                "--pages",
                "all",
                "--format",
                "jsonl",
                "--backend",
                args.backend,
            )
            check(sidecar == direct_sidecar, f"{name} review changed sidecar bytes")
            lines = sidecar.splitlines()
            records = [json.loads(line) for line in lines]
            direct = Path(directory) / "direct.pdf"
            options = [
                "generate",
                pdf,
                "--output",
                direct,
                "--json",
                "--replace-existing",
                "--backend",
                args.backend,
            ]
            plan = json.loads(run(*options, "--dry-run"))
            check(
                not direct.exists() and plan["bookmarks_written"] == 0,
                f"{name} dry run wrote a PDF",
            )
            result = json.loads(run(*options))
            check(
                plan["bookmarks_planned"]
                == result["bookmarks_written"]
                == len(selected)
                and read_outline(direct, 1, pages) == selected,
                f"{name} direct generation disagrees with the plan or IR",
            )
            if name == "printed_toc":
                # A reviewed level must survive every consumer and file boundary.
                reviewed_path = Path(directory) / "reviewed.pdf"
                reviewed = apply_decisions(
                    json.loads(ir_text),
                    {
                        ir["candidates"][1]["line_id"]: {
                            "action": "keep",
                            "level": 1,
                            "title": "Revised heading",
                        }
                    },
                )
                validator.validate(reviewed)
                check(
                    reviewed["candidates"][1]["text"] == "Revised heading",
                    "lost reviewed title",
                )
                saved = json.dumps(reviewed)
                expected_rows = [
                    Entry(item["text"], item["page"], item["level"])
                    for item in reviewed["candidates"]
                ]
                check(
                    expected_rows[1].level != selected[1].level,
                    "review test has no change",
                )
                run(
                    "generate-from-ir",
                    "-",
                    pdf,
                    "--output",
                    reviewed_path,
                    "--replace-existing",
                    data=saved,
                )
                check(
                    read_outline(reviewed_path, 1, pages) == expected_rows,
                    "lost review in PDF",
                )
                reviewed_records = run(
                    "sidecar", "-", "--output", "-", data=saved
                ).splitlines()
                check(
                    json.loads(reviewed_records[1])["level"] == 1,
                    "lost review in sidecar",
                )
                check(
                    run("preview", "-", data=saved)
                    != run("preview", "-", data=ir_text),
                    "lost review in preview",
                )
                override = run(
                    "sidecar", "-", "--output", "-", "--policy", "minimal", data=saved
                )
                check(
                    all(
                        json.loads(line)["level"] == 1 for line in override.splitlines()
                    ),
                    "policy override ignored",
                )
            stack = []
            for row, item, candidate in zip(
                records, selected, ir["candidates"], strict=True
            ):
                stack = stack[: item.level - 1]
                check(
                    Entry(row["title"], row["page"], row["level"]) == item
                    and row["parent"] == (stack[-1]["title"] if stack else None)
                    and row["parent_id"] == (stack[-1]["line_id"] if stack else None)
                    and row["line_id"] == candidate["line_id"]
                    and row["source_line_ids"] == candidate["source_line_ids"]
                    and row["confidence_tier"] == candidate["confidence_tier"]
                    and item.page <= row["end_page"] <= pages,
                    f"{name} inconsistent sidecar record {row}",
                )
                stack.append(row)
        check(
            hashlib.sha256(pdf.read_bytes()).digest() == original,
            f"{name} input changed",
        )
        count += len(selected)
        print(f"{name} passed with {len(selected)} bookmarks")
    with TemporaryDirectory(prefix="autotoc-handbook-") as directory:
        for instructions in (True, False):
            pdf = Path(directory) / f"handbook-{instructions}.pdf"
            expected = write_handbook(pdf, instructions=instructions)
            data = json.loads(
                run("infer", pdf, "--backend", args.backend, "--apply-policy")
            )
            actual = [Entry(c["text"], c["page"], c["level"]) for c in data]
            check(actual == expected, f"handbook differs: {actual} vs {expected}")
        print("Handbook passed with 12 headings and no numbered instructions promoted")
    with TemporaryDirectory(prefix="autotoc-excerpt-") as directory:
        pdf = Path(directory) / "excerpt.pdf"
        output = Path(directory) / "linked.pdf"
        linked = Path(directory) / "linked-again.pdf"
        truth = write_excerpt(pdf)
        original = hashlib.sha256(pdf.read_bytes()).digest()
        ir_text = run(
            "infer", pdf, "--pages", "all", "--backend", args.backend, "--format", "ir"
        )
        ir = json.loads(ir_text)
        validator.validate(ir)
        check(not validate(ir), "invalid IR for abridged book")
        run("validate", "-", data=ir_text)
        options = ["--backend", args.backend, "--toc-links", "--json"]
        result = json.loads(run("generate", pdf, "--output", output, *options))
        check(
            result["toc_link_plan"]["parsed_count"] == 27,
            "lost rows in a multi-column table of contents",
        )
        check(
            result["toc_links"]["unresolved_count"] == 3,
            "missing leaf should have no links",
        )
        check(
            read_outline(output, 1, 9) == [Entry(*row) for row in truth],
            "wrong excerpt outline",
        )
        reader = PdfReader(output, strict=True)
        links = [a.get_object() for a in reader.pages[0]["/Annots"]]
        check(len(links) == len(truth), "unexpected number of annotations")
        for link, (label, page, level) in zip(links, truth, strict=True):
            action = link["/A"]
            dest = action["/D"]
            check(
                action["/S"] == "/GoTo"
                and dest[0].idnum == reader.pages[page - 1].indirect_reference.idnum
                and dest[1] == "/XYZ"
                and 0 <= float(dest[3]) - (700 - (level - 1) * 185) <= 32,
                f"wrong scroll position for {label}",
            )
        repeated = json.loads(
            run("generate", output, "--output", linked, "--merge-existing", *options)
        )
        check(
            repeated["bookmarks_written"] == 0
            and repeated["toc_links"]["skipped_existing"] == 24
            and linked.read_bytes() == output.read_bytes(),
            "reapplying navigation changed the excerpt",
        )
        check(
            hashlib.sha256(pdf.read_bytes()).digest() == original,
            "excerpt input changed",
        )
        print("Three-column excerpt passed with 24 bookmarks and links, 3 omitted rows")
    with TemporaryDirectory(prefix="autotoc-mixed-") as directory:
        # A blank divider is not a scan. A digital title page must not
        # suppress OCR planning on the rest of a mixed document.
        pdf = Path(directory) / "mixed.pdf"
        reader = PdfReader(FIXTURES / "ocr_scan_raster.pdf")
        writer = PdfWriter()
        writer.add_page(PdfReader(FIXTURES / "unnumbered.pdf").pages[0])
        writer.add_page(reader.pages[0])
        writer.add_blank_page(width=612, height=792)
        writer.add_page(reader.pages[1])
        writer.add_page(reader.pages[2])
        writer.write(pdf)
        ocr = json.loads(
            run(
                "generate",
                pdf,
                "--backend",
                args.backend,
                "--ocr",
                "auto",
                "--dry-run",
                "--json",
            )
        )["ocr_plan"]
        check(
            not ocr["executed"]
            and ocr["target_pages"] == [2, 4, 5]
            and "2,4-5" in ocr["command_preview"],
            f"mixed OCR plan differs: {ocr}",
        )
    print(
        f"Verified {count} ordered bookmarks across {len(manifest['fixtures'])} fixtures"
    )


if __name__ == "__main__":
    main()
