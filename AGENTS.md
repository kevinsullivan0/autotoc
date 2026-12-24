# AGENTS.md

## Project overview

This repository contains **AutoTOC**, a local, CPU-first tool for discovering document structure and adding useful nested bookmarks to PDFs that lack them.

The production implementation is the Rust 1.0.0 CLI. The Python research
prototype remains a behavioral oracle. The Rust implementation uses a pinned
dynamic PDFium 7763 backend, with Poppler retained as an optional oracle and
fallback. It supports extraction, inference, policy, preview, sidecars,
visual-region inspection, and safe bookmark writing.

Read [ROADMAP.md](ROADMAP.md) before making architectural changes. It contains the current milestone, completed work, benchmark snapshot, quality gates, and ordered next steps.

## Core product requirements

- Run locally and offline by default.
- Require no GPU, remote service, LLM, or large ML stack.
- Never overwrite the input PDF.
- Prefer high precision and explicit uncertainty over bookmark spam.
- Adapt to each document's typography and layout.
- Preserve source geometry and evidence for every inferred heading.
- Keep detection, hierarchy inference, and bookmark policy separate.
- Treat OCR documents as a distinct inference mode.
- Emit both PDF bookmarks and an optional agent-friendly JSONL sidecar.

## Current milestone

**1.0.0 · source-first release with maintenance driven by concrete needs**

See `CHANGELOG.md` for the release and `ROADMAP.md` for bounded evidence.
PDFium 7763 is the packaged default backend. Poppler remains an optional oracle
and fallback. The Python prototype remains a behavioral oracle.

There is no standing feature or maintenance commitment. For future changes,
start from a concrete failure, reproduce it on a bounded page range, classify
the disagreement instead of tuning blindly to publisher bookmarks, and add a
machine-generated regression fixture when practical. Keep the gates in
`ROADMAP.md` intact. Do not train a classical classifier until a diverse,
publisher-disjoint corpus exists.

## Repository map

```text
AGENTS.md                       this onboarding guide
ROADMAP.md                      project status and implementation roadmap
CHANGELOG.md                    release notes and user-visible changes
Cargo.toml / Cargo.lock         correctness-first Rust CLI and pinned dependencies
src/                            Rust IR, validation, policy, preview, and CLI modules
prototype/
  autotoc_prototype.py          read-only structure inference prototype
  evaluate.py                   bookmark-ground-truth evaluator
  test_autotoc_prototype.py     inference unit tests
  test_evaluate.py              evaluator unit tests
  validate_ir.py                frozen-IR semantic validator
  review_ir.py                  preview and correction workflow
  verify_release.py             end-to-end readback and schema checks
  local_samples.py              opt-in ranges from ignored validation.local.json
  README.md                     prototype usage
reference/
  autotoc                       original Bash/pdf.tocgen workflow
test_fixtures/
  manifest.json                 synthetic expected outlines
  build.sh                      reproducible fixture build
  *.tex                         fixture sources
  *.pdf                         short generated fixtures
test_pdfs/
  README.md                     local real-PDF testing warning and context
  **/*.pdf                      private/local samples; always ignored
```

Temporary experiment output belongs under `tmp/pdfs/`. Keep sample paths and
identifiers in ignored `validation.local.json`. Never add a private document
or its extracted text to a test, public example or release artifact.

## Important architectural decisions

### Preserve raw structure

Preserve source lines, coordinates and style evidence through inference. The
Python oracle can also record words and style runs. Rust currently emits
line-level IR. Do not rely on another parser's paragraph grouping.

The project tested EdgeParse and found that it can:

- misclassify headings;
- lose headings during paragraph reconstruction;
- promote equations and running headers;
- produce inconsistent Markdown and structured-JSON heading results.

EdgeParse may remain a source of ideas or optional evidence, but its final semantic output must not be the foundation.

### Separate three layers

Do not collapse these into one classifier:

1. **Detection:** what structural elements probably exist?
2. **Hierarchy:** how are those elements related?
3. **Policy:** which inferred elements should become bookmarks?

Available policies are:

- `minimal`: top-level body navigation;
- `publisher`: conventional structured bookmarks;
- `detailed`: all useful detected structure.

Every inference run retains `raw_candidates` so policy changes do not require PDF extraction to run again.

### Use document-global evidence

