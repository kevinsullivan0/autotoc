# AutoTOC Roadmap

## AutoTOC 1.0.0 · 2026-12-23

The local Rust CLI discovers structure, writes nested bookmarks, links a
printed contents list and exports section records. Development remains
source-first. The [changelog](CHANGELOG.md) describes the user-facing
changes. The [validation guide](prototype/README.md) explains how to
repeat the portable checks and supply bounded local samples.

### Release evidence

| Check | Observed result |
| --- | --- |
| Generated documents | 45 of 45 ordered publisher headings on six fixtures with each backend. Independent readback checked titles, pages and hierarchy. |
| Additional generated layouts | 12 small bold headings recovered, zero numbered instructions promoted. A three-column abridged book yielded 24 verified bookmarks and links with three missing-page entries left unresolved. |
| OCR | One authorized four-page synthetic scan recovered the six expected headings. A mixed-document dry run targeted the three scans and skipped the digital page and blank divider. |
| Two bounded papers | All 43 publisher headings matched across the 20- and 30-page samples. Order and complete normalized titles were checked separately. |
| Two 20-page textbook excerpts | The old release returned 75 headings for five expected sections. The new release kept the five without the exercises, equations and other extras. |
| Abridged manual | 327 printed rows, four discontinuous page ranges, 246 verified destinations and 81 unresolved entries. The old build resolved 101 rows, including 41 wrong destinations. Reapplying the new navigation produced identical bytes. |
| Public legal examples | All 20 expected rule numbers covered across two excerpts. No default headings in a six-page opinion with a repeated stamp. |

These are small, selected examples. The independent readback tests verify
that the writer implements the plan. They cannot establish that every
heading or sidebar level is editorially correct. In particular, unnumbered
image-only pages may have no detected bookmark. In a separate mathematical
excerpt the strict title matcher accepted eight of nine entries. The ninth
was on the right page with a punctuation difference. The evaluator and
thresholds remain unchanged.

### Bounded performance

Intel macOS, release builds with PDFium 7763. Each binary had one warmup,
then 13 measured `infer` runs or five measured `toc-links` runs with
alternating order. Times include process startup. Peak resident memory is
from `wait4`. Each pair used the same input, command and measurement method.

| Command and range | 0.1.0 median | 1.0.0 median | 0.1.0 peak RSS median | 1.0.0 peak RSS median |
| --- | ---: | ---: | ---: | ---: |
| Infer on the synthetic contents fixture | 34.5 ms | 31.3 ms | 7.67 MiB | 7.56 MiB |
| Infer on a paper, pages 1–30 | 364.1 ms | 220.4 ms | 16.75 MiB | 14.41 MiB |
| Plan links in the abridged manual, all 221 pages | 3.97 s | 1.99 s | 310.76 MiB | 147.36 MiB |

The full link plan emits JSON and writes no PDF. Generation uses more
memory because it must retain the complete document. A 131-page generated
fixture checks text, ink measurements and the line limit across cache resets.

The indexed PDFium path also matched a per-object reference on 29,719
visual lines across generated and local samples. Keep ambiguous cases on
the original extraction path. The historical process-sampling baselines
remain available separately.

## Earlier finishing checklist

1. [x] Compose multiline cover titles and same-baseline OCR heading fragments across region boundaries.
2. [x] Validate bounded ranges from 2–3 authoritative public legal/judicial PDFs obtained outside the private Zotero library.
3. [x] Run end-to-end bookmark generation on representative document copies and verify outlines independently.
4. [x] Make broad validation policy-aware so deliberate title, Contents, Abstract, and References omissions are not ordinary recall failures.
5. [x] Complete a minimal source-only GitHub readiness audit: licensing, ignored private PDFs, reproducible build/test instructions, and an explicit low-maintenance status; do not publish or push.

