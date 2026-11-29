# PERF-07-C-F1 correctness worksheet

Starting identities: FIX_BASE `564c2d1d54d84bcf33638018f8eec5804f423967`
(tree `cfbd5e07461eac1536c12062b748884eaee2253b`), fresh main/BASE_C
`fdb04e41077feb9151e9dfb335297d2d25ef9dfc`.

| Invariant | Contract | Prescribed source/test edit | Counterexample rejected | Evidence |
| --- | --- | --- | --- | --- |
| INV-01 | Executable production behavior unchanged by F1. | Only the two `live_docs.rs` comment passages; all other edits inside existing test bodies/helpers. No R08/R07 test logic change. | A production diff touching `prepare`/`publish`/builders/consumers or R08 helpers. | FIX_BASE→FIX_TESTED diff; QA03–QA06, QA07–QA10. |
| INV-02 | Bad guard/index preserves exact error, zero C work, unchanged metadata. | R03: capture `metadata_used()` before each of the three rejected calls in both regimes, assert after. | Baseline-after sampling that cannot prove preservation; a leak that only after/after sees. | `f1-r03` six before/after checks. |
| INV-03 | Actual measured capacities/charges; each R04 owner releases to zero. | R04 setup and B0–B4 diagnostics; R09 two finalizer records; R05 encoded-reader record. | Invented `ceil(N/8)`, hard-coded 9, post-drop usage nonzero. | `f1-r04`, `f1-r05`, `f1-r09` raw records. |
| INV-04 | Every first/warm/forced consumer has complete prescribed results and routes. | Q01 K warm/forced enum equality; B literal scores/projection/identity + route pair per attempt; U/P/U-T route pair per attempt; PIT literal old keys and full-response repeats. Q04 P4 hits/generation/view. | Later attempt returns wrong enum/keys; consistent wrong batch score/projection; unobserved route change; pruned success with stray hits. | `f1-q01`, `f1-q04`, `f1-c-serial`. |
| INV-05 | Pagination terminates on a literal page bound and validates every cursor field. | I01/RF01 walkers: `expected_pages` from literal rows, per-page key slice, cursor binding/last key/last sort/last score, `checked_cursors` 12/4. | Unbounded cursor loop; wrong tie-break/binding with same rows. | `f1-physical`, `f1-rustfs-c`. |
| INV-06 | Fresh RustFS opener reads one compacted segment in remote g4; rows/scores and held g1 PIT correct. | RF01 g2 local compact g3 (`!no_op`, merged2, one segment), absent-key tombstone, remote publish g4 (`!no_op`, 0 docs/segments), cold open g4 one segment/3 docs. | Delivered unchanged-g2 second reopen; no-op compaction; local-only publication. | `f1-rustfs-c` RF01 receipts. |
| INV-07 | Provider reuse pairs and retained-memory values are actual reported numbers. | RF01 prints p1→p2, p3→p4, p6→p7; R04/R05/R09 print measured values. | `provider-pairs=3` with no numbers; inferred capacities. | RF01 receipt; nine diagnostic lines. |
| INV-08 | Source-linked compiler output identifies the exact binary for controls and isolated R07. | Recover original `build2.json` or rerun the affected control; fresh R07 build/run with argv in receipt. | `build.json`/`target` substituted for `build2.json`/`target2`; missing argv. | Recovery JSON; `f1-r07-build`/`f1-r07-run`. |
| INV-09 | Historical RED source inspectable; witness matches delivered/final. | Archive raw commit/patch/source, reconstruct tree with task index, compare marked fragments. | Recreated RED commit; equality claimed from current test alone. | `evidence/original-red/`. |
| INV-10 | Coverage fields and completion states say exactly what the evidence proves. | Header-aware parser; corrected historical 94.01/93.64 lines, branches unmeasured; roadmap conditional D wording. | Calling regions/functions lines or branches. | `f1-coverage-summary`; report/roadmap/PR. |

No new test inventory is created. The eight allowed bodies are R03/R04/R05/R09/Q01/Q04/I01/RF01;
the two C helpers are `i01_walk` and `perf07c_rf01_walk`. R01 and the four B marked
regions remain byte-identical.
