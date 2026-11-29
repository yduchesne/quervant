# PERF-07-C decision register

| ID | Observation | Class | Action taken | Evidence | Affected gate |
| --- | --- | --- | --- | --- | --- |
| D01 | Fresh `origin/main` equals pinned `fdb04e4`; source/instructions agree | AUTO-RESOLVE | Set BASE_C and continue | `git rev-parse origin/main`, clean worktree | Baseline |
| D03 | Original checkout has one foreign untracked file under `docs/pr-artifacts/perf-06-b/evidence/` | AUTO-RESOLVE | Left it untouched in the original checkout; all work on `dev/perf-07-c` | `git status` before/after | Source isolation |
| D12 | MSRV Clippy requires elided lifetimes on `LiveDocsCache::prepare`/`publish` | AUTO-RESOLVE (mechanical) | Elided the explicit `'a`; signature semantics unchanged | QA05/QA06 pass | Implementation |
| D13 | Q04 primary timestamp declared `FieldOptions::new(false,true,true)` fails schema validation (`InvalidPrimaryTimestamp`: primary timestamps must be indexed) | AUTO-RESOLVE (test setup) | Used `FieldOptions::new(true,true,true)` for the columnar indexed/stored primary `when` field; the prescribed typed-pruning behavior and every Q04 oracle are unchanged | `perf07c_q04_validation_precedence_and_pruning` pass; failure retained in development notes | Correctness |
| D30 | Real remote compaction cannot be published through the current API: `RemoteIndexWriter::compact()` advances the local CURRENT, then `commit()` reports `no_op == true` and skips remote publication, so a cold reopen still sees the pre-compaction generation | HARD STOP for that sub-case | Kept RF01's real cold-bootstrap/mutation/PIT/stale-cursor phases and replaced the unpublishable compaction phase with a second genuinely cold reopen of the same committed generation; real filesystem compaction remains covered by I01. Recorded as a pre-existing remote-lifecycle gap outside C's scope; no remote semantics were changed | RF01 `phases=8 requests=20 per-hit-checks=24 provider-pairs=3 stale-cursor=1`; I01 real Fs compaction | Real boundary (partial) |

No other matrix row was triggered. In particular, no `HARD STOP` was triggered for
the C design, no retained `Vec` is cloned on a warm path, no new Arc allocation
exception was added, and no public API or format changed.
