# ADR 0001: Separate PDF extraction from outline writing

Status: accepted for correctness-first implementation

## Decision

Keep extraction behind a Rust backend interface. Evaluate `pdfium-render` first
for glyph/text/page-object geometry and rendering. Evaluate `lopdf` separately
for PDF objects, destinations, page labels, and outline writing.

Do not make heading inference depend on either library's paragraph or semantic
reconstruction. Both backends must map into `autotoc-ir-v1` and be compared with
the Python oracle.

## Rationale

PDFium has broad, mature extraction and rendering APIs but requires distributing
a native PDFium library or a static build. `lopdf` is pure Rust and exposes PDF
objects and bookmarks, making it attractive for controlled output, but its text
extraction is not the evidence foundation required by AutoTOC.

This split preserves the option to replace either backend and prevents PDF
writing concerns from contaminating layout inference.

## Performance sequencing

The first implementation optimizes for correctness, determinism, and safe
outputs. Streaming, allocation reduction, bounded parallel page extraction, and
native-library packaging are explicitly deferred until end-to-end parity works.

## Packaging decision gate (2026-07-12)

Correctness parity is now complete. No PDFium installation is present in the development environment. `pdfium-render` supports either a runtime dynamic library or a statically linked PDFium archive, but does not build or supply PDFium itself. Dynamic linking keeps builds simple but produces a binary-plus-library bundle rather than a standalone executable. Static linking can produce one executable, but requires per-target PDFium archives and C++/platform link configuration in every release job.

Do not replace the Poppler correctness backend with a pure-Rust content-stream extractor: it would lose the glyph, font, image, and rendering evidence needed by the remaining layout and scan milestones. The next implementation step therefore requires an explicit packaging choice between:

1. a version-pinned dynamic PDFium bundle per platform; or
2. a larger, more complex statically linked single executable.

Decision: use option 1 for the macOS-first implementation. Pin `pdfium-render`
to the PDFium 7763 API and keep the downloaded native library outside source
control. The macOS source installer places the AutoTOC executable and matching
dynamic PDFium library beside one another. The local packaging script retains
upstream licenses and checksums for verification, but no GitHub binary releases
are planned. Static linking may be reconsidered only if the maintainer wants it.

Whichever path is selected must first run in parallel with Poppler on the established fixtures and bounded real samples. Poppler remains the oracle fallback until parity is demonstrated.