Results: three representative generated PDFs achieved perfect independent
title/page/hierarchy agreement with their JSONL sidecars; source hashes were
unchanged. Legal validation recovers all expected bounded Federal Rules markers
and emits no false navigation headings for the sampled Supreme Court opinion.
Source-only distribution and `Kevin Sullivan` copyright-holder wording are now
confirmed; no package channel or release cadence is planned.

## Status dashboard

- [x] Preserve the original PDF and keep detection read-only during research.
- [x] Establish a raw visual-line extraction prototype.
- [x] Add document-local typography clustering.
- [x] Add heading candidate scoring with explicit evidence.
- [x] Detect repeated page furniture.
- [x] Detect single-page and multi-page printed TOC regions.
- [x] Add multiline heading joining and conservative missing-space repair.
- [x] Add decimal, Roman, alphabetic, and appendix hierarchy repair.
- [x] Add `minimal`, `publisher`, and `detailed` policies.
- [x] Add bookmark-ground-truth evaluation.
- [x] Create a synthetic benchmark suite.
- [x] Validate the approach on bounded real-world samples.
- [x] Add whitespace and change-point candidate generation.
- [x] Replace midpoint column handling with geometric page regions.
- [x] Add a dedicated legal hierarchy grammar.
- [x] Add printed-TOC entry composition and body alignment.
- [x] Add an OCR-specific geometry mode.
- [x] Calibrate confidence and interactive review on inconsistent and OCR fixtures.
- [x] Freeze the `autotoc-ir-v1` intermediate representation and semantic validator.
- [x] Port proven components to Rust.
- [x] Add safe PDF bookmark injection.
- [x] Produce a self-contained macOS application bundle with the executable, pinned dynamic PDFium library, licenses, and checksums; retain Poppler only as an optional oracle/fallback.

## Product principles

- CPU-only and offline by default.
- Never require an LLM or large ML stack.
- Preserve the original PDF and write a new output.
- Prefer high precision over silently creating junk bookmarks.
- Adapt to each document rather than assuming universal fonts or vocabulary.
- Treat bookmarks as one output of a reusable document-structure model.
- Retain coordinates, evidence, and confidence for agent navigation.
- Keep detection decisions inspectable.
- Support digital PDFs first and OCR PDFs through a separate operating mode.

## Target architecture

```text
PDF inspection
    ↓
Extraction backend
    ↓
Raw glyphs, words, lines, and geometry
    ↓
Page and layout model
    ↓
Heading candidate generation
    ↓
Document-level style and grammar inference
    ↓
Global hierarchy optimization
    ↓
Policy selection
    ↓
Preview and optional review
    ↓
PDF bookmarks and JSONL sidecar
```

The system must preserve glyphs, words, and visual lines until structure inference is complete. It must not inherit another parser's irreversible paragraph grouping.

## Milestone 1 - Research foundation

Status: **Complete**

- [x] Inspect the original Bash and `pdf.tocgen` workflow.
- [x] Research EdgeParse and comparable CPU-first document parsers.
- [x] Install and test EdgeParse on bounded PDF samples.
- [x] Confirm that EdgeParse heading output is not reliable enough as the primary detector.
- [x] Demonstrate that raw-line extraction can recover headings lost during paragraph reconstruction.
- [x] Establish a read-only Python prototype.
- [x] Add regression tests.
- [x] Keep extraction runs bounded to selected pages during development.

## Milestone 2 - Layout and grammar

Status: **Complete**

Success criterion: improve the inconsistent-typography, legal, two-column, printed-TOC, and OCR fixtures without regressing either established paper result.

### 2.1 Internal representation

- [x] Represent visual lines with page, position, size, font, and source text.
- [x] Preserve scoring evidence and rejection reasons.
- [x] Add glyph/style-run objects.
- [x] Add explicit word objects and source links.
- [x] Add multiline block objects referencing their constituent lines.
- [x] Add page-region and column identifiers.
- [x] Add OCR confidence and extraction-mode fields.
- [x] Add candidate-role probabilities or scores.
- [x] Define a versioned candidate-focused intermediate JSON schema (`autotoc-ir-v1`).

