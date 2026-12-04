# Decision register

| ID | Trigger / evidence | Decision | Affected gates / disposition |
|---|---|---|---|
| D01 | #146 state `MERGED`, merge commit `b36a219f…` is an ancestor of fresh `origin/main` | Predecessor gate open; proceed | B01 PASS |
| D02 | Primary checkout had one unrelated untracked evidence file; #147 remote head still the seed | Use isolated detached worktree; do not modify the primary checkout | B01 PASS |
| D03 | Rebase `--onto b36a219f c3cf5aff` applied only the seven seed doc paths with no conflicts | Preserve merged #146 toolchain semantics and #147 QA-specific edits | B01 PASS; non-doc paths equal BASE at that point |
| D04 | `origin/main` did not advance after BASE before final publication | No rebase needed at publication time; re-fetch and verify before push | Publication |
| D06 | `cargo llvm-cov report --workspace --all-features ...` fails on installed 0.9.1 with `error: invalid option '--all-features' for subcommand 'report'`; the 0.9.3 source rejects the same build-only flags for `report` | Make the smallest workflow correction: drop `--all-features` from the report-only invocation. Keep `--workspace --locked --json --summary-only --output-path`; the report still reads the same profiles and runs no tests. Preserve the independent parser/oracle and all coverage semantics. This is a workflow typo (D06), not a tooling/format mismatch: the report operation and JSON export are supported and locally validated | Workspace coverage command; F02, T01, H01 |
| B02 | `include_str!("benchmarks/datasets/pr15a_v1.json")` in core benches/tests | Keep executable-input denylist empty: the `benchmarks/` rule already selects `workspace` (and `--all-targets`) for that input. No wildcard/suffix exemption added | U18; scope inventory |
| D05 | No active ordinary gate contradiction found in other docs. Historical PR04/T7-F2 command records remain source-qualified | No edits outside the seven seed docs and the narrow ordinary-gate clarifications in AGENTS/TESTING/RUST_TOOLCHAIN/guide/pr15d README | T02 |
| Pre-existing artifact | `docs/TESTING.md` contains four stray `<<<<<<< HEAD` lines that predate this PR (present in `66cd0d61`, #146 and BASE) | Leave untouched: they are not introduced here, do not affect the delivered QA behavior, and the narrow link checker does not reinterpret them. Recorded as a pre-existing documentation defect for a separate cleanup | T02; no link false positive |
| D09 | `actionlint` is not installed | Record NOT RUN optional; rely on text-contract tests and the hosted GitHub parse. Do not install an unpinned tool | T02; H01 |
| D15 | Two standard-roster assertions in `benchmarks/pr15d/harness/test_pr15d.py` referenced the old `rust` job | Update only those two assertions; preserve every comparative assertion and the comparative workflow | F03, T01, H02 |
| D16 | T7-F2 `acceptance_gate.py`/`freeze_gate.py` contain source-pinned historical command rosters | Preserve byte-identical; standard CI does not invoke them. No archived timing or receipt rewrite | T02 |
| D17 | Live selective hosted routes (docs-only/RPC) cannot be observed by this PR because it changes workflow/QA files and must select FULL | Do not create synthetic PRs, labels or fake bases. Record the residual risk and follow-up for the first ordinary docs-only and D01 RPC PRs | ci-results; H03 |
| Settings | Ruleset `24886640` read; required context `rust`, no bypass | No ruleset, label, secret or permission change | H03 |

| D06-evidence | The exact downloaded plan copy contains Markdown hard-break trailing spaces, which the mandatory `git diff --check` gate (and therefore `scope`) rejects | Preserve the plan content exactly and normalize trailing whitespace only in `DETAILED_PLAN.md`. A line-by-line assertion proves the sole difference is stripped trailing whitespace; no wording, command, table or identity changed | T02 whitespace; evidence artifact |

No HARD STOP was triggered. The report-flag correction was treated as a D06
workflow typo because the report/JSON operation itself is supported, locally
validated, and semantically unchanged; no coverage floor, exclusion or parser
oracle was weakened.
