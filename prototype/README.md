# Read-only TOC inference prototype

This experiment extracts raw visual lines and scores likely headings. It never
modifies the source PDF.

```sh
python prototype/autotoc_prototype.py document.pdf --pages 1-10 --pretty
```

Policies control selection without discarding raw detections:

- `minimal`: top-level body navigation only
- `publisher`: conventional structured headings (default)
- `detailed`: title/front matter and useful fine-grained structure

The JSON output intentionally includes component reasons and geometry so errors
can be diagnosed rather than hidden behind a single classifier label.
Its stable research contract is `schema/autotoc-ir-v1.schema.json`; future
incompatible changes require a new schema version rather than silently changing v1.

For PDFs with existing bookmarks, evaluate a bounded prediction run with:

```sh
python prototype/evaluate.py prediction.json --pretty
```

Run the six short synthetic fixtures against their manifest and approved baseline:

```sh
python prototype/benchmark.py --pretty
```

Only after reviewing an intentional benchmark change, replace the baseline with
`--write-baseline`. A per-fixture metric drop greater than 0.02 fails the check.

After building the correctness-first Rust CLI, compare its validator and
publisher policy with Python on all short fixtures:

```sh
cargo build --offline
python prototype/rust_parity.py
```