### 2.2 Benchmark infrastructure

- [x] Compare predictions with embedded PDF bookmarks.
- [x] Normalize numbering and minor title variations during comparison.
- [x] Measure precision, recall, F1, exact-page accuracy, and hierarchy accuracy.
- [x] Allow hierarchy scoring to account for a document-wide root offset.
- [x] Preserve raw candidates so policies can be evaluated without re-extraction.
- [x] Create synthetic fixtures for unnumbered, two-column, inconsistent, legal, printed-TOC, and OCR documents.
- [x] Evaluate directly against the synthetic manifest, including the OCR fixture.
- [x] Add aggregate benchmark reporting.
- [x] Record runtime and peak memory.
- [x] Store approved baseline results in version control.
- [x] Fail the benchmark check when a per-fixture metric drops materially.

### 2.3 Whitespace and change-point candidates

- [x] Measure vertical-gap distributions per column.
- [x] Detect transitions in font family, size, weight, indentation, and line width.
- [x] Detect short display lines followed by body-text resumption.
- [x] Use medians and median absolute deviation instead of fixed global thresholds.
- [x] Generate candidates that do not rely on repeated typography.
- [x] Test against the inconsistent-typography fixture.
- [x] Confirm that equations and captions remain suppressed on bounded real samples.

### 2.4 Page regions and reading order

- [x] Implement a preliminary midpoint-aware two-column split.
- [x] Add column-major final candidate ordering.
- [x] Detect persistent vertical whitespace corridors.
- [x] Build recursive XY-Cut-style page regions from whitespace corridors.
- [x] Distinguish full-width headings from column-local headings.
- [x] Detect initial sidebar, PDFium image/vector figure, form, and aligned-rule table regions separately.
- [x] Detect and retain ambiguity evidence when competing reading orders are similarly plausible.
- [x] Preserve complete alternate reading-order sequences in the versioned `autotoc-reading-order-v1` interchange report.
- [x] Eliminate the remaining two-column fixture miss.

### 2.5 Page templates and furniture

- [x] Detect basic repeated top- and bottom-page text.
- [x] Cluster left-page, right-page, chapter-opening, and ordinary-body templates.
- [x] Compare normalized text, geometry, and style across pages.
- [x] Suppress alternating running headers.
- [x] Suppress repeated page-edge court/journal furniture and numeric page marks.
- [x] Detect repeated smaller image/form objects at stable arbitrary page coordinates; exclude full-page scan images.
- [x] Distinguish page-edge furniture from repeated body structure by geometry and recurrence.

### 2.6 Printed TOC processing

- [x] Detect a prominent `Contents` title.
- [x] Extend a TOC classification across a bounded front-matter page run.
- [x] Exclude printed TOC entries from body bookmarks.
- [x] Compose chapter labels and titles that use different styles or lines.
- [x] Infer initial TOC hierarchy from numbering and typography.
- [x] Extract PDF page-label number trees, including Roman-numbered front matter.
- [x] Align TOC entries with body candidates using ordered sequence matching.
- [x] Learn conservative physical-to-printed page offsets from matched TOC/body entries.
- [x] Retain one optional bookmark to the printed TOC itself through `--include-contents`.
- [x] Eliminate the synthetic printed-TOC false positives and misses.

### 2.7 Document grammar inference

- [x] Parse decimal section depth such as `2.1.3`.
- [x] Distinguish common Roman and alphabetic sequences contextually.
- [x] Attach local decimal children beneath appendices.
- [x] Infer the document's active numbering grammar rather than applying one universal grammar.
- [x] Support academic decimal grammar.
- [x] Support Roman/alpha academic grammar.
- [x] Support `Part → Chapter → Section` book grammar.
- [x] Support `Appendix A → A.1` grammar.
- [x] Support legal `ARTICLE → section → (a) → (i)` grammar.
- [x] Handle contextual Part/Chapter/decimal and Appendix/alphanumeric sequence resets without changing academic decimal depth.
- [x] Reach at least 95% hierarchy accuracy on the legal fixture.

