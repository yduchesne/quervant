# D03-F3 QA routing and CI

## Tested classification

Canonical synthetic merge `[BASE, TESTED_F3]`:

- Fixture commit: `d974326f3daa4cb989394ee29a2c59e76f33e58e`, tree `63a6b5cb783e926b001ff14a1e6eed89dfdf91f0`, ordered parents `[8d8e395…, 86f1309…]`.
- Classifier: `python3 tests/qa/classify.py --root <fixture> --event-name pull_request --event-path f3-event-tested.json --expected-head d974326…`.
- Exit: 0. **`scope=FULL`, `reason=OTHER_PATHS`.**
- Delta includes production `control/driver.rs`, tests, fixture and the D03 doc; no classifier/CI change.

## Final classification

The evidence-only FINAL commit adds exactly the seven Markdown files under
`docs/pr-artifacts/d03-coordinator-placement/f3/`; the complete TESTED_F3 → FINAL_F3 diff is
those seven `A` entries. A synthetic merge with ordered parents `[BASE, FINAL_F3]` and the
exact FINAL tree was classified before push:

- Classifier exit: 0.
- **`scope=FULL`, `reason=OTHER_PATHS`.**
- Ordered parents verified `[BASE, FINAL_F3]`; fixture tree equals the FINAL tree.
- No classifier or CI file is modified by this evidence commit.

## Hosted qualification

Hosted qualification is **pending** until the single FINAL_F3 push. Required selected jobs:
`scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`. Acceptance requires actual FULL scope, both real
validators (`D02 10/25`, `D03 6/20`), workspace and Distributed coverage ≥85%, and
`QA_GATE_PASS scope=FULL`. Actual run id, head SHA and job conclusions are recorded in the
PR comment after the run; no status-only follow-up commit is created.