Independent line classification is insufficient. Useful evidence includes:

- robust body-style estimation;
- stable typography clusters;
- whitespace and geometry;
- numbering sequences;
- page templates;
- repeated page furniture;
- printed TOC agreement;
- headings followed by body content;
- global tree consistency.

Numbering and vocabulary are supporting evidence, not universal truth. Equations, footnotes, OCR errors, captions, and legal lists frequently resemble headings locally.

### Keep decisions inspectable

Candidates carry scores, evidence, and rejection reasons. Preserve this behavior. Do not replace it with an opaque boolean classifier.

## Prototype behavior already implemented

- Raw visual-line extraction with font and coordinates.
- PDF subset-font normalization.
- Floating-point font-size clustering.
- Robust body-style estimation.
- Recurring display-style learning.
- Emphasized-font recognition.
- Basic column-aware line reconstruction.
- Repeated header/footer suppression.
- Single- and multi-page printed TOC detection.
- Multiline heading joining.
- Conservative missing-space repair.
- Decimal, Roman, alphabetic, and appendix hierarchy repair.
- Limited table-header suppression.
- Column-major candidate ordering.
- Reversible navigation policies.
- Embedded-bookmark evaluation.
- Precision, recall, F1, page, and hierarchy metrics.
- Root-offset-invariant hierarchy evaluation.

Review existing code and tests before reimplementing any of these.

## Development environment

Use a Python 3.12 environment with the test dependencies documented by the
prototype. The production CLI runs independently of Python.

Useful bundled PDF commands include `pdfinfo` and `pdftoppm`.

OCRmyPDF is installed in the user's environment. Do not invoke it over large documents without first reporting the planned page scope and expected cost.

## Common commands

Set a convenient shell variable if desired:

```sh
PYTHON=python3
```

Run the portable checks with a Rust 1.88+ toolchain, PDFium or Poppler, and
Python 3.12 with `prototype/requirements-test.txt` installed.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
$PYTHON -m unittest discover -s prototype -v
$PYTHON prototype/benchmark.py
$PYTHON prototype/rust_parity.py
$PYTHON prototype/rust_inference_benchmark.py
$PYTHON prototype/verify_release.py
```

Run a bounded inference sample:

```sh
$PYTHON prototype/autotoc_prototype.py \
  "test.pdf" \
  --pages 1-10 \
  --policy publisher \
  --pretty
