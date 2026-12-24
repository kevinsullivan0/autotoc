# Changelog

## 1.0.0 · 2026-12-23

AutoTOC 1.0.0 is a source-first release of the local Rust CLI. It keeps the
`autotoc-ir-v1` review format and the existing command names. Earlier IR
without a source fingerprint can still be applied to the original path.

### Bookmarks and printed contents

- Recover wrapped academic headings, chapter labels on separate lines and
  small headings distinguished by font weight. Suppress repeated imprints,
  centered proof stamps, equations, exercises and numbered instructions.
- Use the visible hierarchy for depth limits, including ranges that begin
  below a chapter heading. Keep saved review changes across preview,
  sidecar export and PDF generation. Correct titles, adjust levels or drop
  items with the review utility.
- Read multi-column printed contents, wrapped rows and split page numbers.
  Resolve separate page ranges in abridged books and leave unsupported
  destinations unlinked. Preserve existing links by default.
- Merge new headings between original entries and retain named destinations,
  nonlocal actions, styles and collapsed sections. Reapplying the same
  navigation can produce a byte-identical copy.

### Inspection and file handling

- Attach the source SHA-256 to new IR, check it before writing a review
  and preserve coordinate precision across a JSON round trip.
- Report policy exclusions, page-only destinations and unresolved links.
  Flag ambiguous sidebar levels separately from heading confidence.
  JSONL includes section and parent IDs, confidence tiers, source lines
  and ranges that extend to the end of the analyzed pages.
- Refuse rewrites of encrypted and detected signed PDFs. Stage files without
  clobbering existing outputs, including symlinks. A dry run never executes
  OCR. Mixed scans can target individual pages while skipping digital text
  and blank dividers.
- Index unambiguous PDFium text objects once per page. Fall back to the
  original lookup for ambiguous text and geometry. Preserve transformed
  text inside nested forms.
- Release cached PDFium resources every 64 pages. Avoid loading the full
  document just to count pages for a preview. Reject page numbers that
  would otherwise wrap around in Poppler.

### Building and testing

- Build with Rust 1.88 or newer and the locked dependency set. The macOS
  installer verifies PDFium 7763. Local packages carry checksums and notices.
- Run the portable tests without a private corpus. The release verifier
  reads back outlines and annotations independently with pypdf. Optional
  private ranges live in the ignored `validation.local.json`.
- Use `prototype/benchmark_rust_performance.py --compare-binary` for paired
  PDFium timing and peak resident memory. See [the guide](prototype/README.md)
  for the exact commands and [the roadmap](ROADMAP.md) for bounded results.

### Limits

Heading detection is heuristic. A preview is especially valuable for
image-only headings, mixed reading order, poor OCR and unusual page
numbering. The signature check looks for signed data without verifying
signatures. Local release verification covered Intel macOS. Other platforms
have separate limits
described in the [README](README.md).