### 2.8 Global hierarchy optimization

- [x] Apply preliminary style propagation and contextual hierarchy repair.
- [x] Generate multiple plausible hierarchy interpretations.
- [x] Reward stable styles, numbering, TOC agreement, and headings followed by body content.
- [x] Penalize hierarchy jumps, equations, captions, tables, furniture, and isolated numbering.
- [x] Implement deterministic beam search for the best document tree.
- [x] Add counterfactual repair for missing members of strong sequences.
- [x] Emit uncertainty when multiple trees remain plausible.

## Milestone 3 - Explicit navigation policy

Status: **Complete for the current bounded suite**

### Available policies

- [x] `minimal`: top-level body navigation.
- [x] `publisher`: conventional structured bookmarks.
- [x] `detailed`: all useful detected structure.
- [x] `custom`: configurable depth and content classes.

### Planned policy controls

- [x] `--max-depth N`
- [x] `--include-title`
- [x] `--include-abstract`
- [x] `--include-contents`
- [x] Reference inclusion/exclusion control (`--exclude-references`)
- [x] Appendix-detail inclusion/exclusion control (`--exclude-appendix-details`)
- [x] Unnumbered-heading inclusion/exclusion control (`--exclude-unnumbered`)
- [x] Per-document policy report explaining inclusions and omissions.

Detection, hierarchy inference, and policy selection must remain independent. Policy changes must never require PDF extraction to run again.

## Milestone 4 - OCR mode

Status: **Initial CPU-only implementation complete**

### 4.1 Input classification

- [x] Estimate selectable-text density per page.
- [x] Estimate page-image coverage.
- [x] Detect low-quality or corrupted text-layer signals.
- [x] Classify pages as digital, OCR-layer, image-only, or mixed.
- [x] Preserve page-level routing modes for mixed PDFs.

### 4.2 OCRmyPDF integration

- [x] Confirm that OCRmyPDF is available in the development environment.
- [x] Create a synthetic OCR fixture with a searchable text layer.
- [x] Add `--ocr auto`, `--ocr never`, and `--ocr force` planning modes.
- [x] Show the OCR command and estimated scope before expensive processing.
- [x] Write OCR output to a new temporary intermediate and clean it automatically.
- [x] Enforce time, page-count, and owned-intermediate storage limits.
- [x] Never overwrite the original PDF.

### 4.3 Scan-specific inference

- [x] Use OCR word-box height rather than artificial OCR font style metadata.
- [x] Use whitespace-corridor projections and PDFium page-object connected geometry.
- [x] Use alignment and indentation more heavily.
- [x] Add optional CPU-only rendered ink-density evidence relative to the document's body style (`--visual-evidence`).
- [x] Use matched printed-TOC entries and numbering as stronger confidence supervision.
- [x] Calibrate lower confidence for OCR-derived candidates.
- [x] Recover all expected headings in the synthetic OCR fixture.

## Milestone 5 - Optional lightweight learning

Status: **Active review complete; classical re-ranker intentionally deferred and not a release gate**

### 5.1 Active learning

- [x] Present only uncertain candidates for interactive review.
- [x] Accept heading/not-heading and hierarchy labels.
- [x] Propagate explicit review labels through matching style/role and optional geometry neighborhoods.
- [x] Measure review decisions per document on bounded difficult fixtures.
- [x] Test active review on inconsistent and OCR documents.

### 5.2 Classical re-ranker

- [x] Decide not to train on the current small, publisher-correlated corpus: it cannot support a credible leakage-safe evaluation.
- [x] Define the future admission gate: a sufficiently diverse labeled corpus with publisher-disjoint train and evaluation documents.
- [x] Define the future comparison set: a small gradient-boosted tree, random forest, and SVM using only interpretable geometric and structural features.
- [x] Require any future model to remain optional, small, and only one evidence channel beneath global constraints.
- [x] Ship no model unless it improves leakage-safe held-out documents materially; no model is currently shipped.

