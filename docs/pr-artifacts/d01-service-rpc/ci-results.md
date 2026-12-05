# D01 hosted CI results

Status: **pending**. This file is updated after the draft PR is opened and the selected
workflows are observed. Local acceptance is recorded in
`implementation-and-verification.md`.

## Required contexts

- Repository ruleset `24886640` requires the `rust` aggregator context.
- The canonical selector runs on `pull_request` for PR changes; the plan's Q05 simulation
  uses the repository's own `tests/qa/classify.py` against a synthetic merge commit whose
  parents are the actual base and the tested candidate.

## Local Q05 classification simulation

| Item | Value |
|---|---|
| Synthetic merge commit | `f3ddcc22f2b97c57f37d04c7884558993928b01d` (parents `42cee20…`, `9ede2e8…`; tree == tested tree) |
| Event | `pull_request`, base ref `main`, base `42cee20…`, head `9ede2e8…` |
| First attempt | `PR_MERGE_IDENTITY` full-scope fallback because the event's `head.sha` named the merge fixture instead of the PR head — a fixture bug in the simulation, not a classifier result |
| Corrected fixture | `ad97f3676777c681c4a67c3d459c991ce7838426` (parents `42cee207737f6c6f3680e90615fbda71bfaa93a3`, `8e302023e6c1599352b89bf01d4468d2a2033be1`; tree `8e302023e6c1599352b89bf01d4468d2a2033be1` tree) |
| Corrected run | `python3 tests/qa/classify.py --event-name pull_request --expected-head ad97f3676777c681c4a67c3d459c991ce7838426` |
| **Result** | **`scope=FULL`, `reason=LOCK_UNPROVEN`** |
| Paths considered | all 40 changed paths, including the new `proto`/`src`/`tests` files and the Markdown artifacts |
| Docs link check | passed (every relative link in the changed Markdown resolves to a tracked file) |

### Why `FULL`

The dependency delta adds new records and activates new features on *existing* packages
(`tokio` gains `signal-hook-registry`; `tower` gains the tonic-required feature deps;
`hyper` gains `httpdate`; `time` gains `itoa`), so a strict "all old package records
unchanged and only new records added" lock proof cannot be established. Per matrix
`D05`/`D14` this is accepted, **not** worked around:

- the locked versions of every pre-existing package are unchanged (0 removed, 0
  changed, 82 added; script-verified in `dependency-audit.md`);
- no `tests/qa` file, workflow filter or branch was edited to force `RPC`;
- hosted CI will therefore run the full standard selected gates (RustFS, adapter
  contracts, Python benchmark framework, bench build/scripts) as conservative
  regression for the untouched crates.

The live selective-`RPC` route for a transport-only change therefore remains
**unobserved**; that observation belongs to a later PR with an eligible dependency
delta (recorded as a QA follow-up, not a D01 blocker).

## Hosted runs

Recorded once the draft PR exists (run id, head SHA, merge checkout, ordered parents,
per-job status and the `QA_GATE_PASS scope=…` line).
