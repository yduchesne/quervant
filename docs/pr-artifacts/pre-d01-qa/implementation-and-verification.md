# PRE-D01-QA implementation and verification

**Status:** `PRE_D01_QA_LOCAL_PASS_CI_PENDING` at source freeze. Hosted FULL
acceptance had not been observed when this evidence was written; run and job IDs
are recorded in the PR description / delivery report rather than in a
source-triggering evidence commit. No selective hosted route is claimed.

## Identities

| Item | Value |
|---|---|
| Reviewed main / merged #146 | `66cd0d61654c54aad32ca9d98d3eca62919718d7` |
| Merge commit of #146 (BASE) | `b36a219fc3f53ebbb301dfd9412201318cd61622` |
| Original #147 seed | `894d92e3e45c18397d94fabcaca99e2b0c7057d2` |
| Rebased documentation-only seed | `db3ffc167fb0f4d09d4dd2cb632a7c7ab6d45f5d` |
| Source/test candidate (T01/T02) | `372ce274b8025f0586a83244e23a969978dd9424` |
| Candidate tree | `5bc38ff392aa38e8b887621886f8f5b49f5d35fe` |
| Tested compiler | `rustc 1.98.1 (48a229cea 2026-09-01)`, `cargo 1.98.1 (797e8a9bc 2026-08-05)` |
| Python | `3.12.3` |
| cargo-llvm-cov | `0.9.1` (latest published at execution: `0.9.3`) |

The evidence-only artifact commit that follows the source candidate is docs-only
under `docs/pr-artifacts/pre-d01-qa/`. Its SHA and the hosted merge/run identities
are reported in the PR description; `git diff` between the source candidate and
the final branch proves no non-evidence change.

## Delivered behavior

- `scope` classifies a verified Git delta into `DOCS`, `RPC`, `BENCHMARK` or
  `FULL`; unknown, mixed, malformed, stale, unsupported or unverifiable input
  selects `FULL` with a fixed reason. A classifier defect fails and publishes no
  scope.
- `workspace` owns the broad Rust regression and coverage; `rustfs`,
  `benchmark-adapter-contract` and `python-benchmark-framework` retain their prior
  bodies and are selected by scope. The final required `rust` job is an
  `always()` aggregator over every selected/skipped job.
- Default workspace tests run once; all-feature tests run once under coverage and
  replace the former duplicate ordinary all-feature invocation. Python tests run
  once under branch coverage. The all-targets inventory is retained.
- Workspace and Distributed line floors are integer-count based at 85%; the
  Distributed report is exported from the same profiles with
  `cargo llvm-cov report` and never reruns tests.
- No production Rust, manifest, lockfile, historical receipt, dataset, fixture,
  format, comparative workflow or T7-F2 qualification source changed.

## Local results

| Gate | Result | Evidence |
|---|---|---|
| B01 predecessor/base reconciliation | PASS | #146 merged; BASE is its merge commit; #147 seed rebased cleanly; seven doc paths only |
| B02 input/toolchain audit | PASS | `scope-inventory.md`; toolchain policy and comparative contract baseline passed |
| F01 classifier/path/lock tests | PASS (38 tests) | `python3 -m unittest discover -s tests/qa -p 'test_classifier.py'` |
| F02 gate/coverage/docs tests | PASS (13 + 12 + 9 tests) | focused `test_gate.py`, `test_coverage.py`, `test_docs.py` |
| F03 workflow/comparative contracts | PASS (12 + 13 tests) | `test_workflow.py`; existing `ComparativeWorkflowContractTests` |
| F04 docs/diff review | PASS | `git diff --check`; new links resolve; protected paths unchanged |
| T01 terminal deterministic suite | PASS (84 QA + 13 comparative + 26 toolchain + 84 installer assertions) | `T01.log` (sha256 `b860fdcc…`) |
| T02 source/diff audit | PASS | `T02-diff.log` (sha256 `72a13282…`); only the allowed paths differ from BASE |
| Coverage report structure (targeted) | PASS | real `cargo llvm-cov report` JSON accepted; Distributed `6/6` lines (`coverage-structure.log`) |
| actionlint | NOT RUN (optional, not installed) | D09; text-contract tests and hosted parse retained |

`T01.log` and `T02-diff.log` are retained outside Git in the run evidence
directory; their hashes are recorded in `commands.tsv` and `log-hashes.txt`.

`DETAILED_PLAN.md` is a content-exact copy of the authorized plan; only
Markdown hard-break trailing whitespace was normalized so the mandatory
`git diff --check` gate passes. A line-by-line assertion proves that is the sole
difference.

## Compact command log

See `commands.tsv` for gate IDs, argv, candidate, exit status and evidence.

## Residual risks and non-claims

- The selective hosted routes were not observed live in this PR: the PR itself
  changes workflow/QA files and therefore correctly selects `FULL`. Deterministic
  tests use real local Git merge/push DAGs, literal negative `needs` JSON and the
  actual workflow text. The first ordinary docs-only and D01 RPC PRs must record
  live selective evidence; D01 must not force RPC if its lock proof fails.
- The weekly schedule and explicit dispatch were not executed for this PR.
  Static trigger tests prove configuration; scheduled operation remains a
  follow-up observation.
- Full comparative correctness is opt-in and was not requested; the standard
  FULL run exercises the existing real-service and adapter rosters.
- No performance measurement, host qualification, real AWS run or historical
  T7-F2 campaign was executed.

## Reviewer counterexamples

| Risk | Disposition | Test evidence |
|---|---|---|
| Path prefix false positive (`src/rpc_evil/`) | Unknown path selects FULL | `test_classifier.PathKindTests.test_u04_distributed_unknown_paths_select_full` |
| Unknown shared dependency | Lock proof fails or shared path selects FULL | `test_u06_mixed_scopes_select_full`, `LockProofTests.test_l11_lock_proof_unrelated_delta_is_full` |
| Stale/wrong merge SHA or parent order | Admission failure selects FULL | `RealGitAdmissionTests.test_u12_pr_admission_failures` |
| Selected job skipped | Gate fails | `test_gate.GateTests.test_a05_selected_workspace_skipped`, `test_a06_…`, `test_a07_…`, `test_a08_…` |
| Failed scope with fake `DOCS` output | Gate fails | `test_gate.GateTests.test_a10_scope_job_not_success` |
| Coverage masked by large core total | Distributed uses only its own rows | `test_coverage.CoverageTests.test_c02_below_floor_fails_despite_workspace_total`, `test_c08_sibling_and_outside_paths_are_not_package_files` |
| Disabled old real-service suite | Roster literal and byte comparison | `test_workflow.StandardWorkflowContractTests.test_rustfs_roster_is_preserved`; T02 normalized job comparison |
| Duplicate test command | One default workspace test, no plain all-feature, Python once | `test_workspace_guard_and_commands`, `test_python_job_runs_once_under_coverage` |
