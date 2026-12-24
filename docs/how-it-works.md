# How AutoTOC works

A PDF stores drawing operations. A title can span several text objects, a
running header can use the same font as a chapter and a printed page number
can disagree with the PDF's index. AutoTOC uses evidence across the requested
range to decide which lines make useful navigation.

## Extraction and layout

`src/pdfium_extract.rs` uses PDFium 7763 to recover text, font, size and
geometry. It follows nested form transforms, intersects page boxes and
accounts for rotation. Coordinates in the intermediate representation (IR)
start at the upper left of the visible page. Page numbers are physical,
one-based indices.

Extraction, layout and ink measurements reuse the open file but release
PDFium's document cache after each group of 64 pages. The line budget
applies to the entire extraction. A preview can let the backend clip the
range at the final page. Commands that export exact page ranges, labels
or existing links use `src/navigation_metadata.rs` to keep the page tree
and other dictionaries without retaining page contents, fonts or images.
PDF writing and OCR planning always load the full document.

Looking up each object independently can rescan the characters on a page
many times. `src/pdfium_extract/object_text.rs` makes a page-local index
keyed by unique object bounds. It falls back to the original PDFium lookup
when ownership or spacing is uncertain, including overlapping objects,
bidirectional text and ambiguous character sequences.

`src/extract.rs` can instead stream Poppler XML with full font names and
image extraction disabled. The two paths share fragment repair for split
words, accent overprints and numbering. The line limit applies during
extraction. The automatic backend preserves explicit range and resource
errors so the fallback cannot bypass them.

`src/layout.rs` partitions a page at whitespace gaps. A heading can span a
pair of columns that need to be read separately below it. `reading-order`
reports stable raw line IDs, a complete primary sequence and a row-major
alternative for ambiguous layouts. `layout` uses PDFium to identify page
images, vector figures, rules, sidebars and forms. Optional
`--visual-evidence` measures ink inside text boxes. Its page
render is limited to 4096 pixels on each axis.

## Heading evidence and hierarchy

`src/infer.rs` estimates the main body style from the amount of text in each
style. It compares possible headings with that style, nearby whitespace,
following text, recurring positions and the document's numbering patterns.
Repeated margin text and centered proof stamps are suppressed. The detector
checks for equation fragments, captions, numbered sentences, theorem labels
and exercises before accepting structural markers.

Separate passes combine wrapped lines and chapter labels, rank recurring
display sizes and check the relationships between parts, chapters, section
signs, numbered subsections, articles and rules. A large display on a
textbook page and a line of noisy OCR need different evidence. A confidence
tier is a review aid. It is not a calibrated probability of correctness.

`src/contents.rs` can use a substantial printed contents list to recover a
hierarchy when body typography alone is unreliable. It checks ordering,
multiple recurring type sizes and consistent printed page runs. At least
12 rows must map to later pages, at least half must have matching body
titles and those matches must cover at least four pages. An entry with a
known page and unconfirmed heading position is marked `page_only`. The
original contents rectangles remain available for inspection.

## From printed numbers to clickable links

`src/toc_links.rs` separates columns using the positions of page numbers.
It composes dot leaders, split labels, Roman front matter and wrapped titles
into entries. Page labels, heading matches and visible page numbers can
support a destination. Labels are display metadata. The destination itself
always uses a physical page.

An abridged book can skip a chapter while keeping the original numbering.
`src/folios.rs` recognizes stable runs of printed numbers and records
separate mappings when the offset changes. If printed pages 1–20 appear
on PDF pages 3–22 and printed pages 51–60 appear on PDF pages 23–32, a
contents row for printed page 52 should link to physical page 24. A row
for printed page 30 has no destination in these runs. AutoTOC leaves it
unresolved. A verified label in an unsegmented document can identify a
page outside a short inspection range. Repeated or conflicting evidence
limits which offsets can be used.

For a confirmed target, AutoTOC maps the visible page coordinates back into
PDF user space and writes a local `/GoTo` action. It can place the viewport
just above a matched heading. Wrapped entries have a separate clickable
rectangle per line. Existing links are checked for overlap. Replacing them
is explicit, and unrelated annotations are preserved.

## Policy, review and output

`src/policy.rs` retains raw detections independently of navigation choices.
A stack of visible ancestors normalizes the depth before applying a depth
limit. A partial chapter can therefore start at the root. The
[IR](../prototype/schema/README.md) records policy omissions, source lines,
confidence, regions and the source fingerprint. A review is tied to the
source PDF, even if its path changes.

`src/outlines.rs` reads existing direct and named destinations. During a
merge, matching titles and physical pages identify existing nodes. Numbering
differences are tolerated only when unambiguous. Missing headings are
inserted among siblings while retaining original actions, styles and open
state. A parent can refer to a link outside the document. AutoTOC keeps
that node without following it.

`src/outline_writer.rs` blocks rewrites of encrypted and detected signed
documents. It uses `lopdf` for outlines and annotations. A preservation or
merge that changes nothing copies the original bytes. Other writes
reserialize PDF objects and may change file size or linearization. The
CLI does not certify PDF/A conformance or validate signatures.

`src/output.rs` stages each file in the destination directory, flushes it
and publishes it without overwriting an existing path. A requested file
sidecar is staged before the PDF. Each file is published separately. A
late sidecar conflict reports where the PDF was saved. `src/sidecar.rs`
closes a section before the next peer or ancestor, always including the
section's start page. Open sections extend to the last analyzed page.

## OCR

`src/ocr.rs` plans target pages before launching OCRmyPDF. Execution
requires `--run-ocr` and is disabled in a dry run. AutoTOC checks the
page limit, worker count, timeout, output size and intermediate page
count. It uses the temporary text layer for extraction and writes the
navigation into a new copy of the source. Low-quality recognition and
missing font information can still limit detection. The temporary output
size limit does not cap every scratch file created by external tools.

See the [backend decision](architecture/0001-pdf-backends.md) for the
original design and packaging tradeoffs.
