# CI results

**State at evidence freeze:** `PRE_D01_QA_LOCAL_PASS_CI_PENDING`.

This PR modifies `.github/workflows/ci.yml` and `tests/qa/**`, so the classifier
must select `FULL` and the hosted run must execute all six standard jobs
(`scope`, `workspace`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `rust`). The hosted run and job IDs, merge identity,
coverage/test counts and the comparative smoke result are recorded in the PR
description / delivery report after observation. They are deliberately not
written into a source-triggering commit here.

## Expected hosted acceptance

| Item | Requirement |
|---|---|
| Standard workflow | Run on the actual final PR merge SHA; `scope` reports FULL with an `OTHER_PATHS`-class reason |
| `workspace` | Rust 1.98.1; default tests once; all-feature coverage once; workspace and Distributed >=85%; no plain all-feature duplicate |
| `rustfs` | Existing image `rustfs/rustfs@sha256:1803faef…`; all previous targets/repetitions; no unintended skips |
| `benchmark-adapter-contract` | Existing Quervant/Tantivy unit tests and Lucene compile; no timing |
| `python-benchmark-framework` | Python suite once under branch coverage >=85; CLI help and all study configurations validated |
| `rust` | Actual success after `scope` success and the selected/skipped table matches; required context unchanged |
| Ruleset | `24886640`, required context `rust`, no bypass |
| Comparative | Separate smoke succeeds because `benchmarks/pr15d/**` changed; full correctness remains opt-in/not requested |

## Not claimed

- Live selective DOCS/RPC/BENCHMARK hosted observation (the PR itself must be
  FULL; follow-up evidence belongs to the first ordinary docs-only and D01 RPC
  PRs).
- Scheduled or dispatched execution.
- Performance/timing, host qualification, real AWS, or the historical T7-F2
  campaign.