This experiment remains future research, not unfinished production work. Training a
classifier now would produce an apparently precise benchmark dominated by fixture
and publisher leakage. Reopen it only after the admission gate above is satisfied.

## Milestone 6 - Confidence and review

Status: **Complete**

- [x] Calibrate initial high, medium, and low confidence tiers.
- [x] Report component evidence for every accepted candidate.
- [x] Report rejection reasons for suspicious near-threshold candidates.
- [x] Add a compact tree preview.
- [x] Add non-interactive JSON review output.
- [x] Add an optional interactive review mode.
- [x] Allow corrections without re-extracting the PDF.
- [x] Save reusable document-specific decisions where appropriate.

Example preview:

```text
1 Introduction                         p. 2   high
  1.1 Background                      p. 3   high
  1.2 Prior work                      p. 5   medium
? Figure 3: Prior work comparison      p. 8   rejected: caption
```

## Milestone 7 - Rust implementation

**Complete for the 1.0.0 scope**

### Porting gate

Do not begin the production Rust port until:

- [x] Publisher-policy precision is at least 95% on born-digital fixtures.
- [x] Publisher-policy recall is at least 90%.
- [x] Exact-page accuracy is at least 99%.
- [x] Hierarchy accuracy is at least 95%.
- [x] No tested document produces catastrophic bookmark spam.
- [x] Printed TOCs and running headers are reliably excluded on the bounded suite.
- [x] Important failures include understandable reasons.
- [x] The intermediate representation is versioned and stable.

### Original module plan

```text
inspect
extract
layout
styles
page_templates
toc_pages
numbering
candidates
hierarchy
policy
review
outline_writer
sidecar
benchmark
```

### Candidate dependencies

- [x] Adopt pinned dynamic PDFium behind an extraction interface and validate its macOS packaging.
- [x] Evaluate and adopt minimal-feature `lopdf` for PDF objects, inspection, and outline writing.
- [x] Use `serde` for JSON and JSONL.
- [x] Use `clap` for the CLI.
- [x] Keep clustering and robust-statistics dependencies small (implemented in-tree).
- [x] Treat OCRmyPDF as an optional, explicitly authorized subprocess integration.
- [x] Avoid depending on EdgeParse's final semantic output.

### 7.1 Correctness-first Rust bring-up

- [x] Port the first proven modules and compare policy/preview output with Python.
- [x] Preserve deterministic IR parsing, validation, policy, and preview behavior before optimization.
- [x] Reach fixture and established bounded-real benchmark parity with the Python prototype.
- [x] Complete safe output handling and an end-to-end correctness path before performance tuning.

### 7.2 Performance and resource optimization

Status: **Complete for the current bounded performance suite; correctness gates remain authoritative**

- [x] Establish reproducible bounded performance baselines (`prototype/baseline.rust.performance.json`).
- [x] Profile before optimizing; retain benchmark evidence for every material change.
- [x] Stream Poppler XML extraction instead of retaining the whole extraction output.
- [x] Bound extraction growth with streaming input and a configurable hard line-count guard.
- [x] Remove full-line cloning from recursive layout ordering; retain owned candidates only at output boundaries.
- [x] Evaluate arenas, interning, and compact identifiers; bounded profiles do not justify their complexity yet.
- [x] Evaluate bounded parallel extraction; current subsecond samples and Poppler subprocess contention do not justify it yet.
- [x] Keep document-global inference deterministic; no unordered concurrent inference.
- [x] Avoid oversubscribing CPU when OCRmyPDF is active (`--jobs 1`).
- [x] Add configurable extraction-line and bounded OCR worker limits.
- [x] Benchmark bounded startup/runtime and process-tree peak memory on the target older laptop.
- [x] Add 30% bounded runtime and memory regression thresholds without weakening correctness gates.

## Milestone 8 - Bookmark injection and sidecar output

Status: **Complete**

### PDF bookmarks

