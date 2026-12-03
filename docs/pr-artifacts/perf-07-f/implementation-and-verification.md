# PERF-07-F — implementation and verification

Execution contract: `/mnt/c/Users/yduchesne/Downloads/PERF07F_DETAILED_IMPLEMENTATION_PLAN.md`.

## Base and candidate

- Repository: `quervant`, branch `dev/perf-07-f`.
- Base: `91359dbabbb4d815920fb9c1d3d6308fe91eddcf` (tree
  `ad4e2eb49529eb2936b1ab0d80fdf4ae1352263c`), the merge commit of PR #140
  (PERF-07-E). This is the assumed post-E source baseline (D01).
- **Current candidate HEAD = `7b1f7d5480f3e10426b8fa39920848651cb60f65`** (tree
  `03bdf801b1d327ac56ae2ef7b9e6b108df9ee07e`). This is a work-in-progress continuation candidate, not a frozen
  acceptance identity: 14 of the 16 continuation ledger groups remain PARTIAL. Every terminal gate ran on this
  frozen candidate with a clean tracked worktree (the only untracked file is the
  unrelated `perf-06-b` evidence, preserved on disk and removed from tracking).
  Previous candidates `30aa950`, `7d6e563` and `1bcf281` are superseded.
- Pre-existing unrelated untracked file left untouched:
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` (D03).
- The later evidence/report commit that updates this document changes only
  Markdown under `docs/`; it is mapped to the tested source identity above (D22)
  and was not re-qualified as new source.
- The unrelated untracked file `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  was accidentally staged by an earlier docs-only `git add`; it was returned to
  untracked and its on-disk content is preserved (D03).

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

## Real-boundary acceptance (now implemented and passing)

- `tests/common/perf07f.rs` holds the fixed corpus, an independent literal oracle
  (document rules, ascending-rank sequences and the BM25 expression) and the
  frozen twelve-request V01–V12 bundle plus the E01 capability rejection.
- `perf07f_i01_real_fs_bounded_execution_lifecycle` (T03) runs the real
  `FsDirectory` lifecycle G1 → mutate → G2 → compress → G3 → ordinary no-op
  commit, keeps the original PIT alive, rejects the stale G1 token, replays the
  held view, verifies the original immutable objects stay byte-identical and
  removes only its task root. Printed summary: `PERF07F_I01_PASS successes=48
  hit_checks=1260 token_checks=32 capability_errors=4 stale_errors=1`.
- `perf07f_rf01_real_rustfs_bounded_execution_lifecycle` (T04) runs the same
  schedule over the real S3/RustFS production path with four absent task
  workspaces, the absent-key tombstone publication of the compacted state, and
  the provider segment-request pairs `(1,1)`, `(2,2)`, `(1,1)`. Printed summary:
  `PERF07F_RF01_PASS successes=48 hit_checks=1260 token_checks=32
  capability_errors=4 stale_errors=1 pairs=(1, 1),(2, 2),(1, 1)`.
- The literal §5.3 strict rows run through the private bounded evaluator:
  leaf/matched/scored entry and byte thresholds `(12,13)/(25,26)/(38,39)`,
  `(207,208)/(831,832)/(1663,1664)`, the `G_entry=300` variants
  `(507,508)/(1131,1132)/(1963,1964)`, scanned `(19,20)`, work `(52,53)`, the
  intermediate exact thresholds, the independent `P=20/M=13/N=30/work=70`
  fixture, and the dense tf=1 peak `work=771`, `scanned=257`, entries `771`,
  bytes `32896` with its one-under refusals.
- The literal §5.5 PF01–PF08 schedule runs through the private
  `collect_strict_term_ordinal_body` with a fresh zero-consumed execution meter:
  PF01 `(256,257)` with prior work 512, PF02 `(770,771)` with pre-N work 514,
  PF03 `(770,771)` at scored admission, PF04 `(32895,32896)` at scored
  admission, an exhaustive measured cancellation sweep in which every ordinal
  wins over the held candidate error, PF07 exact synthetic candidate error with
  later attempts suppressed, and PF08 full healthy recovery.
