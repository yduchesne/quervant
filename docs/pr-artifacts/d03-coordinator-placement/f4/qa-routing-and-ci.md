# D03-F4 QA routing and CI

## Tested classification

Canonical synthetic merge `[BASE, TESTED_F4]` is classified after the evidence commit,
using the exact F2-P §9.3 procedure with F4 identifiers. Expected actual result:
`scope=FULL`, `reason=OTHER_PATHS`, ordered parents `[BASE, FINAL_F4]`, fixture tree equal
to the FINAL tree. No classifier or CI file is changed.

## Hosted qualification

Hosted qualification is **pending** until the single FINAL_F4 push. Required selected jobs:
`scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`. Acceptance requires FULL scope, workspace and
Distributed coverage ≥85%, D02 10/25, D03 6/20, and `QA_GATE_PASS scope=FULL`.
Actual run id, head SHA, merge SHA/tree/parents and job conclusions are recorded in the
PR comment; no status-only follow-up commit is created.