- [x] Preserve title text and Unicode through `lopdf` bookmark encoding.
- [x] Preserve inferred hierarchy.
- [x] Use page and vertical `/XYZ` destination coordinates.
- [x] Preserve physical destinations while exposing PDF page labels in inspection and sidecars.
- [x] Implement `--preserve-existing` with byte-identical copy semantics.
- [x] Implement explicit `--replace-existing`.
- [x] Implement `--merge-existing` with title/page deduplication.
- [x] Always require a new output file and refuse overwrite.
- [x] Verify injected bookmarks using independent `pypdf` readback.
- [x] Add optional `hyperref`-style clickable in-page Table of Contents `/Link` annotations (`--toc-links`, `autotoc toc-links`) with `/CropBox`/`/Rotate` coordinate mapping, existing-link preservation (`add-missing` / `replace`), visual styles (`hidden` / `box` / `underline`), folio-sequence offset fallback, and independent `pypdf` + PDFium readback verification.
- [x] Add composable stdin/stdout IR/JSONL pipelines (`--format json|ir|tree|jsonl`, `-` stdin/stdout, direct `preview document.pdf`, `inspect --outline`, `generate --dry-run --json`) and eliminate `O(N^2)` document-wide scans in fragment merging and heading inference.

### JSONL sidecar

- [x] Emit one JSONL record per selected heading, independent of retained bookmarks.
- [x] Include title, level, page, vertical coordinate, and parent.
- [x] Infer section end pages from the next equal-or-higher-level heading.
- [x] Include confidence and evidence sources.
- [x] Include policy membership.
- [x] Support deterministic section ranges for agents.

An example JSONL record, expanded here for readability

```json
{
  "line_id": "p17-l91",
  "parent_id": "p16-l74",
  "source_line_ids": ["p17-l91"],
  "title": "3.2 Experimental setup",
  "level": 2,
  "page": 17,
  "page_label": "15",
  "y": 108.3,
  "parent": "3 Methods",
  "end_page": 21,
  "confidence": 0.94,
  "confidence_tier": "high",
  "hierarchy_confidence": 0.94,
  "hierarchy_alternatives": [],
  "page_only": false,
  "source": ["emphasized font", "numbering depth 2", "large gap above"],
  "policy": "publisher"
}
```

## Milestone 9 - CLI and distribution

**Complete for source installation on macOS and test-only CI**

```sh
autotoc inspect document.pdf
autotoc preview document.pdf --pages 1-20
autotoc generate document.pdf --dry-run
autotoc generate document.pdf --policy publisher --max-depth 3 \
  --toc-links --sidecar document.outline.jsonl
```

Distribution checklist:

- [x] Produce a local macOS package containing the CLI and pinned PDFium library; Poppler is optional.
- [x] Add a source installer for `~/.local/bin` with a custom-destination override.
- [x] Replace artifact-producing release automation with test-only macOS/Linux CI.
- [x] Document that Windows, Cargo publication, Homebrew, and GitHub binary releases are unsupported or intentionally out of scope.
- [x] Add Cargo-style automatic colors with `NO_COLOR` and `--color auto|always|never` controls.
- [x] Add SHA-256 checksums and version reporting.
- [x] Document optional OCR dependencies and execution safeguards.
- [x] Benchmark bounded startup/runtime and memory on the target older laptop.

## Earlier benchmark snapshots

These results cover bounded page ranges and are not yet a claim of general accuracy.

### Broader local validation (2026-07-12)

