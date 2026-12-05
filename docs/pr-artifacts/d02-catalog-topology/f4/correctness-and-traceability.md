# D02-F4 correctness and traceability

## Production delta — exactly one method

`SchemaVersion::checked_next` now computes the successor and returns
`LimitExceeded` when it exceeds `MAX_SCHEMA_VERSION`. `MAX_SCHEMA_VERSION`,
`SchemaVersion::new`, raw parsing/decoding, the codec mapping, `store.rs` and every
other production file are byte-identical to START.

- Red (before): `d02_f4_u02` → `left: InvalidInput, right: LimitExceeded` and the
  contract identity test → the same mismatch. Preserved in the external evidence
  log.
- Green (after): both pass; the full library suite is 202 tests.

## F3-R01 — schema-version exhaustion (closed)

| Row | Verified |
|---|---|
| F4-U01 (`catalog_contract`) | `new(0/1025/u64::MAX)` → `InvalidInput`; `1→2`, `1023→1024`; `1024` successor → `LimitExceeded`. Exact enum equality. |
| U02a | v1024 fixture admits C=1024/ev=1024/sv=1024 and the A descriptor; `replace_schema(op0x72, ev1024, B)` → `LimitExceeded`; exactly five pinned reads (M, O72, I1, NA, S1024); **no** schema-1025 read; no Txn; no receipt; full snapshot unchanged. |
| U02b | v1023 → commit: C1024, entry 1024, schema 1024, ID/name/lifecycle/routing unchanged; literal meta/index/schema1024/receipt bytes equal the independently computed expected values (including the independently computed command digest); v1 and v1023 records retained; only {M, I1, S1024, O72} written with correct MVCC deltas; typed current B / previous A reads. |
| U02c | Exact replay of op0x72 writes nothing; a further replace at ev1024 → `LimitExceeded`, no O73/S1025, snapshot unchanged. |
| U02d | Stale (ev1023) → `StaleEntry`; identical descriptor → `InvalidInput`; both no-write. Precedence confirmed: the cap is only reached after receipt/entry/version/lifecycle/no-op checks. |

## F3-R02 — real acceptance ordering (closed)

`d02_r05` ends `fx.finish().await; fx2.finish().await; fixture::emit_parent_pass("R05");`.
The focused run produced `READY(1), READY(2), REAP(1), REAP(2), PASS`, and the
independent focused checker printed `F4_R05_FOCUS_PASS parents=1 children=2`.
The terminal merged run then printed `D02_REAL_ETCD_GATE_PASS parents=10 children=25`
with the unchanged runner validator.

## F3-R03 — remaining assertion closure (closed)

- F4-U03 (`d02_f3_u04f_lifecycle_and_schema_edges`) now executes the previously
  discarded checks: direct finish from Creating; stale-before-lifecycle; rename
  while Deleting; replace while Deleting; begin while Deleting; create of the
  reserved name; rename of a still-Creating *other* index to the reserved name
  (all `NameConflict`); a no-write group proof (snapshot + Txn count); finish that
  removes only the exact binding; four post-`Deleted` mutations; exact historical
  replay; and the separate unexpectedly-present `v2` → `CorruptMetadata` case.
- R02/R08 route assertions now take the **actual admitted `IndexMetadata`** and
  additionally assert `cluster_id`, `index_id`, stored `shard_count=16`,
  `hash_tag=1`, `routing_version=1`, plus typed schema (`bytes` + `sha` +
  `to_schema()`), receipt and held-view equality at every stage. R08 compares both
  the held and fresh views, asserts the historical simple schema and current B,
  proves replay leaves the full snapshot (revision included) unchanged, and
  delta-checks the new id3.

## Preserved F1–F3 work

The F3 harness corrections (checked `stop_owned` reap, bounded drain/setup,
simultaneous port reservation, Status+Range readiness, validated raw headers,
same-response snapshots), the literal transaction vectors, the submitted-outcome
matrices, the corruption/TLS/restart tests and all other F3 assertions are
unchanged and were re-executed in Q3.
