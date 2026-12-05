# D02-F1 correctness admission (P1)

Review findings addressed by source anchors:

| RF | Correction |
|---|---|
| RF01 | `store::validate_range` exact-key equality, 256-byte key bound, pinned `reply.revision >= R`; shared `require_immutable_pair`/`decode_index_at`/`decode_name_at`/`decode_schema_at`; `read_index_at`; receipt relationship checks. |
| RF02 | `schema::decode_checked` verifies the fingerprint before parsing, classifies version 3+ as `UnsupportedFormat`, enforces D02 admission on persisted descriptors, structural-before-binding comparison; `SchemaRecord` exact body remainder + embedded-SHA check before copy. |
| RF03 | `store::lookup_name_at` shared by Create and Rename: an invalid target association is `CorruptMetadata`, only a valid live entry is `NameConflict`. |
| RF04 | `open`/`bootstrap_new` derive missing/present classification from one pinned revision; `CatalogView::new` is crate-private. |
| RF05 | one absolute deadline (store + connect incl. `from_channel`), `check_deadline`/`finish_read`, `CommitOutcome`/`classify_txn_reply` table, allocation computed after preconditions, strict endpoint parsing, bounded response mapping. |
| RF08 | removed `too_many_arguments` allowances via `MutationContext`; persisted zero identities now classify as `CorruptMetadata`. |

Counterexamples now rejected (see F-U tests): greater-key exact reply, two-pair exact
reply, unallocated present id, future entry version, byte-identical schema/receipt
overwrite, orphan/mismatched name binding, limit 0/33, exact-limit-2 request,
deadline-expired acknowledged write, false-at-equality conflict.

**Remaining not yet implemented in this increment (honest gaps):** F-U06, F-U11–F-U14,
F-U16 and the expanded R01–R10 subcases (25-child roster, raw independent MVCC client,
`run.sh` log validator) from §7.2/§8.2/§9.3.
