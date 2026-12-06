# D03-F6 QA routing and CI

Canonical classification uses actual current main `f2c5a244…` and
`git merge-tree --write-tree "$PR_BASE" HEAD`; the merged tree differs from the branch
tree only in `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (blob `6b0224e0…`). The synthetic
fixture has ordered parents `[PR_BASE, HEAD_TO_CLASSIFY]` and is classified with the
existing `tests/qa/classify.py`; expected/required `scope=FULL`, `reason=OTHER_PATHS`.

Hosted qualification is pending the FINAL_F6 push. Required selected jobs: `scope`,
`workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`; acceptance requires FULL scope, workspace and
Distributed coverage ≥85%, D02 10/25, D03 6/20, and `QA_GATE_PASS scope=FULL`.
Actual run/head/merge/tree/parents/jobs are recorded in the PR comment.
