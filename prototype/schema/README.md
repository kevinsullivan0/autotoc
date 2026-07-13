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
