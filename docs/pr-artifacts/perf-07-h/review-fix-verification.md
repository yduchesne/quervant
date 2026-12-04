# PERF-07-H reviewer-fix verification and closeout

**Disposition: `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`.** CI is
`CI_UNOBSERVED`. No merge, timing or cross-engine claim is made.

## Identities

| Name | Commit | Tree |
| --- | --- | --- |
| BASE_H | `5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47` | `53c78600b4304105b551e956e41176d22c9683b3` |
| HISTORICAL_H | `9009563ca8ed86cd3347820b88ba1337832c4e57` | `7ec2c3274b9c286ba59e9846c344f88a7389e7a3` |
| REVIEWED_H | `ea0bd812d46335e2ff76a8e0de06d368aa5a36eb` | `a37bae989ccf33d9e5baf20469f0e719b7df9f15` |
| FIX_SOURCE (direct child of REVIEWED_H) | `6c8faaab660b9a7bf7e5d5ff94749ea9e10f3c70` | `b149639041dbd9f3f7784175014a6e360f04b76e` |
| START (fetched `origin/dev/perf-07-h` tip) | `db24d6cd2d43cc12500c6ab7a11af9bca194e9be` | `2651dd2b276355a71d06a06d2ef49f677f059216` |
| TESTED | `db24d6cd2d43cc12500c6ab7a11af9bca194e9be` | `2651dd2b276355a71d06a06d2ef49f677f059216` |
| FINAL (original evidence publication) | `203c4a7d77251eb8f191b45baa9fc0fe4ed1c7ff` | `f073718d49163f4f0ccd8a17a8f424e48ac2e411` |

`FIX_SOURCE -> START` contains only `docs/pr-artifacts/perf-07-h/reviewer-fix-verification-plan.md`
(D02 reporting-only). No narrow executable repair was required: every focused
check passed unchanged on START.

## Preflight and historical archive

The §5 preflight subshell exited 0 (ancestry, FIX_SOURCE parent/tree, START,
clean worktree). The historical archive
`perf07h-evidence.tar.gz` remained byte-identical:
`d562af0ffe5c720a1f8f871b894d5b249fb34d36dd22c0a4e20b922adadc225a`; its exact
301 regular members match `members.txt` and all 301 `members.sha256` checks pass
on a fresh extraction (blob `196e9970371d3d5500a568f9b1be372342a502cb`).

## Readiness evidence

The last focused gate ended at 04:15:43 UTC on December 4, 2026
(`focused-001/RF-LIST/end.utc`). The first terminal gate started 29 seconds
later at 04:16:12 UTC (`terminal-001/QA01/start.utc`). The archive establishes
that focused execution finished before terminal QA began. Its `readiness.md`
records the source identities and final disposition. A contemporaneous
`READY_LOCAL` decision for the predicates in §5 of the verification plan is
missing from the retained evidence. The local runtime results stand on the
individual gate receipts.

## A01–A15 acceptance map

For A01–A12, the focused runs are recorded in `focused-001/H-SERIAL/output.log`
and `focused-001/H-PARALLEL/output.log`. The terminal workspace runs include
each named test in `terminal-001/QA07/output.log` and
`terminal-001/QA08/output.log`. A13 adds the filesystem run. A14 records the
real-service execution. The checklist gives the applicable members for each
phase and the archive that owns them. [Implementation checklist](implementation-checklist.tsv)

