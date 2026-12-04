# QA execution policy — change-aware verification

**Status:** PRE-D01-QA approved direction; executable routing and acceptance pending. Effective for new work after PRE-D01-QA merges with verified CI. Until then existing gates remain in force. This policy owns execution scope and evidence assignment; [TESTING.md](TESTING.md) owns test design; [RUST_TOOLCHAIN.md](RUST_TOOLCHAIN.md) owns compiler selection. Preserve historical SHA-qualified plans and evidence.

## Responsibilities

- Local: formatting, warnings-denied Clippy and docs for affected Rust scope; complete affected package unit/integration tests and >=85% line coverage of each changed production crate. Inspect uncovered changed behavior. Use coverage execution instead of an equivalent ordinary test run; distinguish genuinely different feature configurations. A combined run and package-specific reports are acceptable for multiple crates if equivalent.
- Hosted: canonical broad workspace regression and >=85% workspace production Rust line coverage, plus >=85% Distributed coverage reported from the same all-feature profiles. Default workspace tests once, all-feature workspace tests once under coverage; no duplicate ordinary all-feature suite. Retain existing all-targets inventory (including test-mode bench/example builds); omitting a separate benchmark build is not a promise that Cargo never compiles a bench target. Python benchmark tests run once under branch coverage (>=85%). Rust 1.98.1 only.
- Real services: select actual production-boundary suites for changes that can affect their behavior; execute owning-plan targeted real-boundary acceptance locally and hosted applicable regressions. No fake substitutes, no deferral of safety prerequisites to release. Explicitly classify N/A. Full scheduled/dispatch runs exercise the existing standard CI suite, including real RustFS, adapters and Python, without timing.
- Documentation-only: applicable link/diff checks, no broad code tests or Rust setup if safe docs scope is proven. Executable tooling, dependency policy and source changes are not docs-only.
- Local PASS, hosted PASS and release qualification are distinct. Deliver locally accepted work pending CI; DONE requires selected hosted jobs and task-specific gates. Record tested commit/tree, hosted merge/commit identity, feature selection, topology, commands, coverage and selection reasons. FAIL, BLOCKED, NOT RUN and N/A are distinct; no silent waivers.

## Standard CI routing (initial pre-D01 design)

Standard workflow triggers every PR update (no workflow-level path filter), pushes to main, Sunday 09:23 UTC and explicit full dispatch. PR checks use actual GitHub merge SHA; verify ordered parents equal event base/head before trusting the delta. Push checks use before..after. Use complete local Git diff with no rename detection, both old/new paths, not truncated API lists. Schedule/dispatch, empty/unverifiable diff, missing Git object, inconsistent event/ref, unsupported modes or unknown paths select FULL. Classifier/test failure fails required gate. Mixed non-doc categories select FULL; docs never mask code. No label/path-controlled command injection or suppression.

| Scope | Admission (regular tracked files only) | Workspace | RustFS | Adapter contract | Python benchmark | Separate bench build/scripts |
|---|---|---|---|---|---|---|
| DOCS | Only Markdown under docs/ or root README.md, AGENTS.md, LICENSING.md | No | No | No | No | No |
| RPC | Only D01-owned paths below, plus docs; limited additive root lock exception | Yes | No | No | No | No |
| BENCHMARK | Only regular files under benchmarks/ plus docs | Yes | No | Yes | Yes | Yes |
| FULL | Everything else; schedule/dispatch | Yes | Yes | Yes | Yes | Yes |

RPC paths within crates/quervant-distributed/: Cargo.toml, build.rs, src/lib.rs, src/rpc/**, src/service/**, src/bin/**, proto/**, tests/rpc_*.rs and tests/rpc/**. D01 plan uses these boundaries or accepts FULL. The root Cargo.lock can accompany RPC changes only when that crate's Cargo.toml changes and parsed lockfile comparison proves lock format/non-package keys unchanged, all existing package records except the unique first-party quervant-distributed record exactly preserved, all new records uniquely identified; no existing shared version, dependency edge, checksum or source changes. Otherwise FULL. No exception for root Cargo.toml, core, objectstore, .cargo, toolchain, installer, tests outside RPC paths, QA scripts, workflows or unknown paths. This classifies changes; it does not authorize dependency changes.

The RPC rule is for the initial D01 boundary, not permanent exemption for distributed changes. D02 and later plans MUST extend the router/acceptance roster before a new catalog, etcd, publication, writer, reader, query or stream boundary becomes executable; broaden rules for common paths that may affect the new service. Unknown scope selects FULL plus the owning plan's new real topology; FULL does not imply unimplemented services are tested. Likewise broaden rules if docs/benchmark paths become inputs to storage or other executable tests. Inspect real dependencies before allowing a skip.

## Required check and job semantics

Keep branch protection's required context **rust**. Always-run scope job (classifier, deterministic tests, diff whitespace checks); conditional workspace and boundary jobs; always-evaluated final rust gate. Gate succeeds only if scope succeeds, outputs are well-formed, every selected job actually succeeds and every omitted job is skipped. Failure/cancellation/missing/malformed output fails. No continue-on-error or skipped required check as success. Routing changes select FULL. Preserve service image/topology, command rosters, repetitions, assertions, toolchain and security boundaries. Keep separate comparative workflow's existing path smoke and label/manual full correctness; applicable comparative failure blocks completion. No real timing or automatic duplicate feature-branch push runs.

## D01 example (design only)

Local: policy/version check; formatting; `cargo clippy -p quervant-distributed --all-targets --all-features -- -D warnings`; `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`; `cargo doc -p quervant-distributed --all-features --no-deps`. Also execute distinct default regime if different, record feature graph and test admission. Include deterministic protocol/authentication/role/capability/error/size/concurrency/deadline/cancellation cases and real two-OS-process Tonic TCP RPC, bounded cleanup and core dependency isolation. Prove child profiles/actual RPC execution under coverage or run the specific real RPC test separately, not an entire redundant suite. Hosted workspace and Distributed coverage required. No etcd/RustFS/comparative/timing for pure RPC changes admitted by router; shared dependency changes that fail the lock proof select FULL.

## Milestones and preservation

Full standard CI on frozen release candidate and whenever owning safety plans require (especially D04/D14/D15). D15 also requires real multi-node etcd/RustFS, correctness and failure matrix. Schedule is regression surveillance, not release acceptance or waiver. Explicit full comparative correctness, controlled real AWS and qualified performance evidence remain separately required where prescribed. Preserve all existing floors, provider qualification, adversarial oracles and historical results. No dependency or product behavior changes implied.
