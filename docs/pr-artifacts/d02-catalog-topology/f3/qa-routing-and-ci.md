# D02-F3 QA routing and CI

- `classify.py`, `check_gate.py`, `.github/workflows/ci.yml`, the runner and
  `tests/qa/test_workflow.py` are **unchanged**; the QA suite still runs 102 tests.
- The whole-PR delta (BASE -> candidate) remains `FULL` / `OTHER_PATHS`; Q5 was
  repeated with a synthetic merge `[1a9a3002ca9ee31bc34f386bad3137b7d4d5366d, 546e915299f0e54d0e97762abf67e137c0e9fc48]`.
- Hosted: the current run on the pushed candidate is recorded in the PR
  description/comment. Hosted pass does **not** cure the blocked U04f subcase.
