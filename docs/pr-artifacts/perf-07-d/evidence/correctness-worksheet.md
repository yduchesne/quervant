# PERF-07-D correctness worksheet

Base: `7918c9cffa46ad3d753f913ccd9d97daf6b3750a`, tree
`ac373d52af6b2794aca0509e25c41ccbf355c845`.

This worksheet was completed before executable demand behavior was changed. It
maps every invariant in the implementation plan to code locations and named
tests, and records the adversarial challenges that were checked against the
merged BASE_D source.

## Invariant map

| INV | Code location | Named tests |
|---|---|---|
| INV01 Legacy-preserving defaults | `contract/result.rs` (`QueryDemand` default), `contract/batch.rs` (`QueryRequest::new`), `search/unified.rs` (`UnifiedRequest::new`, all repository literals), `search/batch.rs` (`execute_slot` copies demand) | A01, A02, Q07, existing B/C/C2/C3 regressions, I01/RF01 Legacy controls |
| INV02 None scores + exact identity/projection | `search/execute.rs::evaluate_lexical_payload_with::<false>`, `visit_strict_term_payload_with::<false,false>`, `search/unified.rs` collectors | R01, Q01-Q03, B01, I01/RF01 |
| INV03 zero BM25 work in new modes | `search/score.rs::prepare_live_summary`, `PreparedExecutionStats::Unscored`, `perf07d_observation` | R01, Q01-Q08, positive Legacy controls |
| INV04 CountOnly exact total and shape | `search/unified.rs` CountOnly branch + existing `visit_lexical_membership_with` | Q01, Q04, Q05, B01/B02, I01/RF01 |
| INV05 strict NoScores cardinally proof | `search/score.rs::exact_term_doc_frequency`, split `strict_term_dispatch_eligible` | S01, Q02, X01 |
| INV06 complete required validation before candidates | unchanged `build_leaf_data` + both evaluators | X01, Q06, B regressions |
| INV07 C snapshot/PIT isolation | unchanged `index/snapshot.rs`, `segment/live_docs.rs`, PIT handling | Q02, Q08, I01/RF01, C regressions |
| INV08 demand-bound cursor identity | `search/unified_cursor.rs::fingerprint_for_demand`, `validate_cursor` scoring flag | A03, Q03, B02, I01/RF01 |
| INV09 budgets/cancellation/recovery | unchanged `MixedWorkMeter`, `CandidateBudget`, `SegmentCandidateLedger`; new-mode branch points | X01, Q05, Q06, B01/B02 |
| INV10 batch demand propagation/retention | `search/batch.rs::execute_slot`, existing response handoff | A02, B01/B02 |
| INV11 storage/codecs/publication unchanged | diff scope only: contract/search/docs/tests | Diff checks, real reopen/compaction, E/F deferred |
| INV12 real operation counters | `search/score.rs::perf07d_observation`, existing IDF/C3 observations, existing route/callback/B/C observations | R01, Q01-Q08, S01, X01, B01/B02 |

## Adversarial challenges and dispositions

| Challenge | Confirmation |
|---|---|
| NoScores returns `None` while still scoring internally | The unscored evaluator has `SCORES = false`; the scoring phase is compile-time absent, and R01/Q01 assert the complete seven-element `score_activity` tuple is zero plus `strict_df_calls` only where eligible. |
| NoScores silently disables the strict ordinal path | `strict_term_dispatch_eligible` keeps every static prerequisite and uses the separate exact effective-live term count for `M > K+1`; Q02 proves eligible strict routing and generic fallback. |
| Physical dictionary df is used after a delete mask | Helper uses dictionary df only when C reports the segment all-live; otherwise it traverses postings and counts effective-live entries. Q02's delete/mask row proves `M=4` is not inferred from physical 10. |
| Cross-demand cursor reuse succeeds | `fingerprint_for_demand` domain-separates NoScores/CountOnly while leaving Legacy bytes identical; cursor shape validation also receives `scoring = Legacy && positive`. Q03/B02 assert `CursorSortMismatch`. |
| CountOnly reaches heap indexing with `K=0` | CountOnly branches before B1, heap/prefilter/audit construction, strict cardinality, candidate/key/sort work and cursor finalization. Q04/Q05 prove no hits/cursor and correct totals. |
| CountOnly stops at K or uses metadata df as total | The shared membership visitor callback always returns `Continue`; total increments per effective-live match. Q01/Q02/Q04 prove exact totals beyond K. |
| Batch drops demand or invents scores | `execute_slot` copies `query.demand`; f64→f32 mapping preserves `None`. B01/B02 assert slot-local behavior and exact retained bytes. |
| Norm validation is accidentally weakened | Reader open/validation remains unchanged. Q07 uses a feature/section-consistent legacy fixture and a real malformed-32-document fixture to prove new modes skip only search-side BM25 reconstruction, not admission. |
| Later corruption is hidden behind an earlier key/projection error | Both evaluators fully validate the queried posting stream before callbacks; X01/Q06 place late corruption before a failing key/projection. |
| Legacy poll/error ordering changed | Legacy wrappers delegate to const `true` paths with the original statement order; Legacy fingerprints unchanged; existing B/C/C2/C3 tests remain untouched. |

No counterexample outside the matrix was found. The design fits the current
storage, snapshot and sibling contracts without a new cache, codec, provider or
publication change.
