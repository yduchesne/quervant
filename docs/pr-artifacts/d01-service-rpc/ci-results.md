# D01 hosted CI results

**Status: hosted acceptance PASS** at run `47452153544` for the exact merge of the delivered
head onto `main`.

Local acceptance is recorded in `implementation-and-verification.md`. Draft PR:
[#148](https://github.com/yduchesne/quervant/pull/148).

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

### Run `47452153544` — the authoritative merge-identity run

| Item | Value |
|---|---|
| Workflow run | [`47452153544`](https://github.com/yduchesne/quervant/actions/runs/47452153544) |
| Event | `pull_request` (opened draft) |
| PR head (`GITHUB_SHA` of the head checkout) | `f58539259f82f6455e9d111b9359fd29ea731a57` |
| Actual merge checkout verified locally | `0699614667c249515be7e2e8b6720b9b6e2d8d33` |
| Merge checkout tree | `bac2ae05621c0ad0e59372a7a53e0cdfa839c663` |
| Ordered merge parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, f58539259f82f6455e9d111b9359fd29ea731a57]` — base `main`, then PR head (source-equivalent, no manual rebase) |
| Overall conclusion | `success` |

| Job | Status | Duration | Evidence |
|---|---|---|---|
| `scope` | **pass** | 10s | classifier output `{..., "reason": "LOCK_UNPROVEN", "scope": "FULL"}` over all 40 changed paths; QA contract tests and docs link check passed |
| `workspace` | **pass** | 15m 42s | workspace fmt, default + all-feature clippy `-D warnings`, one default workspace test execution, one all-feature workspace coverage execution with the separate Distributed report, docs and bench build |
| `rustfs` | **pass** | 2m 52s | conservative regression for untouched storage paths (FULL scope) |
| `benchmark-adapter-contract` | **pass** | 1m 27s | FULL-scope adapter contract regression |
| `python-benchmark-framework` | **pass** | 2m 33s | FULL-scope Python benchmark framework regression |
| `rust` (required aggregator) | **pass** | 10s | `QA_GATE_PASS scope=FULL` |
| `comparative-full-correctness` | not selected | — | opt-in only; ordinary D01 paths are not comparative-adapter paths |
| `comparative-smoke` | not selected for this run | — | output files are not `comparative-adapters.yml` paths |

### D01 test and coverage evidence observed inside the hosted `workspace` job

- `quervant-distributed` library suite: `test result: ok. 76 passed` in **both** the
  default-tests regime and the all-feature coverage regime.
- Real cross-process suite: `test result: ok. 27 passed; 0 failed; 1 ignored` in both
  regimes, with `test d01_child_server ... ignored, D01 child server entry point` — the
  child harness is present and explicitly ignored, not silently skipped.
- `n01`–`n19` were executed in CI (44 `n*` result lines observed), i.e. the real TCP+mTLS
  child-process boundary actually ran on the hosted runner.
- Distributed package floor: `COVERAGE_PASS package=quervant-distributed
  lines=4356 covered=4086 percent=93.8017` — **identical** to the local measurement.
- Workspace floor and every other selected gate reported success before the `rust`
  aggregator emitted `QA_GATE_PASS scope=FULL`.

### Interpretation

- Hosted scope was `FULL`, exactly matching the local Q05 simulation, so the canonical
  conservative selective gate executed everything listed in H02 for `FULL`.
- The selective `RPC` route therefore remains **unobserved** for this PR. Because the
  cause is a legitimate additive lock delta (new features of existing packages) and not a
  misclassified path, D14 says: accept `FULL`, change no classifier or workflow filter,
  and record the observation gap. A later eligible PR should provide the live selective
  observation.
- No `push` trigger was added for the delivery branch; one PR update produced one set of
  jobs. The evidence-only follow-up commit described below produced a second, equally
  scoped run, recorded in the PR body rather than as another source commit.