```

Evaluate a JSON result against embedded bookmarks:

```sh
$PYTHON prototype/evaluate.py prediction.json --policy publisher --pretty
```

Inspect basic PDF properties without reading document contents:

```sh
pdfinfo "document.pdf"
```

Rebuild the synthetic suite only when fixture sources change:

```sh
./test_fixtures/build.sh
```

The fixture build may invoke LaTeX, PDF rendering, and OCR. Announce this before running it.

## Testing discipline

### Never process the large corpus indiscriminately

Several PDFs under `test_pdfs/` contain hundreds of pages. Do not run the prototype, EdgeParse, OCR, rendering, or text extraction across all of them automatically.

Start with:

- one document;
- a small page range, generally 5-20 pages;
- pages with embedded bookmark ground truth where possible;
- one isolated failure dimension at a time.

Tell the user before a potentially CPU-heavy operation. Compilation, OCR, rendering, and full-book parsing can spin up the laptop fans.

The earlier EdgeParse installation compiled roughly 200 Rust dependencies and was noticeably expensive. Do not repeat it unnecessarily.

### Prefer bounded real-world samples

Real-world samples may exist locally under `test_pdfs/`, but they are not part
of the repository and an agent must not assume any particular document is
available. Use one locally available document at a time and keep extraction to
a short, relevant page range. The committed synthetic fixtures are the portable
regression baseline.

Use embedded bookmarks as imperfect ground truth. A publisher may omit useful title, abstract, or appendix nodes, so classify benchmark disagreements as:

- genuine detection error;
- hierarchy error;
- page error;
- policy disagreement;
- publisher omission.

Do not tune solely to maximize agreement with one publisher's outline.

### Synthetic fixtures

`test_fixtures/manifest.json` is the authoritative expected structure for synthetic fixtures.

The suite covers:

- unnumbered headings;
- two-column and spanning headings;
- inconsistent typography;
- legal nested numbering;
- a multi-page printed TOC;
- an OCR raster/text-layer document.

Synthetic fixtures are valuable for regression testing but must not be treated as evidence of general real-world accuracy.

### Regression expectations

After a meaningful inference change:

1. run all unit tests;
2. run the affected synthetic fixture;
3. run at least one strong real-world bounded sample;
4. compare precision and recall before and after;
5. inspect new misses and extras rather than reporting only aggregate F1;
6. update `ROADMAP.md` when a checklist item is genuinely completed.

Never hide a regression by changing the evaluator threshold without documented evidence.

## Current benchmark interpretation

The committed synthetic suite is the reproducible baseline. Bounded local
tests on uncommitted academic, book, OCR, and legal documents informed the
implementation, but their names, contents, and availability are not part of
the project contract. Do not encode local benchmark names in tests or agent
instructions.

Known limitations remain document-dependent: unusual one-off typography,
complex reading order, incomplete or noisy OCR, ambiguous legal nesting,
printed-TOC mismatches, and table/list lookalikes can reduce accuracy. See
`ROADMAP.md` for the current benchmark snapshot and optional future work.

## Coding expectations

- Keep the prototype read-only with respect to source PDFs.
- Prefer small pure functions for inference stages.
- Add regression tests for every discovered parsing trap.
- Use dataclasses or explicit typed structures rather than loose dictionaries internally.
- Keep policy filters reversible.
- Avoid embedding publisher-specific titles or vocabulary in general rules.
- Prefer robust, relative measurements over absolute point thresholds.
- Explain new scoring features in candidate reasons.
- Preserve deterministic output.
- Keep expensive work opt-in and bounded.
- Do not add a large dependency without demonstrating why simpler methods fail.

## File-editing and repository hygiene

- Preserve user-provided PDFs and generated fixture artifacts.
- Treat everything under `test_pdfs/` except its documentation as private,
  local-only test data. Do not edit, move, rename, or delete it.
- Never stage or commit PDFs, page images, OCR output, or extracted content from
  `test_pdfs/`, including files under `test_pdfs/new/`. The ignore rules are a
  safeguard, not permission to force-add files.
- The only PDFs intended for version control are short, machine-generated
  fixtures under `test_fixtures/`, produced from committed fixture sources.
- Before committing, run `git status --short` and `git ls-files '*.pdf'`; every
  listed PDF must be a generated `test_fixtures/` artifact. Never use
  `git add -f` to bypass this policy.
- Generated experiment output belongs under `tmp/`.
- Do not commit caches, rendered page images, or transient benchmark JSON unless the roadmap explicitly adopts them as baseline artifacts.
- Do not remove the original Bash implementation; it is historical and behavioral reference material.
- Keep fixture sources and `manifest.json` synchronized.

### Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/) for repository
history. Choose the narrowest accurate type and write the subject in the
imperative mood, for example:

```text
docs: record optional future work
fix: suppress repeated legal headers
feat: read tagged PDF headings
test: add malformed page-label regression
```

Use `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, or `chore`
as appropriate. Add a scope only when it makes the subject clearer. Mark a
breaking change with `!` and explain it in the commit body. Keep unrelated
changes in separate commits when practical.

## When to consider machine learning

Do not add ML merely because a heuristic case is difficult.

The planned order is:

1. robust geometry and whitespace;
2. page regions and reading order;
3. document grammar;
4. printed TOC supervision;
5. global hierarchy optimization;
6. optional active learning;
7. only then evaluate a tiny classical re-ranker.

Any eventual model must be:

- optional;
- CPU-friendly;
- small;
- locally executable;
- benchmarked on held-out publishers;
- one evidence channel rather than the final authority.

## Rust and prototype rule

Rust is the production implementation. For uncertain inference changes, first
prove the behavior cheaply in the Python prototype when that will reduce risk,
then port the validated behavior to Rust. Keep the benchmark suite and frozen
intermediate representation compatible so the two implementations can be
compared directly. Do not leave a user-facing feature implemented only in the
prototype.

## Definition of done for a task

A task is complete only when:

- the implementation is present;
- relevant tests pass;
- bounded benchmark impact is known;
- misses and extras have been inspected;
- no source PDF was modified;
- expensive temporary output is contained under `tmp/`;
- the roadmap status is updated when appropriate;
- the user receives a concise result and any remaining limitations.
