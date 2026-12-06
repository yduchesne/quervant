# D03-F5 QA routing and CI

Canonical synthetic `[BASE, TESTED_F5]` and `[BASE, FINAL_F5]` merges are classified with
F2-P §9.3, substituting F5 identities. Expected and required actual result:
`scope=FULL`, `reason=OTHER_PATHS`, exact tree, ordered parents `[BASE, HEAD]`.

Hosted qualification is pending until the single FINAL_F5 push. Required selected jobs:
`scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`. Acceptance requires FULL scope, workspace and
Distributed coverage ≥85%, D02 10/25, D03 6/20, and `QA_GATE_PASS scope=FULL`.
The actual run/head/merge/tree/parents/jobs are recorded in the PR comment; no status-only
follow-up commit is created.
