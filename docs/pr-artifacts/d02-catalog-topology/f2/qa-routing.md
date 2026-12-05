# D02-F2 QA routing

- `classify.py`, `check_gate.py`, `.github/workflows/ci.yml` and the `etcd-catalog`
  guard/selection are unchanged; the whole PR remains FULL / OTHER_PATHS.
- Whole-PR synthetic merge at `TESTED_F2`: ordered parents `[1a9a3002ca9ee31bc34f386bad3137b7d4d5366d, 0358fb54ab6d21045b16c04a3392999230cdd5dc]`, tree
  `0def0dd90fa38b2778e367195da6ab5f440b3a02`; classifier exit 0, `scope=FULL`, reason `OTHER_PATHS`, 59 paths.
- `tests/qa/test_workflow.py` gained `D02RealRunnerValidationTests` (F-QA01-F-QA06)
  only; existing roster/guard/classifier tests are untouched and still pass (102 QA).
