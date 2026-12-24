# AutoTOC

AutoTOC turns PDF headings into nested bookmarks. It can also make a printed
table of contents clickable and export a JSONL record for each section.
It runs locally on the CPU, needs no account or model, and always writes to a
new file.

```sh
autotoc preview book.pdf --pages 1-20
autotoc generate book.pdf
```

The second command analyzes the whole document and saves `book_tagged.pdf`
beside it. A leading `?` flags a low-confidence heading. `[check level]` marks a
plausible heading with more than one possible parent.
If the source already has bookmarks, choose how to handle them before writing.

## Install on macOS

From the source checkout, use Rust 1.88 or newer.

```sh
./scripts/install_macos.sh
autotoc --version
```

The installer verifies the SHA-256 of the pinned PDFium 7763 archive, builds
with `Cargo.lock` and puts `autotoc` and `libpdfium.dylib` together in
`~/.local/bin`. The first build can download dependencies. Later runs reuse
the cached archive after checking it. Set `AUTOTOC_INSTALL_DIR` to choose
another destination. The installer prints a PATH suggestion when needed and
leaves shell configuration alone.

To try the CLI without installing it, run the following from the checkout.

```sh
./scripts/bootstrap_pdfium_macos.sh
cargo build --locked --release
./target/release/autotoc preview test_fixtures/printed_toc.pdf
```

The installer recognizes Intel and Apple Silicon. The 1.0.0 local release
checks ran on Intel macOS. Linux and WSL are experimental. On those systems
build with `cargo build --locked --release` and supply a trusted, compatible
`libpdfium.so` beside the executable or set `AUTOTOC_PDFIUM_LIB` to its
absolute path. Poppler's `pdftohtml` also works as a text backend. Native
Windows is unsupported.

## Choose what to write

```sh
autotoc inspect book.pdf --outline
autotoc generate book.pdf --toc-links --include-contents --dry-run
autotoc generate book.pdf --toc-links --include-contents \
  --output book_linked.pdf --sidecar book.jsonl --json
```

`inspect` reports the page count, page labels, outline, encryption status,
signature indicators and presence of a PDF structure tree. `--dry-run` writes
no files and never launches OCR. `--json` gives a summary with planned and
written counts, low-confidence headings, uncertain levels, page-only targets
and link results.

For a PDF with an existing outline, add exactly one of these flags to both
the dry run and the write command.

| Flag | Effect on the copy |
| --- | --- |
| `--preserve-existing` | Keep the outline. Combine with `--toc-links` for clickable contents only. |
| `--merge-existing` | Retain original entries, actions and styles. Add missing headings in reading order where possible. |
| `--replace-existing` | Use the inferred outline. AutoTOC refuses an empty replacement. |

AutoTOC refuses to overwrite any PDF or sidecar. It stages each file in its
destination directory and uses a hard link to publish it without a race.
Choose a directory on a filesystem that supports hard links. A rewrite is
blocked for encrypted PDFs and detected signatures. Use an unsigned,
unencrypted copy when you need new navigation.

### Pages and depth

Use one-based physical PDF pages, such as `--pages 5`, `--pages 1-20`,
`--pages 10-` or `--pages all`. An end beyond the last page is clipped. A
range limits analysis and the new bookmarks. The output still contains the
whole PDF. `generate` and `toc-links` default to all pages, `preview` to
pages 1–20 and `infer`, `extract`, `reading-order` and `layout` to pages 1–10.

- `--policy publisher` is the PDF default. It favors conventional body headings.
- `--policy minimal` keeps top-level navigation.
- `--policy detailed` also includes front matter and finer detail.
- `--policy custom` allows fine-grained choices. Use `--max-depth 2`,
  `--include-title`, `--include-abstract`, `--include-contents` or
  `--exclude-references` to adjust selection. Depth starts at the first
  visible level, including in excerpts.

### Clickable contents

```sh
autotoc toc-links book.pdf --pages 1-30 --format summary
autotoc toc-links book.pdf --pages all --format json
```

A short preview can miss evidence on later pages. Check the full plan before
linking an abridged book. AutoTOC compares printed entries with page labels,
repeated page numbers and body headings. It leaves uncertain rows unresolved
when sections are missing or numbering restarts. A wrapped title can have
several clickable rectangles leading to the same destination.

`--toc-links` adds missing links and keeps existing ones. Use
`--toc-link-mode replace` to replace overlapping links for resolved entries.
The default style is `hidden`. Choose `--toc-link-style box` or
`--toc-link-style underline` for a visible marker. `--include-contents`
controls the bookmark for the contents page itself.

### Scans and mixed PDFs

Preview the OCR work first. OCRmyPDF is optional and required only for execution.