- [x] Sample eight PDFs from a 270-document Zotero library without scanning the corpus contents.
- [x] Keep copied copyrighted PDFs in the ignored `test_pdfs/broad_validation/` directory.
- [x] Add a reproducible bounded report that skips unavailable private samples.
- [x] Fix UTF-16BE PDF page-label decoding found in a new LaTeX paper.
- [x] Detect printed TOC pages from dot-leader density when the visible TOC title is vector outlines.
- [x] Detect dense numbered continuation pages in leaderless multi-page TOCs.
- [x] Suppress recurring book headers, structural examples, and table captions exposed by the new books.
- [x] Classify pre-TOC cover/series metadata separately from useful front-matter headings.
- [x] Preserve the original 45/45 synthetic baseline after the broader fixes.
- [x] Match all 13 bookmarks on one paper and all 10 selected body-navigation bookmarks on a second paper with exact pages and hierarchy.
- [x] Compose multiline cover titles and same-baseline OCR heading fragments across region boundaries.
- [x] Expand validation with genuine legal/judicial PDFs from official U.S. government sources.

### Early real-world cases

- [x] First paper, pages 1–20, publisher policy, 100% precision, recall, page accuracy, and hierarchy accuracy.
- [x] Second paper, pages 1–30, publisher policy, 100% precision, recall, page accuracy, and hierarchy accuracy.
- [x] Third paper, pages 1–14, strong Roman/alphabetic section recovery with useful appendix details.

### Historical synthetic weaknesses now covered by regression fixtures

- [x] Unnumbered headings: high precision, incomplete opening-page recall.
- [x] Two-column/spanning headings: one heading missed.
- [x] Inconsistent typography: conservative but low recall.
- [x] Legal nesting: strong candidate precision, incomplete grammar and hierarchy.
- [x] Printed TOC: region detected, entry composition and matching incomplete.
- [x] OCR scan: searchable layer works, but only half of expected headings are recovered.

## Completed implementation sequence

1. [x] Add manifest-based aggregate benchmark reporting.
2. [x] Add whitespace and change-point candidate generation.
3. [x] Implement geometric page regions and improved reading order.
4. [x] Implement the legal grammar.
5. [x] Implement dedicated TOC entry composition and sequence alignment.
6. [x] Add the OCR-specific geometry path.
7. [x] Re-run all synthetic and bounded real benchmarks.
8. [x] Add initial confidence calibration and non-interactive review output.
9. [x] Test active learning on inconsistent typography and OCR fixtures.
10. [x] Decide that a classical re-ranker is not yet justified: both difficult review fixtures require zero corrections, while the corpus is not diverse enough for leakage-safe held-out evidence.
11. [x] Freeze the intermediate schema.
12. [x] Reassess and pass the Rust porting gate.

## Optional future work

Use a concrete document failure to choose among these ideas. The project has no ongoing maintenance commitment.

- Read tagged-PDF structure trees (`StructTreeRoot`, `H1`-`H6`) as authoritative heading evidence when available.
- Improve printed-TOC alignment for entries whose wording, ligatures, or page labels differ from body headings.
- Improve mixed scanned/born-digital and poor-OCR handling while retaining bounded CPU and memory use.
- Expand multilingual layout support, including right-to-left, CJK, and vertical text.
- Add targeted fixtures for more legal forms, statutes, court filings, books, and publisher layouts.
- Expand diagnostics for malformed, PDF/A and unusually encoded PDFs.
- Smoke-test source installation on clean Apple Silicon, Intel macOS, Linux, and WSL environments; keep Linux PDFium setup user-supplied and documented.
- Exercise the included agent skill in a real Codex or Claude Code workflow and refine it only if practical failures appear.
- Update pinned PDFium only for a concrete security or compatibility reason, followed by the bounded regression suite.
- Reconsider a small classical re-ranker only after collecting a diverse, publisher-disjoint labeled corpus; avoid training on a single PDF unless testing demonstrates a clear benefit.
- Keep native Windows support, package-manager publication, binary releases, and a formal contribution/support process out of scope unless the owner later wants them.

## Definition of success

For a digital document with clear structure and no existing outline, a user can run

```text
autotoc generate document.pdf
```

and expect the following outcomes.

- a new PDF with a coherent, navigable outline;
- no damage or modifications to the original;
- a concise preview and uncertainty report;
- optional JSONL section navigation;
- predictable CPU and memory use;
- no dependence on a GPU, remote service, LLM, or large ML stack.
