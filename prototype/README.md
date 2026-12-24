# Review and validation tools

The Rust CLI performs extraction, inference and writing. This directory keeps
the Python research implementation, a review utility, evaluators and release
checks. They leave the source PDFs unchanged.

## Review a saved outline

Use new filenames. The shell itself can overwrite files redirected with `>`.

```sh
autotoc infer document.pdf --pages 1-20 --format ir > original.ir.json
python3 prototype/review_ir.py original.ir.json --interactive --output edited.ir.json
autotoc validate edited.ir.json
autotoc preview edited.ir.json
autotoc generate-from-ir edited.ir.json document.pdf --output reviewed.pdf
```

The reviewer asks about uncertain headings and ambiguous nesting. Keep a
heading, correct its title, change its level or drop it. It saves the corrected IR and a separate decisions file. To
replay decisions on the original IR, use `--decisions edited.ir.decisions.json`
in place of `--interactive` and choose a new output. The selected page range
limits headings in the output. If the source has bookmarks, pass an explicit
existing-outline option to `generate-from-ir`.

A decisions file is a JSON object keyed by the original `line_id`. Use
the actual IDs from `raw_candidates`. A title correction is limited to
one heading. This example also makes an explicit nesting choice.

```json
{
  "p1-l7": {"action": "keep", "title": "Introduction", "level": 1},
  "p3-l42": {"action": "drop"}
}
```

The `review` array records the original inference. The corrected selections
and `review_decisions` record the changes. Check the tree after dropping
a parent to see how visible levels are normalized.

## Reproduce the checks

Use Python 3.12 in a virtual environment with `python3 -m pip install -r
prototype/requirements-test.txt`. From the repository root, build the CLI
and run the tests with PDFium or Poppler available.

```sh
cargo build --locked
python3 -m unittest discover -s prototype
python3 prototype/benchmark.py
python3 prototype/rust_parity.py
python3 prototype/rust_inference_benchmark.py --backend auto
python3 prototype/verify_release.py --backend auto
```

`benchmark.py` compares the prototype with the six synthetic outlines.
`rust_parity.py` checks that Rust understands the Python IR and reproduces
its publisher policy. `rust_inference_benchmark.py` evaluates the Rust
detections independently. A metric loss over 0.02 fails the baseline check.
Review the misses and extras before intentionally using `--write-baseline`.

`verify_release.py` checks ordered titles, levels and physical pages against
the manifest, validates the schema and reopens outputs with pypdf. It also
builds a small handbook, a three-column book with a missing leaf and a
mixed scan with a blank divider. OCR is planned only. Use `--backend pdfium`
or `--backend poppler` for a specific backend and `--binary
target/release/autotoc` to test a local release.

To run the research implementation directly or compare with embedded bookmarks,
choose a small relevant range.

```sh
python3 prototype/autotoc_prototype.py document.pdf --pages 1-10 --pretty > prediction.json
python3 prototype/evaluate.py prediction.json --pretty
```

## Optional local PDFs

The private corpus is never needed by CI. To select a few local cases, create
`validation.local.json` at the repository root. Keep it and any output local.
Each list uses distinct sample IDs and one-based inclusive ranges of at most
30 pages. Relative paths start at the manifest directory.

```json
{
  "backends": [{"id": "article", "pdf": "test_pdfs/article.pdf", "pages": [1, 10]}],
  "broad": [{"id": "chapter", "pdf": "test_pdfs/book.pdf", "pages": [8, 20]}],
  "performance": [{"id": "paper", "pdf": "test_pdfs/paper.pdf", "pages": [1, 20]}]
}
```

`benchmark_rust_backends.py` compares the two backends against embedded
bookmarks. `broad_validation.py` reports raw and policy-aware disagreements
for each listed sample. It marks unavailable files as missing. Both commands
use the debug binary. [Legal validation](../docs/legal-validation.md) has a
separate list of public sources and expectations.

## Performance comparison

Save a previous optimized binary before rebuilding. Use the same toolchain,
library and workload for both. Omit `--sample` for a synthetic-only run.

```sh
python3 prototype/benchmark_rust_performance.py \
  --compare-binary /path/to/previous/autotoc \
  --binary target/release/autotoc --runs 13 \
  --sample test_pdfs/paper.pdf
```

Paired PDFium mode alternates the order after a warmup and compares medians
for inference wall time and peak RSS from `wait4`. The optional sample is
limited to the first 30 pages. An increase over 30% fails the comparison.
The older single-binary mode samples a process tree using `ps` and reads
the `performance` list. Its historical RSS samples can miss short processes.
Keep those baselines separate from `wait4` results.
