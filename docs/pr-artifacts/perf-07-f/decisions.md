# PERF-07-F — decision register

## Current disposition

**SOURCE_IMPLEMENTED_VERIFICATION_PENDING.** The current reconciliation is D27
below. Earlier rows are historical events and claims; their PASS/completion/CI
language does not qualify the repaired source or supersede the current ledgers.
The exact original register is preserved in [history](history/README.md).

## Historical entries as published before the current repair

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
| D14 | I01, RF01 and the literal §5.3/§5.5 rows were initially left unimplemented | Finished them: `tests/common/perf07f.rs`, `perf07f_i01...`, `perf07f_rf01...`, the strict entry/byte thresholds (including the `G_entry=300` variants), the `N != M` fixture, the dense peak and the PF01–PF08 paired-fault schedule plus the real candidate-byte refusal. |
| D04 | Private-state inspection from sibling test modules | Added `SegmentReader::open_with_test_access_budget`, `CandidateBudget::global_bytes` and `MixedWorkMeter::scanned_used` as `cfg(test)`-only accessors. No production behaviour or public API change. |
| D13 | Compile/lint defects in the new bodies | Fixed in scope (borrow lifetimes, `Copy` limits, `eq_op` constant assertions, unused bindings) and re-ran the focused checks. |
| D19 | Port selection for the pinned session | 19007 was free; used it consistently and recorded it in the session topology. |
| D20 | Pinned service startup | Healthy on the first probe in both sessions. |
| D21 | Container cleanup | `podman rm --force --volumes` by exact ID, then a responsive-runtime full-ID listing proving that exact ID is absent; `cleanup_failed=0`. |
| D22 | Docs/evidence updated after the terminal gates | The follow-up commit touches only Markdown under `docs/`; it is mapped to TESTED_F `30aa950`, not presented as a new tested source commit. |
| D14 | Three acceptance rows were reported as residual rather than completed: Q03 forced collision, R03 contention/poison and X04 measured parity | Completed all three under the existing design: test-only fingerprint-override and lock-hold/lock-poison seams, forced-collision identity comparison through the F path, B/B3 contention and poison histories with canonical-diagnosis assertions, and full bounded-vs-materialized cancellation parity at every ordinal. |
| D22 | Evidence updated after the terminal gates | The follow-up commit touches only Markdown under `docs/`; it is mapped to TESTED_F `7d6e563`, not presented as a new tested source commit. |
| D03 | An earlier docs-only `git add` accidentally staged an unrelated untracked file | Returned it to untracked and preserved its on-disk content. |
| D23 | CI pending after complete local work | Pushed `dev/perf-07-f` (PR #141) and reported the running head instead of waiting blindly; the run completed green. |
| D26 | All local, remote and hosted gates pass | Final status is `PERF07_F_COMPLETE_PENDING_REVIEW`. Source under test: TESTED_F `7d6e563` (tree `45c92c8`). Hosted Rust CI run `46965238481` on head `4512336` passed `rust` (24m34s), `msrv` (7m38s), `rustfs` (3m4s), `benchmark-adapter-contract` (1m33s) and `python-benchmark-framework` (2m49s). Remaining action is independent review and merge. |

## D27 — current source and evidence reconciliation

The remaining prescribed assertion and experiment corrections were implemented
within the existing bounded-execution design. They include genuine route/proof
selection, actual accounting and work witnesses, held prepared-input reuse,
independent complete response oracles, and same-owner recovery. Their current
focused and terminal outcomes must be recorded against the integrated source;
this entry claims no execution PASS.

The five old reports and all eleven old evidence files were archived exactly as of
`0a05d7ee4b2c0dd69577e2623a2ace898dafc66c`. Every extracted member was compared
byte-for-byte before removal of the old current-evidence copies. Checksums prove
preservation integrity; they do not repair missing qualification provenance.
Old coverage/service summaries and output excerpts remain historical unless
complete original receipts and equivalent input mappings are recovered.

Current README, report, 16-group checklist, command ledger, roadmap status and
architecture heading now distinguish implemented source from pending focused
and terminal verification. No historical SHA, percentage, hosted run or summary
is relabelled as a pass for the new repairs. No new CI polling, service execution,
coverage campaign or terminal QA was performed by this documentation operation.

## D28 — Reviewer fixes implemented and focused-tested

Source `4a2379c6c97c8a031e372b0734028fe026967236`, tree
`5e79789d204443f1e4c97f207dfcd4514b16ba2c`, passes all12 F bodies on
Rust1.85.0/default/serial and the production core library check. Qualified raw
receipts, the failed first attempt, its exact X03 setup-poll correction, and the
logger checks are preserved in `evidence/reviewer-focused-4a2379c.tar.gz`.
The source/design corrections are implemented; the new terminal QA, coverage,
real-Fs, RustFS, parallel/all-features and hosted-CI acceptance remain pending.
Successful verification checkpoints authorize continued execution; the separate
verification plan permits only its enumerated narrow repairs and stops unknown
semantic changes. These documentation/evidence changes do not modify tested Rust
or either runner.
