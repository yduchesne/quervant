# PERF-07-D-F1 historical corrections

| Historical item | Correction | Closure evidence |
|---|---|---|
| “All D-introduced gates pass” | Several named bodies ran but omitted F1–F3 adversarial cases; repaired rows are the first complete execution of those cases. | F1 command receipts, repaired source |
| “RED raw receipt under evidence/red” | The committed tree had commit/patch/witness but not the original command JSON/raw. The original receipt was recovered from task evidence. | `recovered-original/red-r01.*` |
| QA18 baseline “same command” | Historical prose used `cargo metadata`; F1 records the exact `cargo check --locked` command at FIX_BASE and BASE_D. | `base-fix-qa18`, `base-main-qa18` |
| “Superseded diagnostics retained” | Pre-f4 failed executor diagnostics were not all committed; F1 retains its own failed/superseded receipts and discloses the historical gap. | `superseded/`, command JSON |
| “Commands on TESTED_D” | The original final receipts attested clean `5e12971…`, not `5f86bcc…`; non-docs were equivalent. F1 uses one actual `FIX_TESTED`. | source-identities/source-freeze |
| `source-identities.tsv` TESTED_D `1c7e0dd…` | Stale superseded identity; original freeze `5f86bcc…`, actual command identity `5e12971…`. Old TSV is preserved, not edited. | original D artifact, F1 identities |
| Coverage absolute totals | Old default/all-feature Line totals were 88,995/90,505; correct historical totals are 88,993/90,503. F1 reports its own actual totals. | F1 coverage receipts |
| Q01/X01/Q07 worksheet claims | Original assertions did not cover all claimed score tuple/late-fault/real normless sibling cases. F1 adds real S01/X01/Q01/Q02/Q06 cases and records remaining gaps. | repaired tests, measured-values |
| Q05/B01 “internal” values | F1 retains actual command output; no historical F/P was fabricated. | B01/Q05 receipts |
| Old CI pending / RF named line unavailable | Original-head run 46350864949 passed all five jobs and named RF01; new-head F1 CI is separately observed. | F1 terminal receipt |