```sh
autotoc generate scan.pdf --pages 1-10 --ocr auto --dry-run --json
```

If the plan looks right, authorize that scope explicitly.

```sh
autotoc generate scan.pdf --pages 1-10 --ocr auto --run-ocr \
  --ocr-jobs 1 --ocr-timeout 300 --ocr-max-temp-mib 2048
```

In mixed ranges, `auto` targets textless pages with image resources. For an
entirely textless range it plans the full range. `force` requests OCR for
every selected page. A run allows at most 50 target pages and defaults to
one worker. The size limit applies to the temporary OCR output PDF. AutoTOC
uses that file as evidence, removes it and writes navigation into a copy of
the original. The copy does not gain a searchable text layer.

## Review and reuse

For a quick outline in a pipeline, use `infer --format tree` or
`infer --format jsonl`. Each JSONL line includes a title, level, physical
page, optional page label, vertical position, parent, inclusive end page,
confidence and evidence. The line and parent IDs distinguish repeated names.
A heading can have high detection confidence and an uncertain hierarchy.
Page-only targets have a null `y`. The sidecar describes the selected
inference, including when a merge or preservation keeps other bookmarks.

For a review that can be reapplied without extraction, save the
[versioned IR](prototype/schema/README.md) at a fresh path.

```sh
autotoc infer paper.pdf --pages all --format ir > paper.ir.json
autotoc validate paper.ir.json
autotoc preview paper.ir.json
autotoc policy paper.ir.json --policy minimal
autotoc generate-from-ir paper.ir.json paper.pdf --output paper_reviewed.pdf
```

New IR files carry a SHA-256 fingerprint. An unchanged copy can move. If its
bytes change, run inference again. Older IR files use the original path.
`preview`, `sidecar` and `generate-from-ir` honor the saved selection unless
you supply a policy override. The [review utility](prototype/README.md)
can apply manual corrections. IR and JSONL can contain private text and paths.

`infer --format json` returns raw detections. Add `--apply-policy` to see the
selected candidates. Use `-` to feed IR on stdin or to stream a sidecar on
stdout. A JSON summary and a JSONL sidecar need different destinations.

```sh
autotoc infer paper.pdf --pages 1-20 --format ir | autotoc validate -
autotoc sidecar paper.ir.json --output -
```

## Diagnose a difficult PDF

`--backend auto` tries PDFium first and can fall back to Poppler. Choose
`--backend pdfium` or `--backend poppler` to compare them. The default
`--max-lines` guard is one million lines. `--visual-evidence` adds a
low-resolution PDFium render for ink density at extra CPU cost.

`extract` shows visual lines, `layout` reports PDFium page objects and
regions, and `reading-order` gives a primary line sequence and an alternative
when the layout is ambiguous. Unusual reading order, noisy OCR, image-only
headings and tables that resemble section lists still merit review.
See [how it works](docs/how-it-works.md). Set `NO_COLOR=1` or `--color never`
to disable terminal color. JSON and JSONL are always plain.

## Check the build

Start with the PDFium bootstrap above or install Poppler. From a Python 3.12
virtual environment, run the following commands in the checkout.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -m pip install -r prototype/requirements-test.txt
python3 -m unittest discover -s prototype
python3 prototype/benchmark.py
python3 prototype/rust_parity.py
python3 prototype/rust_inference_benchmark.py
python3 prototype/verify_release.py
```

The installed CLI has no Python dependency. The release checks reopen
generated PDFs with an independent reader and check bookmark order, hierarchy, destinations,
sidecars, review edits and clickable contents. They use generated inputs
and never run real OCR. See the [local benchmark guide](prototype/README.md)
and [bounded legal checks](docs/legal-validation.md) for optional samples.

On macOS, `./scripts/release_local.sh` assembles a host-specific directory
under `dist/` with PDFium, notices and `SHA256SUMS`. Verify it from inside
the directory with `shasum -a 256 -c SHA256SUMS`. An identical package is
reused. Set `AUTOTOC_DIST_DIR` for a separate build.

AutoTOC is a personal, source-first project provided as-is on a best-effort
basis. There is no scheduled release, support or compatibility commitment.
The build and CI scripts do not publish artifacts.

## Agent skill template

[`contrib/skills/autotoc/SKILL.md`](contrib/skills/autotoc/SKILL.md) is an
optional, unbundled runbook for coding agents. Agents that support `SKILL.md`
skills can point at or copy the folder. Other agents can use the file directly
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

Codex assisted with 1.0.0 development and verification. Gemini 4 Neon helped
explore optimization strategies on synthetic cases.

The evidence and remaining limitations are tracked in [`ROADMAP.md`](ROADMAP.md).
