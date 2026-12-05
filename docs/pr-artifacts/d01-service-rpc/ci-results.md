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
| First attempt | `PR_MERGE_IDENTITY` full-scope fallback because the event's `head.sha` named the merge fixture instead of the PR head — a fixture bug, not a classifier result |
| Result | see the corrected run recorded below after the candidate is final |

## Hosted runs

Recorded once the draft PR exists (run id, head SHA, merge checkout, ordered parents,
per-job status and the `QA_GATE_PASS scope=…` line).
