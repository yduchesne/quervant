# PERF-07-E default-byte witness (F01)

These fixtures are the **pre-PERF-07-E** build output, captured from the admitted
execution base so that `F01` can assert that default (`Positions`) segments remain
byte-identical after E.

## Provenance

| Fact | Value |
| --- | --- |
| `BASE_E` commit | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` |
| `BASE_E` tree | `804de447759adac0350ac763564e8564104cbe96` |
| Accepted D executable source | `5624c039df0181f748652f3f6acf9ecd6064f4ee` (identical non-documentation content) |
| Toolchain | `cargo +1.98.1` (rustc 1.98.1) |

## Fixture

Schema: one field `text`, `FieldType::Text`, `Cardinality::Single`,
`FieldOptions::new(true, true, false)`, analyzer `standard_folded`, no primary
timestamp.

Documents (insertion layout, default `SegmentLimits`, default block sizes):

| Key | `text` |
| --- | --- |
| a | `alpha alpha beta` |
| b | `beta` |

Built with `SegmentBuilder::new(schema, AnalyzerRegistry::builtin())`,
`.with_layout(Layout::Insertion)`, `SegmentDocument::new`, `insert`,
`add_document`, `build`.

## Acquisition

A temporary, acquisition-only ignored segment test (`perf07e_capture_default_baseline`)
was added on the unmodified `BASE_E` source, containing only the construction
above plus `fs::write` of `built.bytes` and `built.schema.encode()`. It was
executed once:

```sh
cargo +1.98.1 test -p quervant-core --lib perf07e_capture_default_baseline \
  -- --ignored --nocapture --test-threads=1
```

Selection: exactly 1 test selected, 1 passed, 0 failed, 0 ignored.
Companion output line: `PERF07E_CAPTURE segment_len=1006 schema_len=80`.
The temporary helper and its `mod` declaration were then removed; the capturing
diff is `+`-only against `BASE_E`.

## Byte hashes

```
d448d8b2d0aa2729a8bc4f3bc9be587e4ef5c4ee0bf4f2b36b2c492ebf8af234  default-text.segment  (1006 bytes)
47393ac1d9e4f649e1590a9c5a4eb6cc0e1e58f8b5e0771e3d0a43e85b659e79  default-text.schema   (80 bytes)
```

Both fixture feature sets use the existing stored-lz4 path, so this single
segment/schema pair is reused for both the default and all-features runs.
`default-text.schema` begins `01 00` (descriptor version 1), which `F01` asserts
is still the canonical encoding of an all-`Positions` schema.
