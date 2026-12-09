# How AutoTOC works

AutoTOC turns positioned PDF text into an inspectable outline, applies a
navigation policy, and writes that outline into a new PDF. It is a deterministic
pipeline rather than a language or vision model.

```text
PDF
  -> text and geometry extraction
  -> visual-line reconstruction and reading order
  -> document-wide heading inference
  -> hierarchy and confidence
  -> navigation policy
  -> bookmarks and optional JSONL sidecar
```

## 1. Inspect the source

Before generation, AutoTOC can read basic PDF objects with `lopdf` to report the
page count, encryption, page labels, and whether an outline already exists. An
existing outline is never changed implicitly: generation requires an explicit
preserve, merge, or replace choice.

The input and output paths must differ, and AutoTOC refuses to overwrite an
existing output file.

## 2. Extract text and geometry

PDFium is the default extraction backend. The source installer places the
version-matched dynamic PDFium library beside the executable. AutoTOC records
each visual line's text, page, bounding box, page dimensions, font name, and
font size. It normalizes adjacent fragments conservatively without accepting a
PDF library's paragraph reconstruction as semantic truth.

With `--backend auto`, AutoTOC tries PDFium first and falls back to Poppler's
`pdftohtml` output if PDFium is unavailable or extraction fails. Poppler is an
optional fallback and development oracle, not part of the installed bundle.
`--max-lines` bounds extracted data before inference.

PDFium can also expose page images, form objects, vector paths, probable table
rules, figures, and sidebars. Optional `--visual-evidence` rendering measures
ink inside text boxes. This extra evidence can help with poor OCR geometry but
is off by default because rendering costs more CPU time.

## 3. Recover reading order

PDF storage order is often unrelated to visual reading order. AutoTOC therefore
partitions each page at large horizontal and vertical whitespace gaps, similar
in spirit to XY-Cut. It recursively orders the resulting regions and marks the
result ambiguous when competing cuts have similar strength. In ambiguous cases,
the `reading-order` command also emits a simple row-major alternative.

This stage is lightweight geometry: it does not classify page images or text
with an ML model.

## 4. Infer heading candidates

Inference uses signals collected across the requested page range rather than a
single universal font-size rule. It first estimates the body style from the
style containing the most text. Candidate evidence then includes:

- size and emphasis relative to the body style;
- whitespace before a line and position on the page;
- recurring typography and style rarity;
- decimal, Roman, alphabetic, chapter, part, appendix, article, and rule
  sequences;
- repeated text near page edges, which is suppressed as page furniture;
- printed contents pages and their page-numbered entries;
- document patterns used by academic, book, and legal layouts;
- optional ink-density evidence for OCR text layers;
- guards against captions, tables, equations, theorem-like blocks, and other
  heading lookalikes.

These are mutually supporting clues, not hard universal assumptions. Every
accepted candidate retains its role, inferred level, confidence tier, score,
geometry, and human-readable reasons. This makes false positives and hierarchy
decisions inspectable.

The method remains heuristic. Unusual typography, complicated reading order,
bad OCR, ambiguous nested lists, and headings visually indistinguishable from
body text can still defeat it.

## 5. Apply a navigation policy

Detection and bookmark selection are separate. `minimal` keeps top-level
navigation, `publisher` removes detail-like candidates, and `detailed` retains
more front matter and local structure. Options can limit depth or include and
exclude specific structural roles.

Policy also prevents a heading from jumping more than one level deeper than its
predecessor. Because raw candidates are retained in `autotoc-ir-v1`, a different
policy can be applied without extracting the PDF again.

## 6. Write a new PDF (bookmarks and clickable TOC links)

`lopdf` builds the nested outline and destination actions. Each bookmark points
to its physical page and, when geometry is available, the heading's vertical
position (transformed using the target page's `/CropBox` or `/MediaBox`).
Printed page labels remain metadata for display and sidecars; physical page
numbers remain the unambiguous destination key.

When `--toc-links` is enabled, AutoTOC also detects printed Table of Contents
regions (handling single- and two-column layouts, spaced and dense dot leaders,
split title/page fragments, Roman front-matter numerals, and wrapped multiline
entries). It resolves destinations by combining PDF `/PageLabels`, matched
inferred body headings (giving exact `/XYZ` vertical coordinates), and verified
consecutive page-edge folio offsets when `/PageLabels` are absent. Each
resolved entry becomes one or more `/Subtype /Link` `/GoTo` annotations mapped
into the page's `/CropBox`/`/MediaBox` and `/Rotate` coordinate space. Existing
overlapping link annotations are preserved by default (`--toc-link-mode
add-missing`) or explicitly replaced (`--toc-link-mode replace`).

AutoTOC serializes the result to a newly created output file. It never modifies
the source in place. The optional JSONL sidecar contains the selected headings,
levels, pages, labels, confidence, and evidence for use by search tools or
coding agents.

## Scanned PDFs

A page image has no usable font or text geometry. When OCR is requested and
authorized, AutoTOC runs OCRmyPDF over an explicitly bounded range, extracts
from the temporary searchable PDF, then writes bookmarks into a new copy of the
original. OCR is limited by page count, worker count, timeout, and temporary
storage. The intermediate file is deleted afterward.

OCR supplies text; it does not guarantee correct structure. OCR mistakes and
loss of original typography make scan inference less reliable than extraction
from a born-digital PDF.

## Component boundaries

- `src/pdfium_extract.rs` and `src/extract.rs`: PDFium and Poppler extraction.
- `src/layout.rs`: whitespace partitioning and reading order.
- `src/infer.rs`: document-wide candidate detection and hierarchy.
- `src/policy.rs`: reversible bookmark-selection policies.
- `src/ir.rs`: frozen interchange structures.
- `src/outline_writer.rs`: safe outline injection and atomic PDF writing with `lopdf`.
- `src/toc_links.rs`: printed TOC region/row detection, folio/heading destination resolution, and clickable `/Link` annotation injection.
- `src/ocr.rs`: bounded OCRmyPDF orchestration.
- `src/sidecar.rs`: JSONL navigation records.

The narrower backend choice and packaging rationale is recorded in
[`architecture/0001-pdf-backends.md`](architecture/0001-pdf-backends.md).
