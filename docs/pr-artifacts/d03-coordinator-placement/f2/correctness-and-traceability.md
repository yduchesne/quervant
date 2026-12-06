# D03-F2 correctness and traceability

## Production corrections (only §3)

- **F1-R01:** active scheduler Conflict now re-observes the leader with a
  refreshed session under `D' = min(op, old proof, new proof)` and restores it
  only before `D'` and its `valid_until`.
- **F1-R02:** registration Busy has a final strict deadline; report entry-expiry
  after admission returns `Deadline`; late Changed mutations emit/rotate as
  `AmbiguousWrite`; resign/leave use `and_then` final checks; node loss uses
  `control_error/lost`/`ambiguous`, never `leader_lost`; admin committed events
  include the actual `state_rev`; `Store::bootstrap` preserves pre-send typed
  errors via `?`.
- **F1-R03:** accepted-report pruning requires `catalog_current`; zero
  native/revision Range is `Unavailable`; present empty values are rejected at
  the Store boundary; zero logical CID/native is `CorruptMetadata`; write-side
  managed shape (count/hash/version/SHA/total) is enforced; empty Put/ValueEq is
  invalid.
- **F1-R04:** the exact `(None, Drain, Released) => Append` report cell is
  implemented; `Released` while `Assign` remains invalid.

## Tests

New F2 parents:

| Test | Discriminator |
|---|---|
| `d03_f2_u01_renewed_conflict_bound` | TTL4 renewed proof; false desired Txn at +500 ms; recheck at +1 s loses the refreshed session, +750 ms keeps it. |
| `d03_f2_u02_all_deadline_boundaries` | connect +2/+3/+4 s, node TTL4 expiry, Grant TTL30, no-op report final read at the bound. |
| `d03_f2_u03_owned_cancellation_and_trace` | pending active renewal drop, applied-then-pending Txn drop, durable state retained. |
| `d03_f2_u04_record_context_and_pruning` | two live indexes; invalidated alpha report pruned only on an accepted beta advance; no-op preserves stale rows; S unchanged; one reconcile resets alpha only. |
| `d03_f2_u05_range_txn_and_codec_bounds` | empty/65536/65537 values, zero-CID corruption, zero/foreign/empty Range replies. |
| `d03_f2_u05_store_range_admission` | exact Store range reply matrix. |
| `d03_f2_u06_unobserved_drain_release` | A never reports; P3 drains A after B Ready; A Released commits V-only and the next tick removes A only. |
| `d03_f2_u07_literal_command_vectors` | independent QCTL T1/L1/E1/V1 bodies and S sequence/profile/managed offsets. |
| `d03_f2_u08_command_outcome_matrix` | applied-then-late desired Txn ambiguous; applied-then-error report ambiguous with applied V, proof dropped. |
| `d03_f2_u09_guard_races_and_pinning` | exact pre-submit/external/false witness; captured pinned Range unaffected by later mutation. |
| `d03_f2_u10_counter_and_inventory_caps` | set_mode cap/CAP−1 and no-op stability. |

All prior 256 library registrations are preserved; total **267 passed**.
`cargo clippy … -D warnings`, `cargo fmt --check`, rustdoc and QA 108 pass.
Real D03: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`; real D02:
`D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

The report-cell amendment is documented in the normative D03 document and is
observational only; D05 owns physical release safety.
