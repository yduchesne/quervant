# D03-F6 QA routing and CI

Canonical classification uses current main `f2c5a244…` and
`git merge-tree --write-tree "$PR_BASE" HEAD`; the merged tree differs only in
`docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (blob `6b0224e0…`). Synthetic parents
`[PR_BASE, HEAD_TO_CLASSIFY]`; expected/required `scope=FULL`, `reason=OTHER_PATHS`.
Hosted requires the seven selected jobs, FULL scope, workspace and Distributed ≥85%,
D02 10/25, D03 6/20, `QA_GATE_PASS scope=FULL`.
