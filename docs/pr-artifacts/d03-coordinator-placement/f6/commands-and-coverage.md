# D03-F6 closeout commands and coverage

> **HISTORICAL RECEIPTS — NOT CURRENT QUALIFICATION.** The figures and local receipts below apply only to the previous TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`. The new reviewer-authored source checkpoint is `f561bdde3289c8f0be2109ba46d8017805c84d4d`. Its local and hosted qualification is pending; do not infer readiness H or reuse the prior run as same-head acceptance. The reviewer cannot access the agent's local log bytes or run Rust/etcd in this environment. The original F6 plan and 220-case inventory are unchanged.

TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`, UTC 2026-12-06.

| Gate | Result |
|---|---|
| fmt / Clippy `-D warnings` / rustdoc | PASS |
| QA unittest | 108/108 |
| library tests | 302 passed |
| D03 real / D02 real | 6 passed / 10 passed |
| D02 validator | `D02_REAL_ETCD_GATE_PASS parents=10 children=25` |
| D03 validator | `D03_REAL_ETCD_GATE_PASS parents=6 members=20` |
| coverage | `COVERAGE_PASS package=quervant-distributed lines=14161 covered=13370 percent=94.4142` |
| closeout ledger | `D03_F6_CLOSEOUT_LEDGER_PASS cases=220 markers=216 reuse=4` |
| RFC3339 classifier (TESTED) | `scope=FULL`, `reason=OTHER_PATHS` |

## Receipts

- T2/final R06: `05e222c68ac6e811e1066274b0c1543363461e50ff057a4f6dcf9cef95ee30ca` (13 R06 markers, 3 reaps).
- R01 `f2a12145…`, R02 `82d113c1…`, R03 `de0778bb…`, R04 `f8dc1d68…`, R05 `f531d2bb…`, R06 `05e222c6…`.
- Coverage ordinary `da29baec…`, D02 `7ae484e8…`, D03 `3f980fe2…`, summary `57c4546b…`.
- Failed historical untrusted attempt: `3dee3c642fc406ce1b63430b7dd0898e5588db8431d07eee67f55ac4f612ee50` (`real2/d03_r06_scoped_mtls_rbac_and_wrong_cluster.log`), preserved.
- Ledger `case-ledger.tsv` SHA-256 `2b8c1c87d4a1a42b46e74db75fa90bff732e9143502b82431b13e2f052268690`; manifest `8c786923…0ce84`.

## Current execution receipt status

The prior `case-ledger.tsv` hash and checker line apply to the superseded transcription, not the corrected historical table or the new candidate. No current-source command, coverage, local gate, or checker PASS is asserted here. Fresh exact command/argv, UTC start/end, cwd, relevant environment, input SHA/tree, exit and tee exit, log size/full SHA-256, terminal profile hashes and counts are required for the next evidence-only commit. Preserve failed attempts separately. Retain the previous historical failure log with SHA `3dee3c642fc406ce1b63430b7dd0898e5588db8431d07eee67f55ac4f612ee50`; do not infer its cryptographic cause.
