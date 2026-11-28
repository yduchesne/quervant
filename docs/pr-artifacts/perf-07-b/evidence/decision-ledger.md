# PERF-07-B decision ledger

| Stage | Rule | Observation | Action |
| --- | --- | --- | --- |
| Admission (original plan) | D03 | Appendix A exit 3: one inter-item LF removed in `search/unified.rs` outside the five A-F1 bodies | STOP; preserved facts and requested the smallest amendment; no code written |
| Admission (A1) | A1-01 | revised checker exit 0 / PASS with one `A1-01` receipt | admitted `BASE_B 8a89fc6` |
| Baseline | A1-03.4 | five still-valid baseline receipts re-verified (argv, head/tree, clean source, exit 0, raw SHA+length vs original manifest) | adopted into `historical-admission/` |
| Baseline | A1-02 / D22 | corrected `--lib segment::tests::` selects 85 (83 exact-prefix names + 2 `storage::segment::tests::` substring collisions), all pass | recorded as `A1-R1`; exact-prefix set equals Appendix D exactly; no test renamed, no gate waived silently |
| RED | D13 | `5a625c8` exit 101, one selected failure, 1290 vs 0 after literal assertions | frozen; body SHA-256 `64aa93f8…` |
| Implementation | D12 | three self-inflicted mistakes fixed against the contract (missing DICTIONARY/POSTINGS in the base container, wrong `segment_doc_count` argument, P01 block placed outside `c2_physical_tests`) | corrected; no expected value changed |
| Formatting | D11 | `cargo fmt` re-wrapped one R01 assertion, breaking the frozen-witness rule | restored the RED bytes and added `#[rustfmt::skip]` to that witness only |
| Revalidation | D14 | TESTED moved `814f34b` → `140a20f` → `25649c4` | full §13.4 re-run on `25649c4`; earlier receipts marked superseded |
| Real service | D17 | pinned RustFS started on `127.0.0.1:19007`, healthy on first probe | ran the whole `pr15g_b_rustfs` target and the retained `perf06_b1_rustfs` body |
| Capacity | D08 | actual table capacity is exactly 64, charge 2048 bytes | certified-path gates closed on real admitted runs; no `ACTUAL_CAPACITY_EXCEEDS_ALLOWANCE` |

Rules not triggered: D02 (main did not advance), D07 fallbacks were exercised by
tests rather than hit in acceptance, D16 (no pre-existing failure found), D20
(no competing remote writes observed).
