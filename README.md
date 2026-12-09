# AutoTOC

AutoTOC is a local, CPU-only command-line tool that infers a PDF's structure and writes nested bookmarks without modifying the source file. It is designed first for born-digital academic, book, and legal PDFs, with an optional bounded OCR path for scans.

The Rust implementation is usable but still pre-1.0. Detection is deterministic and inspectable; it does not download or call an LLM.

## Project status

AutoTOC is a personal tool shared in case it is useful to others. It is provided
as-is, on a best-effort basis, with no support, compatibility, release cadence,
or long-term maintenance commitment. Installation is from source; packaged
GitHub releases, Cargo publication, and Homebrew distribution are not planned.

## Requirements

- macOS on Apple Silicon or Intel.
- A Rust toolchain for the one-time source build.
- Poppler's `pdftohtml` is an optional comparison/fallback backend during development.
- OCRmyPDF only when `--ocr auto` or `--ocr force` is requested for a scan.

The installer downloads the checksum-verified PDFium library, builds AutoTOC,
and puts the executable and `libpdfium.dylib` beside one another. Install Poppler
only if you want the development `--backend poppler` fallback. OCRmyPDF remains
optional.

Extraction defaults to `--backend auto`: use the bundled PDFium library when available and fall back to Poppler only when installed. `--backend pdfium` and `--backend poppler` make parity tests explicit. `autotoc layout` reports PDFium page-image, vector-figure, table-rule, sidebar, form, and repeated-object regions.

For difficult OCR layers, `--visual-evidence` performs an optional low-resolution CPU render and measures ink density inside each text box relative to the document's body style. It is deliberately off by default because it adds rendering work.
### Platform support

- **macOS:** supported and tested on Intel; the installer also contains the
  verified Apple Silicon PDFium path.
- **Linux:** the Rust code already uses the platform `libpdfium.so` name and is
  expected to be portable. Linux users must provide their own PDFium shared
  library compatible with the pinned PDFium 7763 API. Native-library
  installation and end-to-end behavior have not been tested by this project,
  so this remains an experimental, self-supported path.
- **WSL:** follows the Linux path rather than the native Windows path. WSL 2 is
  expected to behave like Linux and can use the same manually supplied
  `libpdfium.so`, but is likewise experimental and untested.
- **Native Windows:** unsupported and untested.

The current source installer and documented installation procedure target
macOS only. Do not use the macOS installer from Linux or WSL.

### Experimental Linux and WSL installation

Technical users can build AutoTOC without a project-supplied Linux bundle:

1. Install a Rust toolchain.
2. Obtain a trusted `libpdfium.so` compatible with PDFium API 7763.
3. Build AutoTOC with `cargo build --locked --release`.
4. Either place `libpdfium.so` beside the `autotoc` executable or set its
   absolute path explicitly:

```sh
export AUTOTOC_PDFIUM_LIB="/absolute/path/to/libpdfium.so"
./target/release/autotoc inspect document.pdf
```

For a persistent installation, copy `autotoc` and `libpdfium.so` into the same
directory on `PATH`, such as `~/.local/bin`. AutoTOC also checks
`vendor/pdfium/lib/libpdfium.so` when run from a source checkout. Users are
responsible for verifying the provenance, checksum, architecture, and libc
compatibility of their Linux PDFium build.

## Install on macOS

Clone the repository and run:

```sh
./scripts/install_macos.sh
```

By default this installs `autotoc` and `libpdfium.dylib` into
`~/.local/bin`. A current optimized Intel macOS build is approximately 4 MB for
the AutoTOC binary plus 7 MB for PDFium, or about 11 MB installed. Exact sizes
vary by architecture, compiler, and PDFium build.

If that directory is not already in your shell path, the installer uses
`$SHELL` to print the appropriate startup file and command. For zsh, it
recommends adding this to `~/.zshrc`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Open a new terminal and verify the installation with `autotoc --version`.

## Build manually

Rust 1.85 or newer is required because the crate uses the Rust 2024 edition.

```sh
cargo build --locked --release
```

`--locked` requires Cargo to use the exact dependency versions recorded in
`Cargo.lock`; it fails instead of silently changing the dependency resolution.
The binary is written to `target/release/autotoc`. A manual installation must
also keep `vendor/pdfium/lib/libpdfium.dylib` beside the executable.

## Use

Generate bookmarks and save `paper_tagged.pdf` next to the source:

```sh
autotoc generate paper.pdf
```

Preview candidates without changing a PDF:

```sh
autotoc preview paper.pdf --pages 1-20
autotoc infer paper.pdf --pages 1-20 --format jsonl
```

`--pages` accepts single pages (`5`), ranges (`1-20`), open-ended ranges (`10-`), or `all`.

Choose an explicit output, add `hyperref`-style clickable links to an in-page printed Table of Contents, and emit a JSON summary plus agent-friendly JSONL sidecar:

```sh
autotoc generate book.pdf \
  --output book_tagged.pdf \
  --policy publisher \
  --toc-links \
  --sidecar book.outline.jsonl \
  --json
```

Inspect a read-only clickable TOC link plan before writing:

```sh
autotoc toc-links book.pdf --pages 1-30 --format summary
```

