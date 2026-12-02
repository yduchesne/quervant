# PERF-07-F — implementation and verification

Execution contract: `/mnt/c/Users/yduchesne/Downloads/PERF07F_DETAILED_IMPLEMENTATION_PLAN.md`.

## Base and candidate

- Repository: `quervant`, branch `dev/perf-07-f`.
- Base: `91359dbabbb4d815920fb9c1d3d6308fe91eddcf` (tree
  `ad4e2eb49529eb2936b1ab0d80fdf4ae1352263c`), the merge commit of PR #140
  (PERF-07-E). This is the assumed post-E source baseline (D01).
- Pre-existing unrelated untracked file left untouched:
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` (D03).
- The final tested candidate is recorded in `commands.tsv` at freeze time.

## Toolchains

- `rustc +stable --version`: 1.98.1 (`48a229cea`, 2026-09-01).
- `rustc +1.85.0 --version`: 1.85.0 (`4d91de4e4`, 2025-02-17), the workspace MSRV.

## What F changes

Production source only in the plan's authorized components:

| File | Change |
|---|---|
| `segment/postings.rs` | `PostingsValidationCache::contains_completed_extent` (`pub(super)`, nonblocking exact-key reuse) and `DocFreqPostingsReader::is_certified_for_streaming` (`pub(crate)`, pure frozen-mode predicate). |
| `segment/reader.rs` | `SegmentReader::ready_key_identity` (pure `Ready` peek, no init/hash/UTF-8/poll) and `SegmentReader::prepared_doc_freq_for_streaming` (positions + eligible family + metadata account + exact completed B extent, then the existing checked opener and one frozen certification). |
| `search/execute.rs` | `BOUNDED_BLOCK_ROWS = 128`, `DocIdBlock`, `DocFreqBlock`, `BoundedStrictOutcome`, `CandidateBudget::fork_for_bounded_segment_accounting`, `count_single_term_bounded_with`, `visit_strict_term_bounded_with::<DEFERRED>`, and the `perf07f_observation` `cfg(test)` witness module. |
| `search/unified.rs` | Separate `bounded_count_target` admission, narrow CountOnly integration, narrow strict-ordinal integration with probe → evaluator → authoritative binder → held tail, and the scoped `ForceMaterializedGuard`/`CandidateFaultGuard` controls. |

No format, codec, cursor, schema, storage, provider or dependency change. No
`unsafe`. No new cryptography. No public capability change.

## Preserved behaviour

- CountOnly requires a standalone request, no aggregation, no cursor, no typed
  leaf, root `Lexical(0)`, one compiled `Term` leaf with one analyzed term and
  positive set `{0}`. True `Docs` fields are admissible for count and still never
  enter the numeric Top-K selector. `single_term_postings_eligible` and
  `strict_term_static_target` are unchanged.
- The strict Top-K producer is reachable only inside the already-selected
  C2/C3 route with `Ready` B3 identity and a certified positional proof; eager
  scoring, compact-identity refusal, cold/evicted/refused/contended proofs,
  frequency-only, true `Docs` and legacy-interleaved payloads all keep the
  materialized wrapper.
- Phase order: leaf-entry cancellation poll → one decoder traversal to terminal
  EOF → runtime shape guard → unchanged `N` examination and poll sequence →
  scalar `M` membership polls → certificate agreement → matched/scored admissions
  → release order (matched, leaf, scored) → ledger finish → `M → usize`.
- Only the first candidate error is retained; no later candidate operation runs;
  the authoritative `bind_key_identity` runs exactly once for a non-empty primary
  phase and its error wins; the held partial tail is processed last.

## Test inventory actually landed

The frozen twelve library bodies exist and pass under both test-thread regimes:

1. `perf07f_r01_block_boundaries_and_detail` — all 9 families × P ∈
   {0,1,127,128,129,255,256,257} × {all-live, `{127,128,255,256}` mask} = 144
   rows, asserting exact count, decoder creation, physical rows, terminal EOF,
   per-block physical/live geometry, bounded live prefix, zero materialized leaf
   builder, and no block above 128 rows.
2. `perf07f_r02_block_error_order_and_resume` — healthy vs trailing-byte vs
   early-truncation payloads, pre-cancel, and preserving no partial count.
3. `perf07f_r03_certified_and_fallback_histories` — cold→complete→warm proof,
   Docs and legacy refusals, fresh vs consumed vs interrupted cursors, equal
   bytes in a distinct owner, forced-validation, zero-account, optional-table
   refusal, B3 Empty→Ready peek, and split/adaptive/E positional owners.
4. `perf07f_x01_exact_count_all_details_and_masks` — all-live, four-deletion and
   all-deleted 257-row corpora across all nine families, absent term, and zero
   scorer/materialized work.
5. `perf07f_x02_literal_resource_boundaries` — the P=20 frequency-one M=N=13
   fixture: exact 13 entries / 208 bytes, scanned refusal (19,20), total-work
   refusal, zero stranded reservation, same-owner recovery, and the G_entry=300
   variant.
6. `perf07f_x03_primary_vs_provisional_candidate_errors` — scanned/total-work
   caps win over the synthetic `INJECTED_PERF07F_CANDIDATE` failure; with
   generous limits the saved candidate error surfaces; hook removal yields the
   complete response.
7. `perf07f_x04_cancel_poll_and_unwind` — exhaustive measured cancellation sweep
   for positional count, Docs count, a masked frequency corpus and the warm
   Top-K arm, with ordinal `P+1` success.
8. `perf07f_q01_dispatch_and_low_hit_structural_guards` — CountOnly admission for
   `p`/`d`, cursor-continuation refusal, K = 256/257 below-guard rows (no probe,
   no execution work), and Boolean CountOnly on the existing visitor.
9. `perf07f_q02_warm_topk_masked_full_responses` — warm Legacy run then a
   streamed NoScores request equals the forced-materialized control on total,
   keys, score bits, fields and cursor presence, with one F admission, zero
   materialized leaf entries, 257 physical rows, bounded blocks and tail
   callbacks.
10. `perf07f_q03_duplicates_ties_missing_and_owned_fallback` — stable ties vs the
    owned-key control, missing/null ranks, and Prefilter vs ExactSet agreement.
11. `perf07f_q04_multisegment_failure_and_recovery` — tight-cap failure with no
    partial response, same-owner recovery, and eager/streamed identity agreement.
12. `perf07f_q05_pit_demand_and_sibling_preservation` — held PIT unchanged across
    a new generation, fresh snapshot sees the insert, CountOnly for p/f/d, true
    Docs Legacy capability error, and cursor continuation.

Plus shared `cfg(test)` fixtures in `search/perf07f_support.rs` (all nine
families, boundary corpus, masks, streaming corpus, corruption helper,
`topk_cancel_sweep`).

## Explicit deviations from the frozen plan (recorded under D25/D04)

1. **Integration and remote bodies are not implemented.** The plan's
   `tests/common/perf07f.rs`, `perf07f_i01_real_fs_bounded_execution_lifecycle`
   and `perf07f_rf01_real_rustfs_bounded_execution_lifecycle`, together with the
   fixed 48-request / 1260-hit-check / 32-token / 4-capability-error / 1
   stale-PIT schedule and the provider-counter pairs, do **not** exist. The
   LOCAL_READY and REMOTE_READY predicates are therefore false, T03/T04–T06 were
   not run, and no RustFS session was started.
2. **X03 uses the public request path rather than the private
   `collect_strict_term_ordinal_body` paired-fault table.** The essential
   invariant (primary limits and cancellation win over the tentative candidate
   error, and healthy recovery works) is exercised; the literal PF01–PF08 limit
   numbers from §5.5 (which exclude preparation) are not reproduced literally, and
   the candidate-byte refusal row (cap 32896 → `(32896, 33930)`) is not
   reproduced.
3. **X02 covers the count arm and G_entry literals but not the strict
   private-evaluator byte rows** ((507,508)/(1131,1132)/(1963,1964)) or the
   odd/incoming-300 ordered multi-segment collector seam, because those need
   either a private prepared-statistics fixture or a deliberately ordered
   multi-segment manifest that was not constructed.
4. **Q03/Q04/Q05 are reduced.** The forced hash collision, the duplicate that
   would otherwise lose Top-K, the ExactSet B3 refusal, the mixed ready/fallback
   segment pair, the G2 old-dead-id corpus and the 48-request bundle are not
   exercised. Q04's corpus is a single segment, so "later segment never opened
   after an earlier failure" is not directly observed.
5. **R03 contention and poison rows are not exercised** (capacity refusal,
   eviction, force-validation, zero account and cold/warm/consumed/interrupted
   histories are).
6. **X04's poll-parity comparison** asserts bounded `0 < P ≤ 4096`, that every
   ordinal `1..=P` returns `Cancelled`, and that `P+1` succeeds — for both arms —
   but does not compare every ordinal against an independently measured forced
   materialized poll count.

These are scoped gaps, not waivers: the plan does not authorize marking F DONE
with them open.

## Source audit

- Fixed 128-row blocks with safe zero initialization; no `MaybeUninit`, no
  `unsafe`, no new allocation proportional to `M` on the admitted paths.
- One execution traversal per admitted segment; no second decoder, no recovery
  pass, no re-sort, no membership lookup on the strict path.
- `Charge`s / ledger entries remain authoritative for `M`; every admission is
  checked and released through the existing RAII ledger.
- Probes never initialize, wait, poll cancellation or publish an error; a miss is
  always an admission miss.
- `perf07f_observation`, `ForceMaterializedGuard`, `CandidateFaultGuard` and the
  synthetic candidate detail are `cfg(test)`-only.
