# AutoTOC intermediate representation

`autotoc-ir-v1.schema.json` is the frozen parity contract for the Python
prototype and the first Rust implementation.

Compatible changes may add optional fields. Renaming fields, removing fields,
changing their meaning, or making new fields mandatory requires a new schema
file and a new `schema_version`. Production code must not silently reinterpret
v1 records.

Validate semantic invariants with:

```sh
python prototype/validate_ir.py result.json
```

The JSON Schema describes shape and types. The validator additionally checks
identifier uniqueness, source links, geometry, hierarchy levels, confidence,
and the relationship between raw detections and policy-selected candidates.

## Rust 1.0.0

The Rust producer emits line-level evidence. `words` and `style_runs` may
be empty. A zero `performance.peak_memory_mb` means the CLI did not measure
peak memory. The external benchmark measures RSS. Coordinates use PDF
points in the visible, rotated page with the origin at the upper left.

`raw_candidates` holds the detections. `candidates` holds the current
selection. The review rows and policy report explain the original inference.
A policy override selects again from the available detections. A saved
review can remove detections and correct titles or levels. The PDF writer normalizes
visible depth when a parent has been removed.

The optional `source_sha256` is the lowercase SHA-256 of the entire PDF,
including for a partial range. A mismatch stops `generate-from-ir`. Legacy
files without a digest must match the input path. The digest guards against
using a review with a different PDF. It does not authenticate a review.

Optional candidate fields can identify the printed contents page and
rectangles, the page label, an inferred offset and ambiguous reading order.
For `page_only` candidates no body heading position was confirmed. JSONL
exposes a null `y` for those entries. Use `line_id` and `parent_id` within
one run, since another range or extraction backend can assign different IDs.

`confidence` concerns the detection. `hierarchy_confidence` concerns the
level. When a marker suggests nesting but the printed indentation also fits
a peer, `hierarchy_alternatives` lists the plausible levels, including the
one chosen. An explicit reviewed level replaces those alternatives.

The Rust and Python CLI validators check semantic invariants. For the
full Draft 2020-12 shape check, run `prototype/verify_release.py` or use
the schema with a JSON Schema validator.
