# D03-F6 QA routing and CI

Canonical classification uses the **actual current main** `f2c5a244…` (guide-containing)
and `git merge-tree --write-tree "$PR_BASE" HEAD`, whose merged tree differs from the
branch tree only in `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (blob `6b0224e0…`).
The synthetic fixture has ordered parents `[PR_BASE, HEAD_TO_CLASSIFY]` and is classified
with the existing `tests/qa/classify.py`; expected and required `scope=FULL`,
`reason=OTHER_PATHS`. The tested and final merged-tree fixtures are recorded externally.

Hosted qualification is pending until the single FINAL_F6 push. Required selected jobs:
`scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`. Acceptance requires FULL scope, workspace and
Distributed coverage ≥85%, D02 10/25, D03 6/20, and `QA_GATE_PASS scope=FULL`.
Actual run/head/merge/tree/parents/jobs are recorded in the PR comment.
