---
name: autotoc
description: Safely inspect PDFs, infer document structure, generate nested PDF bookmarks, add clickable hyperref-style links to in-page tables of contents, and emit JSONL section sidecars with the local AutoTOC CLI. Use when an agent needs to add or review bookmarks or clickable printed-TOC links for academic papers, books, legal documents, or OCR-layer PDFs; navigate a PDF by inferred sections; compose IR/JSONL pipelines; install AutoTOC from its source checkout on macOS; or choose preserve, merge, replace, policy, and bounded OCR options without modifying the source PDF.
---

# AutoTOC

Use the installed `autotoc` CLI as a local, CPU-only PDF structure tool. Keep
the source PDF unchanged, prefer bounded inspection, and make expensive OCR or
existing-outline decisions explicit.

## Ensure AutoTOC is available

Check `command -v autotoc` and `autotoc --version`. These instructions cover
1.0.0. If the executable is missing, use the following steps.

1. Look for an AutoTOC source checkout containing `scripts/install_macos.sh`.
2. On macOS, explain that the installer downloads checksum-verified PDFium,
   builds with Rust 1.88 or newer and locked dependencies, and writes to
   `~/.local/bin` by default. `AUTOTOC_INSTALL_DIR` selects another location.
3. Obtain user authorization before downloads or writes outside the checkout.
4. Run `./scripts/install_macos.sh` from the checkout.
5. Follow the installer's `$SHELL`-specific PATH instruction if needed.

Do not run the macOS installer on Linux or WSL. Linux users must build from
source and supply a trusted PDFium 7763-compatible `libpdfium.so`; they can set
`AUTOTOC_PDFIUM_LIB` to its absolute path. Native Windows is unsupported.

## Follow the safe workflow

1. Confirm the input PDF and desired output. Never use the input path as the
   output path. Choose a fresh filename for each sidecar as well.
2. Inspect metadata (and optionally existing bookmarks) before inference:

   ```sh
   autotoc --color never inspect document.pdf --outline
   ```

   Check `encrypted` and `has_signature`. A rewrite requires an unsigned,
   unencrypted document. The CLI does not validate signatures.

3. If the document is large or unfamiliar, start with 10–20 representative
   pages. Do not process a whole book merely to explore behavior:

   ```sh
   autotoc --color never infer document.pdf --pages 1-20 --format jsonl
   ```

   You can also preview a PDF directly without writing files:

   ```sh
   autotoc --color never preview document.pdf --pages 1-20
   ```

   `--pages` accepts single pages (`5`), ranges (`1-20`), open-ended ranges
   (`10-`), or `all`.

4. Review candidate titles, pages, levels, uncertainty, and obvious captions,
   headers, equations, or reference-entry false positives. Expand the page range
   only as needed. `[check level]` means the heading is plausible but more
   than one parent fits. Verify the alternatives in the IR.
5. Choose an existing-outline mode when `inspect` reports bookmarks:
   - `--preserve-existing`: keep the original outline unchanged.
   - `--merge-existing`: retain existing nodes and add nonduplicates.
   - `--replace-existing`: discard the existing outline and use inferred nodes.
   Ask the user before merge or replacement when their intent is unclear.
6. If the user wants clickable `hyperref`-style links on an in-page printed
   Table of Contents, inspect the read-only link plan first:

   ```sh
   autotoc --color never toc-links document.pdf --pages 1-30
   ```

   Verify TOC pages, page-number ranges and resolved targets. A short
   inspection may lack evidence from later pages. Check the full plan
   before writing an abridged volume when full analysis is in scope.
   Leave unavailable entries unlinked. Then pass
   `--toc-links` to `generate` (use `--toc-link-mode add-missing` by default to
   preserve existing links, or `--toc-link-mode replace`; choose
   `--toc-link-style hidden|box|underline`). You can combine `--toc-links` with
   `--preserve-existing` to add clickable TOC links without changing existing
   bookmarks.

7. Use `--dry-run --json` when you want a machine-readable plan before writing:

   ```sh
   autotoc --color never generate document.pdf \
     --output document_tagged.pdf \
     --policy publisher \
     --toc-links \
     --dry-run \
     --json
   ```

8. Generate to an explicit new path and normally request `--json` (for agent
   summaries) and/or a JSONL sidecar:

   ```sh
   autotoc --color never generate document.pdf \
     --output document_tagged.pdf \
     --policy publisher \
     --toc-links \
     --sidecar document.outline.jsonl \
     --json
   ```

9. Verify that the output exists and inspect it independently when tooling is
   available. Confirm that the source file still has the same hash for
   high-assurance workflows.

## Compose with stdin and stdout

AutoTOC commands compose cleanly over Unix pipes using `-` and `--format`:

```sh
autotoc --color never infer document.pdf --pages 1-20 --format ir \
  | autotoc --color never policy - --policy minimal
```

- `infer --format json|ir|tree|jsonl` emits raw candidates, `autotoc-ir-v1`,
  tree preview, or JSONL sidecar records directly to stdout.
- `validate`, `preview`, `policy`, `sidecar`, and `generate-from-ir` accept `-`
  to read IR JSON from stdin.
- `sidecar --output -` and `generate --sidecar -` write JSONL to stdout.

The IR from `infer --format ir` includes a fingerprint of the source bytes.
Use `generate-from-ir review.json document.pdf --output reviewed.pdf` to
apply saved choices. A changed document needs a fresh review. A policy
override recomputes the selection. The JSONL sidecar covers the selected
headings, independently of any retained old outline. Use `line_id` and
`parent_id` to distinguish repeated names.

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
never overwrites the original. `--dry-run` prevents execution even if
`--run-ocr` is present. On a mixed document, check the exact target pages
listed in `ocr_plan`. The temporary text layer is discarded.

## Preserve machine-readable output

Use `--color never` when parsing or capturing output. Prefer `--json` on
`generate` and `--format json|ir|jsonl` on `infer`. Do not post-process JSON or
JSONL with terminal formatting. The sidecar gives agents deterministic section
ranges, parent relationships, confidence, and source evidence without requiring
the full PDF context.
