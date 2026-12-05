# D02-F3 correctness and traceability

Every row below is backed by a source symbol with a non-vacuous assertion and was
executed on the current candidate.

## §3 harness corrections (F3-P01..P05)

| ID | Correction | Proof |
|---|---|---|
| P01 | One checked owned-child shutdown (`stop_owned`): require live pid, `start_kill()`, `timeout_at(wait)`, non-success status, `try_wait().is_some()`, then join the bounded drain under the same deadline. A failure runs a bounded cleanup on the same child and panics; `emit_reap` has exactly one call site on the success path. | `tests/catalog/fixture.rs`; every R01–R10 run emitted 25 READY and 25 REAP. |
| P02 | `drain_bounded` returns `io::Result<(usize,bool)>` (read error is not EOF); etcdctl setup uses one absolute 8s deadline, bounded waits and drain joins via `&mut` handles, cleanup on failure. | source audit; all provisioning succeeded in every fixture. |
| P03 | Two ports reserved **simultaneously** via held listeners, released immediately before spawn, asserted distinct/nonzero. 20s readiness requires an owned `Status` (native/member/revision/version) **and** an actual linearizable Range with matching native and `revision >= Status.revision`, child alive before/after. | source audit; readiness succeeded 25 times with distinct ports. |
| P04 | `RawClient.expected_native` + `bind_native`; `checked_header` rejects missing/zero native/member/revision and identity mismatch as `DataLoss`. | source audit; every raw response validated. |
| P05 | `snapshot` takes its revision/native from the **same** Range response (no separate Status call), requires `more == false`, ascending keys, prefix membership, positive `create <= mod <= R`; `exact_with_header` requires an exact key and `<=1` pair; `try_put`/`try_delete`/`compact` validate headers (delete requires `deleted == 1`) and are bounded. | source audit. |

## §4 deterministic unit inventory (all PASS)

| Case | Symbol | Executed |
|---|---|---|
| U01 | `d02_f3_u01_exact_mutation_vectors` — bootstrap + C1..C5 with exact literal compares/writes, exact MVCC map per stage, independent receipt bytes | PASS |
| U02 | `d02_f3_u02_submitted_outcomes_all_commands` (5 commands × 16 outcomes), `d02_f3_u02_presend_read_failures`, `d02_f3_u02_bootstrap_outcomes` | PASS |
| U03 | `d02_f3_u03_stale_create_compare_and_replay`, `d02_f3_u03_historical_receipt_replay` | PASS |
| U04a | `d02_f3_u04a_allocation_and_relation_guards` | PASS |
| U04b | `d02_f3_u04b_target_name_association_faults` (9 labelled variants) | PASS |
| U04c | `d02_f3_u04c_historical_and_current_immutability` | PASS |
| U04d | `d02_f3_u04d_receipt_relation_faults` (10 labelled variants) | PASS |
| U04e | existing `d02_f1_u06_tombstone_reused_binding_and_receipt_relationships` (retained) | PASS |
| U04f | `d02_f3_u04f_lifecycle_and_schema_edges` — **one subcase BLOCKED, see below** | PARTIAL |
| U05 | `d02_f3_u05_bad_lookahead_and_no_partial_page` (12 labelled faults), `d02_f3_u05_page_boundaries_32_33`, `d02_f3_u05_core_schema_parity_remaining` | PASS |
| U06 | `d02_f3_u06_helper_equality_extensions`, `d02_f3_u06_budget_across_mutation_replay_and_connect_phases` | PASS |

The fabricated `ReadyAt(..., Ok(true))` success in `d02_f1_u15b` was removed and
replaced with a real deferred commit (`TxnAction::DelegateAt`); `TxnAction::ApplyThenReadyAt`
applies the real CAS exactly once before awaiting.

## BLOCKED subcase (M19) — schema-version ceiling oracle mismatch

- **Prescribed** (§4.4 U04f): a synthetic current schema version 1024 with a valid
  matching descriptor must make `replace_schema` return `LimitExceeded`.
- **Actual accepted production** (unchanged since F1/F2):
  `SchemaVersion::checked_next()` → `SchemaVersion::new(1025)` → **`InvalidInput`**
  (`crates/quervant-distributed/src/catalog/types.rs`).
- F3 authorises **no production edit**, and explicitly forbids relabelling
  (`"If an error is returned for a different guard than the intended one, the
  subcase is not passed"`). The subcase is therefore recorded as BLOCKED, not PASS,
  and the rest of U04f (direct-finish, stale-before-lifecycle, post-Deleted
  mutations, historical replay, unexpected `v2` present → `CorruptMetadata`) passes.
- Smallest decisions for the maintainer: (a) authorise a one-line production change
  mapping schema-cap overflow to `LimitExceeded` in a separate reviewed PR, or
  (b) amend the U04f oracle to `InvalidInput`.

## §5 real etcd parents (all 10 executed, 25 child runs)

| Parent | F3 additions |
|---|---|
| R01 | Pre/post full `/quervant/v1/` inventory; reader bootstrap requires exact `PermissionDenied`; no mutation. |
| R02 | `assert_delta` per operation with literal write/delete key sets and immutable MVCC deltas; independent index/name/schema/receipt body parsers; **independent command digest** per receipt; literal routing table for count 16 (a→10, abc→10, quervant→8, A→9, " a "→12, é→3, e+́→2, 1024x→0); held-view history; schema v1 bytes preserved after v2. |
| R03 | Only a verified `Conflict` may be retried; whole-receipt replay; 13-key inventory; the loser's concrete id is derived from its receipt (order-independent). |
| R04 | Loser retry with the **original** expected version → `StaleEntry`; the previously missing reserved-name **rename** (`op 0x16`) is executed and refused with no write. |
| R05 | Replay before **and after** name reuse; per-command independent digest; only `Conflict` accepted for the same-op race; delta-checked second fixture. |
| R06 | Ten isolated faults, each with explicit read **and mutation** assertions and an unchanged corrupt snapshot: missing schema (2), malformed **outer** envelope via checksum flip (3), identical schema overwrite KV2 (4), live binding to another allocated id + beta body (5a/5b), missing index (6), copied index body (7), identical receipt overwrite (8), tombstone binding (9), embedded-digest mismatch with valid outer checksum (10). |
| R07 | PKI untrusted leaf now claims CN `d02-writer` (trust ≠ RBAC); full parent snapshot unchanged after all denials; product-path negative TLS (wrong CA/DNS/mismatched key/untrusted client); `native ^ 1` for the wrong-physical case. |
| R08 | Exact lifecycle/version/schema/receipt/route equality after restart; old view usable; replay adds nothing. |
| R09 | Bootstrap with foreign logical identity → `WrongCluster`; D copies **all** C records; both native expectations fail for `open` **and** `bootstrap_new`; copied bytes unchanged. |
| R10 | Held entry version/schema and original receipt re-read after restart; recovered create → id2/C2 and next3. |
