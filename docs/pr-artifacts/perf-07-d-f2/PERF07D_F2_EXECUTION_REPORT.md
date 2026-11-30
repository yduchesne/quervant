# PERF-07-D-F2 execution report

- F2_BASE: `3a94d6abef12e1e1976d7b22521cf9cd39dd538b`
- F2_TESTED: `69d56ecf7dbc3fc50d0195cd8e8a616f5d439aac` (tree `4f3edd2f2456074868af40cc7aacef9d1e72f8d5`)
- H_F2: docs-only successor; recorded in terminal receipt/PR body.

## Completed
- Corrected Q03 tag-MIN index6 and tag-MAX index1 helper entries to `z` and asserted them.
- Isolated X01 late-corruption locals so scored/generic/shape rows use the three-live mask.
- Bound Q06 occurrence-cap primaries to fresh corrupted-P owners and asserted 30 positional varints/bytes plus no incomplete certificate/cache/callback.
- Reduced B02 to the saved first-page NoScores token and removed the redundant query.
- Preserved S01, lock repair, all production code and historical artifacts.

## Not completed
X01 exact generic 9/384 cap and direct move-pointer proof; Q02 B1 sticky ResourceBudget pair; Q05 two-field fixture and printed P; Q07 sibling/normless triple; full I01 fixed-page/lifecycle/teardown; RF01 Legacy/CountOnly/token completeness. Full QA01–QA18 and coverage were not rerun for F2.

## Status
`PERF07_D_F2_BLOCKED` because required local rows and the full final gate set remain incomplete. Focused D/B/C/physical/RustFS and QA03/QA18/probe-msrv pass. No production changes from F2_BASE.
