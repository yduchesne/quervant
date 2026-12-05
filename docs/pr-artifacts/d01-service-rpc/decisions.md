# D01 decision log (plan §15 matrix)

Source: `9ede2e807747e2adff43db73d1800330ea3f19f3` (tree `ff9678b994da22b84130cab26aef68d525a3333e`), base `42cee207737f6c6f3680e90615fbda71bfaa93a3`.

| ID | Trigger (observed) | Action taken | Prohibited alternative avoided | Gate impact |
|---|---|---|---|---|
| D02 | Existing delivery branch absent locally/remotely; `origin/main` advanced to the merge of #147 with the reviewed tree; no conflicting owner changes | Created `dev/distributed-d01-service-rpc` fresh from `42cee207737f6c6f3680e90615fbda71bfaa93a3`; verified tree equality with the reviewed #147 head | Force-push, rewrite or duplicate a PR | B01 PASS |
| D03 | Framework API spelling: `Server::add_service` returns `Router`; `ServerTlsConfig`/`ClientTlsConfig` builder names; `Connected::ConnectInfo`; `Router::serve_with_incoming_shutdown` | Inspected the resolved `tonic 0.14.9` source and used the real signatures unchanged in behaviour/limits | Inventing an API or dropping a limit | S4/S5 PASS |
| D03 | A pre-handler transport rejection (message over the ceiling) has no `ErrorDetail` and a version-specific status code | Test asserts *no typed detail* and zero dispatch instead of an exact framework code (`n10`) | Asserting a fabricated typed error | N10 PASS |
| D05 | Lock delta: 82 added records, 0 removed/changed, only feature-edge additions and version disambiguation | Accepted the Cargo-produced lockfile; recorded the exact graph delta in `dependency-audit.md` | Hand-editing the lock or forcing RPC routing | Q01/Q05 |
| D05/D14 | Q05 classifier returned `scope=FULL`, `reason=LOCK_UNPROVEN` for the synthetic merge of `8e302023e6c1599352b89bf01d4468d2a2033be1`: the delta activates new features of existing `tokio`/`tower`/`hyper`/`time` packages, so strict additive-lock proof cannot be established | Accepted `FULL` and recorded the exact reason; hosted CI runs the full standard selected gates; no local workspace/RustFS/benchmark reproduction was started | Editing `tests/qa`, changing workflow filters or splitting the PR to force `RPC` | Q05 recorded in `ci-results.md`; hosted H01–H03 run full scope |
| D06 | `cargo audit` not installed and no repo-local audit mechanism exists | Fetched `rustsec/advisory-db` read-only and evaluated every matching advisory against resolved versions; recorded results and the pre-existing findings | Installing arbitrary versions or claiming absence of advisories | `dependency-audit.md` |
| D06 | No other tool, service or permission was missing: 1.98.1, cargo-llvm-cov, Python 3.12, host C toolchain and loopback were all present | Proceeded | — | All gates |
| D09 | `cargo llvm-cov report` rejects build-only flags | Used the documented report-only form (`--workspace --json` without `--all-features`) | Re-running the suite just to produce a report | Q03 PASS |
| D10 | `check_coverage.py` requires reported files to be git-tracked | Committed the candidate before running the coverage check | Excluding new files or faking profiles | Q03 PASS |
| D12 | No timing-sensitive scenario failed; no rerun or scale factor was needed | — | — | N14/N15 first-run PASS |
| D13 | Narrow implementation/test defects found during development (clippy lints, an empty-enabled-list validation bug, two tests that forgot to spawn the producer, a test that deadlocked awaiting an accept before connecting, a test that awaited a live child's stderr) | Fixed narrowly inside the allowlist, re-ran affected tests | Broad refactor or lint allowances | final candidate green |
| D17 | Coverage/log evidence must stay Markdown-only and external for raw artifacts | Committed only Markdown under `docs/pr-artifacts/d01-service-rpc/`; raw logs/JSON stay in the external evidence directory with SHA-256 receipts | Committing private keys, profiles or non-Markdown receipts | `log-hashes.md` |
| D08 | Future capability/version requests | No capability beyond `1`/`2` was invented; no `ExecuteShardPlan`/`StreamShardResults` was stubbed | Silently advertising unimplemented semantics | W05/N05 PASS |

No D01/D04/D07/D11/D18 HARD STOP was reached during implementation. The earlier `D01`
global stop (PR #147 unmerged) was cleared by the maintainer; this run started from the
merged base and is recorded in `preflight.md`.
