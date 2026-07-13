---
name: autotoc
description: Safely inspect PDFs, infer document structure, generate nested PDF bookmarks, and emit JSONL section sidecars with the local AutoTOC CLI. Use when an agent needs to add or review bookmarks for academic papers, books, legal documents, or OCR-layer PDFs; navigate a PDF by inferred sections; install AutoTOC from its source checkout on macOS; or choose preserve, merge, replace, policy, and bounded OCR options without modifying the source PDF.
---

# AutoTOC

Use the installed `autotoc` CLI as a local, CPU-only PDF structure tool. Keep
the source PDF unchanged, prefer bounded inspection, and make expensive OCR or
existing-outline decisions explicit.

## Ensure AutoTOC is available

Run `command -v autotoc`. If it is missing:

1. Look for an AutoTOC source checkout containing `scripts/install_macos.sh`.
2. On macOS, explain that the installer downloads checksum-verified PDFium,
   builds with locked Rust dependencies, and writes to `~/.local/bin`.
3. Obtain user authorization before downloads or writes outside the checkout.
4. Run `./scripts/install_macos.sh` from the checkout.
5. Follow the installer's `$SHELL`-specific PATH instruction if needed.

Do not run the macOS installer on Linux or WSL. Linux users must build from
source and supply a trusted PDFium 7763-compatible `libpdfium.so`; they can set
`AUTOTOC_PDFIUM_LIB` to its absolute path. Native Windows is unsupported.

## Follow the safe workflow

1. Confirm the input PDF and desired output. Never use the input path as the
   output path.
2. Inspect metadata before inference:

   ```sh
   autotoc --color never inspect document.pdf
   ```

3. If the document is large or unfamiliar, start with 10–20 representative
   pages. Do not process a whole book merely to explore behavior:

   ```sh
   autotoc --color never infer document.pdf --pages 1-20
   ```

4. Review candidate titles, pages, levels, uncertainty, and obvious captions,
   headers, equations, or reference-entry false positives. Expand the page range
   only as needed.
5. Choose an existing-outline mode when `inspect` reports bookmarks:
   - `--preserve-existing`: copy the original outline unchanged.
   - `--merge-existing`: retain existing nodes and add nonduplicates.
   - `--replace-existing`: discard the existing outline and use inferred nodes.
   Ask the user before merge or replacement when their intent is unclear.
6. Generate to an explicit new path and normally request a JSONL sidecar:

   ```sh
   autotoc generate document.pdf \
     --output document_tagged.pdf \
     --policy publisher \
     --sidecar document.outline.jsonl
   ```

7. Verify that the output exists and inspect it independently when tooling is
   available. Confirm that the source file still has the same hash for
   high-assurance workflows.

## Choose policy deliberately

- Use `publisher` by default for conventional navigation.
- Use `minimal` for top-level navigation only.
- Use `detailed` only when the user wants title, abstract, contents, and finer
  structural details.
- Use `custom` with controls such as `--max-depth`, `--include-title`,
  `--include-abstract`, `--include-contents`, or `--exclude-references` when the
  requested behavior is explicit.

## Treat OCR as an explicit escalation

Do not launch OCR during ordinary inspection. Use `--ocr auto` or `--ocr force`
without `--run-ocr` to show the planned bounded OCR command first. Report the
page scope and expected CPU cost, then obtain user authorization before adding
`--run-ocr`. Keep OCR page ranges small; AutoTOC limits a run to 50 pages and
never overwrites the original.

## Preserve machine-readable output

Use `--color never` when parsing or capturing output. Do not post-process JSON or
JSONL with terminal formatting. The sidecar gives agents deterministic section
ranges, parent relationships, confidence, and source evidence without requiring
the full PDF context.
