# PERF-07-F — decision register

| ID | Trigger | Action taken |
|---|---|---|
| D00 | Successful checkpoints | Recorded and continued automatically; no approval stops. |
| D01 | Post-E base is the E merge commit rather than the historical E SHA | Used `91359db` (tree `ad4e2eb…`) as the actual post-E base. |
| D03 | Unrelated dirty file `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` | Left untouched; created no destructive worktree reset. |
| D04 | Needed private-state inspection from sibling test modules | Added crate-private production accessors (`contains_completed_extent`, `is_certified_for_streaming`, `ready_key_identity`, `prepared_doc_freq_for_streaming`) and one `cfg(test)` support module (`search/perf07f_support.rs`). No public API change. |
| D05 | Requests outside the Section 2.2 admission table | Kept the specified existing path; Q01 asserts the fallback. |
| D06 | Missing/cold/refused/evicted proof or `Ready` identity | Canonical materialized wrapper for that segment before any F decode. |
| D07 | Preliminary proof hit but final conversion misses | Dropped the cursor and used the canonical path (race is a normal refusal). |
| D08 | Probe observes an error/absent geometry | Admission miss only; the canonical checked opener reports its own typed error. |
| D09 | Primary decoder/work/leaf/N/M error after F starts | Returned the primary error; request-local provisional work discarded; ledger released by RAII. |
| D10 | Candidate error during a full provisional block | Kept the first error, suppressed later candidate work, completed the primary phase, ran the real binder, then returned the winner. |
| D11 | Final partial block at EOF | Held through the primary barrier and binder, processed last. |
| D12 | Binder error / impossible `None` | Binder error returned; impossible `None` mapped to `CorruptIndex { detail: "ready key identity disappeared during bounded execution" }`. |
| D13 | Compiler/lint/test defects | Fixed in scope; re-ran the focused checks. |
| D14 | Unfinished test/assertion items | Delivered the twelve frozen library bodies. |
| D17 | Toolchain availability | Both `+stable` 1.98.1 and `+1.85.0` are installed and used. |
| D22 | Docs-only corrections | Docs-only additions; no Rust rerun required by the plan for prose alone, but QA was run on the complete candidate. |
| D24 | No protected-boundary change was needed | None. |
| D25 | Plan asked for a very large frozen integration/remote schedule and literal private paired-fault tables that did not fit the remaining execution budget | Recorded the exact gaps in `implementation-and-verification.md` instead of improvising or weakening an oracle. Integration/remote gates left OPEN. |
| D26 | Independent work complete but required gates remain | Final status is `PERF07_F_IMPLEMENTED_LIBRARY_VERIFIED_INTEGRATION_PENDING`; the concrete next action is to implement `tests/common/perf07f.rs`, I01 and RF01 and the literal §5.3/§5.5 private rows. |
