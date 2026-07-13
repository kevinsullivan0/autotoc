# AGENTS.md

## Project overview

This repository is developing **AutoTOC**, a local, CPU-first tool for discovering document structure and adding useful nested bookmarks to PDFs that lack them.

The intended production result is a small Rust CLI. The Python research prototype remains the behavioral oracle; the correctness-first Rust implementation now matches the synthetic suite and established bounded real samples using a pinned dynamic PDFium 7763 backend, with Poppler retained as an optional oracle/fallback. It supports extraction, inference, policy, preview, sidecars, visual-region inspection, and safe bookmark writing.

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
- Eventually emit both PDF bookmarks and an agent-friendly JSONL sidecar.

## Current milestone

**Pre-1.0 validation on broader user-provided documents**

The Rust correctness, distribution, and bounded-performance gates are complete.
PDFium 7763 is the packaged default backend; Poppler remains an optional oracle
and fallback. The Python prototype remains a behavioral oracle.

The immediate work is to test additional short, representative page ranges,
classify disagreements instead of tuning blindly to publisher bookmarks, and fix
only failures supported by reproducible evidence. Keep the gates in `ROADMAP.md`
intact. Do not train a classical classifier until a diverse publisher-disjoint
corpus exists.

## Repository map

```text
AGENTS.md                       this onboarding guide
ROADMAP.md                      project status and implementation roadmap
Cargo.toml / Cargo.lock         correctness-first Rust CLI and pinned dependencies
src/                            Rust IR, validation, policy, preview, and CLI modules
prototype/
  autotoc_prototype.py          read-only structure inference prototype
  evaluate.py                   bookmark-ground-truth evaluator
  test_autotoc_prototype.py     inference unit tests
  test_evaluate.py              evaluator unit tests
  validate_ir.py                frozen-IR semantic validator
  review_ir.py                  preview and correction workflow
  README.md                     prototype usage
reference/
  autotoc                       original Bash/pdf.tocgen workflow
test_fixtures/
  manifest.json                 synthetic expected outlines
  build.sh                      reproducible fixture build
  *.tex                         fixture sources
  *.pdf                         short generated fixtures
test_pdfs/
  README.md                     real-PDF testing warning and context
  new/                          newer real-world samples
```

Temporary experiment output belongs under `tmp/pdfs/` and must not become part of the product interface.

## Important architectural decisions

### Preserve raw structure

Keep glyph/style runs, words, and visual lines until structure inference is complete. Do not irreversibly trust another parser's paragraph grouping.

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

Use a Python 3 environment with the PDF dependencies documented by the
prototype. The Codex desktop bundled runtime already provides them.

Useful bundled PDF commands include `pdfinfo` and `pdftoppm`.

OCRmyPDF is installed in the user's environment. Do not invoke it over large documents without first reporting the planned page scope and expected cost.

## Common commands

Set a convenient shell variable if desired:

```sh
PYTHON=python3
```

Run all tests:

```sh
$PYTHON -m unittest discover -s prototype -v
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

Current validated bounded samples include:

- iOlius, pages 1-20;
- McKenzie, pages 1-30;
- Nixon, pages 1-14;
- Schwichtenberg, pages 1-20;
- short synthetic fixtures of 2-10 pages.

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

Strong bounded results:

- iOlius pages 1-20, publisher policy: perfect on the current benchmark.
- McKenzie pages 1-30, publisher policy: perfect on the current benchmark.
- Nixon pages 1-14: strong Roman/alphabetic recovery and useful appendix structure.

Known weaknesses:

- inconsistent one-off heading styles have low recall;
- true XY-Cut-style page regions are not implemented;
- legal hierarchy is only partially modeled;
- printed TOC labels and titles are not fully composed/aligned;
- OCR mode recovers only part of the synthetic expected outline;
- unnumbered opening-page policy remains imperfect;
- table and list suppression is still heuristic.

See `ROADMAP.md` for the most current snapshot.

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

- Preserve user-provided PDFs and fixture artifacts.
- Do not edit or replace files under `test_pdfs/`.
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

## Rust porting rule

Do not port experimental logic simply because Rust is the intended production language. First prove behavior in the research prototype.

The Rust port begins only after the quality and schema gates in `ROADMAP.md` pass. When it begins, preserve the benchmark suite and intermediate representation so Python and Rust implementations can be compared directly.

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