- The real (non-synthetic) candidate-byte refusal runs on a 257-row tf=1 corpus
  with 1024-byte keys, `K=100` and `Projection::Fields(vec![])`: the primary and
  binder succeed, 30 candidate attempts occur, 29 are admitted holding 32799
  bytes and the 30th requests `ResourceLimit(32896, 33930)`. A scanned cap of
  256 and a byte cap of 32895 both win over that refusal, and a fixed
  1_000_000-byte cap recovers with `total_hits=257` and a 101-entry heap.

## The three acceptance rows closed on TESTED_F

1. **Q03 forced collision (through the F path).** A `cfg(test)`-only fingerprint
   override forces `doc-0019` and `doc-0018` to retain the same 64-bit prefilter
   while their bytes differ. The bounded producer is admitted
   (`topk_admissions == 1`, `materialized_leaf_entries == 0`), the
   `hash_collision_exact_checks` witness is positive (a full raw-key comparison
   really ran), both identities are kept and `total_hits` is the exact 20. The
   complete response equals the forced-materialized control, and the control also
   performs the exact comparison. Exact-duplicate handling is asserted through
   the same compact policy seam: an equal hash with different bytes is not a
   duplicate, and equal hash with equal bytes returns the exact
   `duplicate live document key across segments` diagnosis.
2. **R03 contention and poison histories.** The B (postings-validation) cache is
   exercised under a held lock and under a poisoned mutex: both are ordinary
   non-blocking admission misses for `prepared_doc_freq_for_streaming`, and the
   canonical materialized traversal still returns its authoritative 40-row
   result. The B3 fingerprint cache is exercised the same way: contention is a
   miss that leaves the `Ready` directory intact, and poison is a miss for
   `ready_key_identity` while the authoritative `bind_key_identity` reports the
   exact canonical diagnosis (`doc key identity` /
   `fingerprint cache lock poisoned`). The existing optional-table refusal row is
   retained.
3. **X04 measured cancellation parity.** The healthy bounded and
   forced-materialized cancellation counts are measured independently on the same
   warm, stable owner and request and required to be equal with `0 < P <= 4096`.
   The exact typed error and the stopping poll count are then compared at every
   ordinal `1..=P`, together with pre-cancel, ordinal `P + 1`, same-owner
   recovery, a full multi-block corpus (257), a partial-tail corpus (20), a
   masked `N != M` corpus (`P=20`, `M=13`, `N=30`) and both positional and true
   `Docs` CountOnly cases. Measured `P` (identical in both arms):
   `topk-full-block-257=536`, `topk-partial-tail-20=58`,
   `topk-masked-n-ne-m=72`, `count-positional=527`, `count-docs=783`.

All three additions are test-only: every new seam is `#[cfg(test)]` and the
production executor, readers and codecs are unchanged.

## Hosted CI

Earlier heads of this PR ran the full hosted Rust CI green (runs `46965238481` and
`47017912748`, all five jobs). CI for the current continuation candidate was not
polled after the latest push, per the delivery instruction; the last observed
hosted state is therefore reported as of `7b1f7d5`, not for this head. PR:
<https://github.com/yduchesne/quervant/pull/141>.

## Residual scope notes (not gate failures)

1. No timing, throughput, RSS or latency measurement exists. F is structural
   acceptance only; PERF-07-I owns performance qualification.
2. A genuinely live cross-segment duplicate cannot be produced by the supported
   writer (an existing key becomes a new version and the old one is dead), so the
   duplicate *rejection* assertion runs through the same compact policy seam used
   by the F candidate body rather than through a hand-corrupted manifest.
3. Cache contention/poison is injected with narrow `cfg(test)` lock helpers on a
   task-owned owner; it is not a real concurrent-writer stress campaign.
4. §6.3's reference ("materialized") arm shares the same prepared inputs and the
   same shared-handler candidate hook, so PF05/PF06 phase-labelled poll ordinals are
   covered by the exhaustive X04 paired sweep rather than duplicated in that arm.
5. A genuinely live cross-segment duplicate cannot be produced by the supported
   writer, so §7.3's duplicate-loser row seeds the real candidate handler over valid
   immutable bytes (documented as an incoming-retention seam).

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
