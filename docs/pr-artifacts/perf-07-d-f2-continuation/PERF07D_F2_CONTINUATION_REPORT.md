# PERF-07-D-F2 continuation execution report

- CONTINUE_BASE: `045529fb6382db4884f9a5f5e80f3d6203d14624`
- CONTINUE_TESTED: `52256a96070d7d81563d3b2ad4875261d98db18c` (tree `ebda92b1aa8c49273f4f3e44067ee311d5c9ba47`)
- H_CONTINUE: docs-only successor; recorded in terminal receipt/PR body.

## Completed in this continuation
- Q01 now captures actual per-request work: Legacy positive rows require real IDF/scorer work; every NoScores/CountOnly request requires the seven-zero tuple.
- Q05 now builds the prescribed real two-field schema/12-document fixture and prints actual P values (`NoScores=42`, `CountOnly=33`).
- Q06 removes the duplicate detached absent recovery, adds callback/selected-key non-access checks to the fresh corrupt-P cap owner, and proves positive positional reads/bytes for cold and warm phrase execution.
- Q07 adds direct LexicalSearcher, two-page TypedSearcher, and exact/over-limit `select_keys` sibling controls.
- Preserved Q03 z/z literals, X01 scope isolation, Q06 cap owner, B02 11-call token wiring, S01, lock repair and production code.

## Executed final local gates on CONTINUE_TESTED
- D 16/16 serial and parallel; B/C 20/20 and 14/14.
- Physical 18/18; I01 47/73/15/stale1.
- RustFS 5/5; RF01 39/27/5/stale1/provider pairs 1→1,2→2,1→1; B1 1/1.
- QA01–QA18 PASS, including QA18 and probe-msrv.
- Coverage: Lines 94.14% default / 93.78% all features; branches unmeasured.

## Remaining incomplete required rows
- X01 exact generic 9/384 cap and direct move-pointer/capacity proof.
- Q02 B1 ResourceBudget sticky refusal/healthy-owner pair (the 24th search pair).
- Q07 real normless unrelated-corruption triple (the 3 real-byte calls).
- Full I01 fixed page-schedule/g3 lifecycle/checked teardown.
- Full RF01 Legacy/CountOnly/token oracles.

## Status
`PERF07_D_F2_BLOCKED`: all executed local gates pass, but the specific required rows above remain incomplete. No production change from CONTINUE_BASE; the canonical lock is unchanged. No timing claim.
