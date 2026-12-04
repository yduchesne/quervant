# B02 executable-input and consumer inventory

## Tools and baseline

| Item | Observed |
|---|---|
| `rustc` | `1.98.1 (48a229cea 2026-09-01)` |
| `cargo` | `1.98.1 (797e8a9bc 2026-08-05)` |
| Python | `3.12.3` |
| `cargo-llvm-cov` | `0.9.1`; `report` accepts `--workspace --locked --json --summary-only --output-path`, rejects build-only `--all-features` |
| actionlint | not installed (D09: NOT RUN optional) |
| Required ruleset | `24886640`, required context `rust`, no bypass |
| Baseline narrow checks | toolchain policy PASS (16 manifests), 26 toolchain tests PASS, installer 84 assertions PASS, 13 comparative contract tests PASS |

## Closed path rules and executable-input audit

| Input path/pattern | Consumer | Classification / coverage |
|---|---|---|
| `benchmarks/datasets/pr15a_v1.json` | `include_str!` in `crates/quervant-core/benches/unified_diag_common/mod.rs` and `crates/quervant-core/tests/pr15a_common/mod.rs` | `BENCHMARK`; selecting `BENCHMARK` runs the workspace with `--all-targets`, which compiles/exercises these targets. No denylist override required. |
| `benchmarks/workloads/pr15b_v1.md`, `benchmarks/datasets/**`, `benchmarks/reports/**` | `benchmarks/scripts/test-scripts.sh` and historical qualification runners | `BENCHMARK`; the workspace job runs `test-scripts.sh` only when `BENCHMARK`/`FULL` is selected. |
| `benchmarks/pr15d/**` | adapter contract job and the separate comparative workflow | `BENCHMARK`; adapter/Python jobs selected, comparative workflow keeps its own path trigger. |
| `benchmarks/scripts/validate-pr15b.py`, `benchmarks/pr15i_d3_c/run.py` | Rust tests read/execute them (`pr15b_diagnostics`, `pr15i_d3_c`) | `BENCHMARK`; workspace `--all-targets` covers the reading tests. |
| `docs/**`, root Markdown | No standard CI product/build/test job reads document content. Historical campaign scripts use docs paths only as allow-list/classification metadata and are not invoked by standard CI. | `DOCS`; no executable boundary omitted. |
| `crates/**`, `Cargo.toml`, `Cargo.lock`, `.cargo/**`, toolchain, installer, tests, workflows | build/test/config inputs | `OTHER` except the closed RPC paths; all select `FULL`. |
| `benchmarks/pr15i_d3_c_t7_f2/**` | source-specific historical acceptance v2 | `BENCHMARK` by path, but **not invoked by standard CI**; preserved byte-identical and out of ordinary QA. |

The exact executable-input denylist is therefore empty: no `DOCS` path is an
executable input, and the one known benchmark data input is already covered by
the `BENCHMARK` workspace selection. Future consumers must add exact paths.

## Feature graphs (`cargo metadata --locked --no-deps`)

| Crate | Features |
|---|---|
| `quervant-core` | `default`, `pr15i-d3c-experiment`, `s3`, `stored-lz4` |
| `quervant-objectstore` | `default`, `s3` |
| `quervant-distributed` | none |

The default and all-feature workspace test regimes remain intentionally distinct.

## Active consumers of the required job name and coverage commands

| Consumer | Active? | Disposition |
|---|---|---|
| `benchmarks/pr15d/harness/test_pr15d.py::ComparativeWorkflowContractTests` | yes (deterministic contract) | two standard-roster assertions updated; all comparative assertions preserved |
| `tests/qa/test_workflow.py` | new | asserts the new roster, guards, commands and final aggregator |
| `benchmarks/pr15i_0/verify.py` | no in standard CI; historical campaign controller with its own source-pinned command list | preserved unchanged |
| `benchmarks/pr15i_d3_c_t7_f2/{acceptance_gate,freeze_gate}.py` | no | preserved byte-identical |
| `docs/decisions/PR04_*` and other historical docs | historical command records | preserved unchanged |

No source uses `cfg(coverage)` or coverage-specific conditional behavior, so
`--no-cfg-coverage` does not change required test behavior.