| ID | Source inspected | Test or evidence location | Result |
| --- | --- | --- | --- |
| A01 B01/B02 | 27 geometry cells; B02.3 measured-capacity branch; B02.5 real entry/allocation ceilings; B02.6 fresh UTF-8/state/ordinal/offset/STORED corruption with armed-fault consumption, charge release and recovery; nested/worker isolation | `perf07h_b01_geometry_binding_and_lifetime`, `perf07h_b02_optional_budget_validation_and_release` | PASS |
| A02 B03/Q02.6 | 80/79 actual boundary; long Single on a losing matched row reports the same 79/80 error on both arms; long MultiOne hits the real vector limit; dead/nonmatching-only long values disqualify the proof | `review_cases::losing_decode_errors` inside `perf07h_q02_threshold_ties_and_state_fallbacks`; `perf07h_b03_logical_decode_guard` | PASS |
| A03 Q01 | 2 demands × 2 field/direction combinations × K10/K100 on H512; H-on/H-off/materialized; 384 vs 512, 128 prunes, 1 rejected block; decoder/metadata/duplicate/scoring observations; reverse-sort zero-prune control | `review_cases::positive_pages` in `perf07h_q01_pruning_and_complete_response_parity` | PASS |
| A04 Q02.1–.5 | K/K+1 boundary, equal endpoint and byte-key tie-break, Missing/Null/Value classes, unsupported states, real two-segment classes and continuation | `perf07h_q02_threshold_ties_and_state_fallbacks` | PASS |
| A05 Q03 | Sparse 192 vs 256 / 64 prunes; committed masks 192/0, 254/62, dense 511; widths 31/128/1024; dead/unmatched ineligible states; sentinel compaction | `perf07h_q03_sparse_geometry_and_masks`; `review_cases::committed_mask`, `mask_accounting` | PASS |
| A06 Q04 | Losing duplicate errors, Linear/Prefilter/raw-key/ExactSet controls, forced collision, local-rank translation; Asc a-000001→a-000002 / B 129; Desc b-000000→b-000001 / B 0 | `perf07h_q04_duplicate_and_rank_space_preservation`; `review_cases::duplicate_controls` | PASS |
| A07 Q05 L01–L10 | §4 literal refusal table on both bounded arms plus real materialized control; incoming global 300 retained across primary Drop; L10 129/128 on each bounded arm with primary error winning | `perf07h_q05_resource_precedence_and_recovery` | PASS |
| A08 Q05 L11/L12 | Long-key 32896→33930 after 29 retained/32799; 1,000,000 bytes heap101/114231, IDs 27..127, page 127..28, cursor doc-0028/r000099, lookahead 27; short-key recovery page 127..118, cursor doc-0118/r000009, lookahead 117, heap 11/1265 | `perf07h_q05_resource_precedence_and_recovery`; `with_u257_recovery` | PASS |
| A09 Q06 | Healthy 526 polls, Decoder257 at 261, binder 525/526; targets 1..527 on both bounded arms and both demands; held-tail doc256 binder targets; nested unwind/worker isolation | `perf07h_q06_cancellation_binder_and_tail` | PASS |
| A10 Q07 D01–D06 | Cold/warm; real budget/allocate/retain refusals; B3 refused, B cold/evicted/contended; family/eager/materialized/legacy controls | `perf07h_q07_dispatch_refusals_and_siblings`; `review_cases::proof_refusals`, `legacy_interleaved`, `base_only_page` | PASS |
| A11 Q07 D07–D11 | Real cursor/stale binding, Boolean/phrase/multisort/relevance, empty/singleton, invalid demands, typed/geo, aggregation and three-slot batch | `perf07h_q07_dispatch_refusals_and_siblings`; `review_cases::demand_and_batch`; `verify_lifecycle_siblings` | PASS |
| A12 Q08 | Real writer G1→G2→compacted G3→no-op G3→held G1; ten requests; H-on/off; Legacy V01 stale-binding isolation; batch/count aggregation 512/505; original bytes and bounds backing | `perf07h_q08_snapshot_lifecycle_and_owner_reuse` | PASS |
| A13 compacted/I01 | Compacted K1 rank Desc: first doc-0382/r2116, next doc-0381/r2115; Q08 `pruned=128 ordinary_on=377 ordinary_off=505 total=505`; I01 real FsDirectory | `perf07h_q08_snapshot_lifecycle_and_owner_reuse`, `focused-001/H-FS/output.log`, `terminal-001/QA07/output.log` | PASS |
| A14 RF01 | Generation 4 compacted probe, held G1, original 40/360/36/1, pairs (1,1),(2,2),(1,1), stale delta 0, byte-identical objects, four workspaces, container absent | `remote-001/rustfs-terminal-20261204T050640Z-d3nKCf/T04.log`, `remote-001/rustfs-terminal-20261204T050640Z-d3nKCf/session.exit`, `remote-001/rustfs-terminal-20261204T050640Z-d3nKCf/cleanup-prove-absence.log` | PASS |
| A15 evidence | Historical coverage labels and current-source receipts, archive members and source equivalence | Historical archive `local/QA11/output.log` and `local/QA12/output.log`. Reviewer-fix archive `terminal-001/QA11/output.log` and `terminal-001/QA12/output.log`. See readiness limitation above. | PASS |

## Terminal results on TESTED

Focused: H-LIST 11; H-SERIAL 11/0; H-PARALLEL 11/0; REG-F 12/0; REG-G 10/0;
REG-B 20/0; F-LINT-S/M clean; RF compile/list one registered ignored body;
H-FS both markers.

Workspace: QA07/QA09 2895 passed, 0 failed, 16 ignored; QA08/QA10 2940 passed,
0 failed, 107 ignored; QA01–QA06 and QA13–QA15, QA17 exit 0 (QA17 108/0, five
fixture classifications CAPTURED/BUILD_REFUSED/RECORD_REFUSED/REPORT_REFUSED/
EMPTY_REPORT).

Coverage on the current source (correct labels):

| Regime | Regions | Functions | Lines |
| --- | --- | --- | --- |
| QA11 default | 94.90% | 89.43% | **94.66%** |
| QA12 all features | 94.64% | 89.26% | **94.34%** |

Historical archive labels: default Regions 94.84%, Functions 89.37%, Lines
94.61%; all features Regions 94.59%, Functions 89.20%, Lines 94.29%.

## Real service

Terminal session `rustfs-terminal-20261204T050640Z-d3nKCf`: T04 8 passed
(including `PERF07H_COMPACTED_PROBE_PASS generation=4 total=505
first=doc-0382:r2116 next=doc-0381:r2115` and `PERF07H_RF01_PASS …
pairs=(1,1),(2,2),(1,1)`), T05 1 passed, T06 7 passed, `session_exit=0`,
`cleanup_failed=0`, exact container `ef2658cc…` absent.

The same session recorded the two regression gates in
`remote-001/rustfs-terminal-20261204T050640Z-d3nKCf/T05.log` and
`remote-001/rustfs-terminal-20261204T050640Z-d3nKCf/T06.log`.

## Evidence archive

`evidence/review-fix-db24d6cd2d43.tar.gz`
(`589cd6dcc806abcef4f4f35579293001d0891ef2553ca40756d42077c920abe7`), 347
regular members. Fresh extraction verified all 347 against
`review-fix-db24d6cd2d43-members.sha256` (SHA-256
`1d6d3efcdd137e8393c4e9d18b1dc9aa82c7b5f53a675b0b5336a9a5ec803656`).
`evidence/SHA256SUMS` covers the historical archive, the reviewer-fix archive
and the reviewer-fix member manifest.