By default `--toc-links` uses `--toc-link-mode add-missing` (preserving existing link annotations on TOC pages and only adding missing ones) and `--toc-link-style hidden` (invisible clickable regions with click-invert highlight, like `hyperref[hidelinks]`). Pass `--toc-link-style box` or `--toc-link-style underline` for visible link markers, `--toc-link-mode replace` to replace overlapping TOC links, or `--dry-run` to preview the plan without writing files.

Existing bookmarks are never changed implicitly. Choose exactly one of `--preserve-existing`, `--merge-existing`, or `--replace-existing` when the source already has an outline. Combining `--preserve-existing --toc-links` keeps existing bookmarks untouched while adding clickable in-page TOC links.

Terminal-facing help, previews, warnings, errors, and save confirmations use
restrained colors when attached to a terminal. JSON, JSONL, pipes, and redirected
output remain plain. `NO_COLOR=1` disables automatic color; use
`--color auto|always|never` for an explicit choice.

### OCR

OCR is never launched unless `--run-ocr` is present. Without it, AutoTOC prints the exact bounded OCRmyPDF command and stops. OCR runs use one CPU worker, have a timeout, and are limited to 50 pages per invocation:

```sh
autotoc generate scan.pdf \
  --pages 1-25 \
  --ocr auto \
  --run-ocr \
  --ocr-timeout 300 \
  --ocr-max-temp-mib 2048
```

The OCR result is a temporary intermediate. AutoTOC deletes it and writes bookmarks into a new output PDF; the source is never overwritten.

Digital extraction defaults to a one-million-line memory guard. Adjust it with `--max-lines`. OCR uses one worker by default; `--ocr-jobs` permits an explicit value from 1 through 8 without changing digital extraction concurrency.

## Inspection and interchange

`autotoc inspect document.pdf --outline` reports encryption, existing outline count and entries, tagged-PDF structure tree presence, page count, and PDF page labels. Page labels are also included in JSONL sidecars while physical page numbers remain available for unambiguous navigation.

Commands compose over standard input and output using `-` and `--format`:

```sh
autotoc infer document.pdf --pages 1-20 --format ir \
  | autotoc validate -

autotoc infer document.pdf --pages 1-20 --format ir \
  | autotoc policy - --policy minimal
```

`infer` supports `--format json|ir|tree|jsonl`, `validate`/`preview`/`policy`/`sidecar`/`generate-from-ir` accept `-` for stdin IR JSON, and `sidecar --output -` writes JSONL to stdout.

`autotoc reading-order document.pdf --pages 1-10` emits the versioned
`autotoc-reading-order-v1` interchange report. It contains stable line IDs, one
complete primary sequence, and a complete row-major alternative when competing
XY-Cut partitions are similarly plausible.

The frozen `autotoc-ir-v1` format supports validation, policy changes, preview, sidecar generation, and bookmark writing without repeating extraction. See [`prototype/schema/README.md`](prototype/schema/README.md).

## Development gates

```sh
cargo fmt --all -- --check
cargo test --locked
python3 prototype/benchmark.py
python3 prototype/rust_inference_benchmark.py
python3 prototype/rust_parity.py
```

Synthetic benchmark inputs are small. Real-PDF benchmarks intentionally use bounded page ranges; do not run the complete `test_pdfs` directory casually.

Authoritative legal validation is described in
[`docs/legal-validation.md`](docs/legal-validation.md). The source PDFs are not
redistributed.

`prototype/broad_validation.py` runs the opt-in local validation corpus. Its PDF
directory is intentionally ignored so copyrighted test documents cannot be
published accidentally; absent files are reported and skipped.

The Python prototype and validation utilities are included in the repository
but are not runtime dependencies. They preserve the research history, behavioral
oracle, evaluators, and regression tooling used to develop the Rust CLI.

## How it works

[`docs/how-it-works.md`](docs/how-it-works.md) describes the complete backend:
PDFium/Poppler extraction, geometry-based reading order, document-wide heading
inference, policy selection, OCR handling, and safe outline writing.

## Agent skill template

[`contrib/skills/autotoc/SKILL.md`](contrib/skills/autotoc/SKILL.md) is an
optional, unbundled runbook for coding agents. Agents that support `SKILL.md`
skills can point at or copy the folder; other agents can use the file directly
as operating instructions. It covers safe installation, bounded inspection,
existing-outline choices, OCR authorization, generation, and verification. The
skill does not contain AutoTOC, PDFium, Python dependencies, or an installer.

## Licensing

AutoTOC source code is available under the [MIT license](LICENSE). When the
local packaging script is used, its output includes that license, PDFium's
license and bundled third-party notices, and license/notice files for every
linked Cargo crate.
`scripts/collect_rust_licenses.py` regenerates the target-specific Rust license
bundle and fails when a linked dependency has no discoverable notice file.

The historical [`reference/autotoc`](reference/autotoc) script is original
wrapper code retained for context. It invokes the separately installed
[`pdf.tocgen`](https://github.com/Krasjet/pdf.tocgen) command-line program but
does not contain, link, or distribute that program. `pdf.tocgen` is licensed
under GPL-3.0-or-later and is not a dependency of the Rust implementation or its
installer.

## Development acknowledgment

AutoTOC was developed by Kevin Sullivan with assistance from OpenAI GPT-5.6 Sol
for research, implementation, testing, verification, and documentation. Kevin
Sullivan set the project direction and selected its final design and licensing.

The remaining work and current evidence are tracked in [`ROADMAP.md`](ROADMAP.md).
