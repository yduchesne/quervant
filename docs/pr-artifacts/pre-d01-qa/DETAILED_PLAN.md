# PRE-D01-QA — Change-aware verification and single-execution QA

**Detailed execution contract for the coding agent — 2026-12-04**

Repository: `yduchesne/quervant`
Existing PR: [#147](https://github.com/yduchesne/quervant/pull/147), `dev/pre-d01-qa` (draft).
Documentation seed: `894d92e3e45c18397d94fabcaca99e2b0c7057d2`, tree `4dffc0caf59c2c02e6157a8e31497aabbc341280`.
Predecessor: [#146](https://github.com/yduchesne/quervant/pull/146), `dev/pre-d01-single-rust-toolchain`, observed head `c3cf5aff59d28a3e9428535932faba3a1b9778d2`.
Reviewed `main`: `66cd0d61654c54aad32ca9d98d3eca62919718d7` (W0 merge).
Policy authority: [`docs/QA_EXECUTION_POLICY.md`](https://github.com/yduchesne/quervant/blob/894d92e3e45c18397d94fabcaca99e2b0c7057d2/docs/QA_EXECUTION_POLICY.md), its linked `AGENTS.md`, `docs/TESTING.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/RUST_TOOLCHAIN.md`, and the user-approved local/CI split. This document fixes the implementation choices; no design work is delegated.

## 0. Execution authorization and predecessor gate

**Do not execute this plan until PR #146 has merged into `main`.** The maintainer explicitly instructed that #146 be merged first and #147 then rebased on `main`. #146's coding agent is still working on its mechanical Clippy fixes. Do not modify #146, merge it, attempt the lint fixes here, or change CI to conceal its failure. The first #147 Rust CI run (47414111861, `rust` job 145325161066) failed at default Clippy due to the inherited MSRV-removal lints; other standard jobs and comparative workflow passed. That is not qualification of #147, and no retry on the old stacked head is needed.

**Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval. The initial predecessor gate is an explicit global execution boundary; it is not permission to work on #146. After the gate opens, carry out the remaining stages continuously. No merge, release, branch-protection change, destructive system cleanup, or unapproved architecture is authorized.

**Cost-aware execution:** run cheap targeted checks as implementation proceeds. Run the terminal local acceptance once after all bodies and oracles are complete and source is frozen; hosted broad tests are the canonical broad regression run. Do not run full local workspace QA, RustFS, adapters, or benchmark campaigns simply to repeat the selected hosted gates. This is the specific approved exception to the pre-existing broad local policy for this QA-infrastructure PR; it does not waive a relevant integration or safety test. Do not run a full acceptance sweep on each partial edit. A necessary rerun after an invalidating change is not optional. Never invoke an old compiler or floating channel, performance measurements, or host-readiness qualification.

## 1. Purpose and current-main facts

The sole objective is to implement the documentation already seeded in #147. D01 adds an RPC foundation, not a new storage engine. Testing scope must follow actual impact while preserving broad workspace regressions, real-boundary correctness, 85% coverage and fail-closed branch protection.

### 1.1 Inspected baseline and implementation state

The author inspected fresh W0 `main`, #146's published candidate and #147's documentation seed via GitHub. The local checkout is authoritative at execution time; a final #146 commit is not yet known. The guide (§§3B–3G, 17, 27–30, 40) requires source reconciliation, adversarial tests, explicit gate schedules and evidence. All other subsystems are out of scope; their public contracts, codecs, durable publication, Directory/SegmentStore/SegmentCache/ObjectStore, analyzers, postings, query planner, and tests remain unchanged. Core and objectstore must remain usable without distributed services.

| Existing path/contract | Observed state | Required delta |
|---|---|---|
| root `Cargo.toml`; `crates/quervant-distributed/Cargo.toml` | Three workspace crates; distributed depends on core; no D01 transport yet. | NONE. Preserve all manifests/locks from merged #146. |
| `rust-toolchain.toml`, `install.sh`, `tests/toolchain/{check_policy.py,test_policy.py,test-install.sh}` | #146 pins Rust 1.98.1, removes minimum-version declarations, adds policy and installer tests. | Reuse unchanged. Move checks into selected workspace job as prescribed. |
| `.github/workflows/ci.yml` on #146 | `rust`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`; PR/main triggers; ordinary default and all-feature tests, followed by all-feature coverage; Python pytest then coverage pytest. | Implement scope router and final required `rust`, remove only equivalent duplicate executions, select expensive boundary jobs, add scheduled/full dispatch. |
| `.github/workflows/comparative-adapters.yml` | Separate automatic path smoke on PR15D paths and workflow; label/manual full correctness opt-in; both check Gradle wrapper before Java and never acquire timing. | BYTE-IDENTICAL. Do not duplicate or replace. |
| `benchmarks/pr15d/harness/test_pr15d.py::ComparativeWorkflowContractTests` | Asserts exact standard job roster, `rust` job body, no timing, RustFS image, and comparative trigger/command contracts. | Update the two standard roster/gate checks; preserve every comparative assertion. Test new routing independently. |
| `benchmarks/pr15i_d3_c_t7_f2/{acceptance_gate.py,freeze_gate.py}` | #146 source-specific acceptance v2 has seven exact commands and strict receipt/freeze verification; historical campaign machinery is not standard CI. | Preserve byte-identical, including receipt schema, rosters and historical qualification. Do not run this campaign. A later explicitly authorized historical replay plan owns its own source-specific commands. |
| #147 `docs/QA_EXECUTION_POLICY.md`, `AGENTS.md`, `docs/TESTING.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/distributed/ROADMAP.md`, `docs/RUST_TOOLCHAIN.md`, `benchmarks/pr15d/README.md` | Documentation committed; routing and implementation NOT STARTED. | Preserve intent, clarify exact implementation and evidence after validation. |
| GitHub ruleset 24886640 | Observed active rule for default branch; required status context **rust** (integration 15368), no bypass. | Keep name, exactly one required gate, all selected jobs enforced. No settings writes. |

The current main RustFS matrix is intentionally not a minimal smoke suite. It includes real provider acceptance and repeated crash scenarios. Retain every command, test target, feature, ignored filter, repetition and pinned container unchanged. The current Python job also validates every checked-in study configuration and both CLI help entrypoints. Those checks remain in the selected job.

**Scope reconciliation (guide §3/3A):** documentation direction DONE (not executable acceptance); all CI router, deduplication, gating and negative-test work NOT STARTED. #146 final changes are a prerequisite, not a task. The old failed hosted run is baseline evidence for inherited lint failure only. No historical pass is reusable as acceptance of the new CI implementation.

## 2. Prescribed final behavior and invariants

| ID | Invariant / observable contract | Implementation | Acceptance |
|---|---|---|---|
| I01 | One Rust release: actual rustc/cargo 1.98.1; toolchain, components and existing policy guard preserved. | S1/S4 | U20, H01, source diff |
| I02 | Only a complete validated Git delta can reduce scope; unknown/mixed/missing/unsupported selects FULL, never selective omission. | S2 | U01–U16, G01 |
| I03 | Pure docs, pure initial RPC and pure benchmark scopes select exactly the documented jobs. Mixed/shared paths select FULL. | S2/S4 | U01–U16, U19, H01/H02 |
| I04 | The additive RPC lock exception cannot hide existing package/version/dependency/checksum/source drift. | S2 | L01–L12 |
| I05 | Required check `rust` passes iff valid scope and all selected jobs succeed, all omitted jobs actually skip. Failed/cancelled/missing/invalid needs never pass. | S3/S4 | A01–A13, H01/H02 |
| I06 | Default and all-feature workspace test executions remain distinct; all-feature coverage replaces the duplicate plain all-feature suite. Python suite runs once under coverage. | S4 | U19, H01, command/log inspection |
| I07 | Workspace >=85% line coverage preserved, Distributed separately >=85% using the same coverage export (no extra execution), nonzero valid denominators. | S3/S4 | C01–C11, H01 |
| I08 | Existing real-service, adapter, configuration, comparative correctness and benchmark-build/script rosters retained when selected; no timing. | S4/S5 | U19, comparative contract suite, H01 |
| I09 | Local/hosted gates are distinct; selected CI runs on actual candidate merge/commit identity; no fictitious PASS or stale receipts. | S1/S6–S7 | evidence ledger, reviewer audit |
| I10 | All production Rust tokens, tests outside explicitly named workflow-contract assertions, manifests, lockfiles, datasets, fixtures, prior receipts/configurations/results and legacy qualification semantics are unchanged relative to merged #146/main. | all | diff allowlist, hash/equality checks |
| I11 | Future distributed real-service integration cannot inherit D01's exception without revisiting admission and roster. | S2/S6 | docs & reviewer check; D02 dependency |

### 2.1 Scope oracle (fixed, not an implementation choice)

Classification is a pure function of a verified complete delta, event class and (for eligible RPC lock changes) parsed pre/post lockfiles. Output enum is exactly `DOCS`, `RPC`, `BENCHMARK`, `FULL`.

| Scope | Workspace | RustFS | benchmark-adapter-contract | python-benchmark-framework | workspace separate bench build/scripts |
|---|---|---|---|---|---|
| DOCS | false | false | false | false | false |
| RPC | true | false | false | false | false |
| BENCHMARK | true | false | true | true | true |
| FULL | true | true | true | true | true |

Ordinary broad Rust runs default features once, all-features once with coverage. They retain `--all-targets`, which can compile or exercise bench targets in test mode; this is distinct from the optional separate `cargo bench --workspace --no-run`. No measured benchmark acquisition. Full standard CI is not a substitute for explicitly planned future D04/D14/D15 proof or the comparative full-correctness workflow. Core/ObjectStore changes are FULL even if a reviewer suspects they are harmless. No source-line semantic heuristic or per-file test selection inside workspace jobs.

### 2.2 Boundary and failure analysis

No product storage/runtime state or public interface changes. Relevant state transitions: event input -> verified comparison or conservative FULL -> validated selection -> jobs admitted/skipped -> terminal aggregation. Nothing may turn a failed job into success. Empty/unknown/nonregular/malformed paths cannot be optimistic; missing event data, bad SHA or missing objects choose FULL with diagnostic, while defects in classifier/test execution fail `scope`. New jobs must not be silently excluded from the final gate. Duplicate paths/statuses, rename/copy, deletion, type change, Unicode/path delimiters and branch divergence are considered. No network service introduced; new network/storage/fault-injection requirements are not fabricated. Actual CI jobs are the integration boundary of this PR. See tests below for independent literal oracle and synthetic Git DAGs.

## 3. Scope, fixed ownership and non-goals

Work only in #147. Source files allowed:

- `.github/workflows/ci.yml` (only standard workflow; preserve permissions and existing real job contents except explicit deduplication/guards)
- `tests/qa/__init__.py` (empty), `tests/qa/classify.py`, `tests/qa/check_gate.py`, `tests/qa/check_coverage.py`, `tests/qa/check_docs.py`, `tests/qa/test_classifier.py`, `tests/qa/test_gate.py`, `tests/qa/test_coverage.py`, `tests/qa/test_docs.py`, `tests/qa/test_workflow.py`.
- `benchmarks/pr15d/harness/test_pr15d.py`: only `test_t01_standard_ci_keeps_only_the_required_jobs` and `test_t01_standard_ci_required_gates_are_unchanged` plus their names if desired. No other edits.
- The seven existing #147 documentation paths in §1.1; narrowly reconcile present-tense ordinary QA references in other active docs only under D05. Preserve historical evidence and source-specific frozen command rosters. Add evidence under `docs/pr-artifacts/pre-d01-qa/` only.

Python scripts use direct file entrypoints (sibling imports from tests/qa, unittest discovery adds that directory to sys.path; no dependency on an ambient top-level tests package), stdlib only, Python 3.12 (`tomllib`, `json`, `pathlib`, `subprocess`, `unittest`, `re`, `os`). Do not introduce another CI engine, external path-filter action, new package dependency, matrix generator, service, general YAML parser, dependency-analysis framework or build-system abstraction. Do not alter production Rust, test assertions unrelated to CI, Cargo manifests/locks, toolchain scripts, comparator, formats, benchmark runner, statistics, host validation, evidence, fixtures, or prior source-pinned qualification contracts. No etcd, Valkey, Tonic, Axum or D01 code. No new CI permissions, secrets, settings changes, repository labels, test suppression, global toolchain defaults or dependency upgrades. Do not install/uninstall tools globally except documented safe environment setup on the pinned release when missing.

## 4. S1 — Baseline reconciliation and pre-implementation correctness gate

### B01 — Establish predecessor and isolated worktree

Run from an existing repo; preserve user untracked work. The commands below require authenticated `gh` and normal Git access. Do not modify the user's primary checkout or use `reset --hard`, `clean -fd`, unqualified force pushes, `cargo clean` at repository root, destructive disk cleanup or container resets.

```bash
set -euo pipefail
REPO=yduchesne/quervant
BRANCH=dev/pre-d01-qa
SEED=894d92e3e45c18397d94fabcaca99e2b0c7057d2
PRED=c3cf5aff59d28a3e9428535932faba3a1b9778d2
ROOT=$(git rev-parse --show-toplevel)
git -C "$ROOT" fetch origin main "$BRANCH"
gh pr view 146 -R "$REPO" --json state,mergedAt,mergeCommit,headRefOid,url
gh pr view 147 -R "$REPO" --json state,isDraft,baseRefName,headRefName,headRefOid,url
BASE=$(git -C "$ROOT" rev-parse origin/main)
START=$(git -C "$ROOT" rev-parse "origin/$BRANCH")
git -C "$ROOT" show -s --format='%H %T %P' "$BASE" "$START"
```

Require #146 `MERGED`, its reported merge commit an ancestor of `BASE`, #147 open/draft, same head branch, and `START == SEED` unless D02 applies. Require `BASE` includes #146's accepted single-toolchain policy and corrected Rust CI pass; inspect the accepted merge and its diff. If #146 was squash-merged, mergeCommit ancestry plus exact source-content reconciliation is sufficient; do not require `PRED` itself be an ancestor of `BASE`. Verify exact seven doc paths between `PRED` and `SEED`, no other delta. If #146 still open, **STOP globally** (D01), no attempt to fix it. Check all open PRs for conflicting QA work; no new PR.

```bash
RUNROOT=$(mktemp -d "${TMPDIR:-/tmp}/quervant-pre-d01-qa.XXXXXXXX")
EVID="$RUNROOT/evidence"; mkdir -p "$EVID"
WT="$RUNROOT/repo"
git -C "$ROOT" worktree add --detach "$WT" "$START"
cd "$WT"
# Replay only #147 commits, never the earlier #146 commits.
git rebase --onto "$BASE" "$PRED"
git status --porcelain=v1 --untracked-files=all
git diff --name-status "$BASE" HEAD
```

This is a private detached worktree and new rebase identity. The seed's documentation changes must survive. Resolve conflicts only by D03: preserve merged #146 final toolchain semantics, preserve #147 QA-specific section edits, do not replay Rust changes or evidence. If semantic conflict is unclear, stop affected work. Compare all non-doc paths against BASE; exact equality required at this point. Set `REBASED=$(git rev-parse HEAD)` and record tree and `git range-diff "$PRED..$START" "$BASE..$REBASED"`. Confirm new worktree clean. **Do not push immediately**: avoid a docs-only intermediate broad run. Retarget #147 to main at final publication (or if GitHub already did, verify base main). Do not change the old PR #146 branch.

### B02 — Inspect actual inputs, not assumptions

Read `AGENTS.md`, `docs/TESTING.md`, `docs/QA_EXECUTION_POLICY.md`, guide §§2,3A–3G,17–19,27–30,40, `docs/RUST_TOOLCHAIN.md`, `.github/workflows/*.yml`, both Cargo manifests/root lock, `tests/toolchain/*`, exact comparative assertion class, `benchmarks/scripts/test-scripts.sh`, and legacy T7-F2 producer/consumer. Inspect source dependencies for Markdown/benchmark files read by production, build scripts or tests, including `include_str!`, `include_bytes!`, `read_to_string`, path construction and shell scripts. Record scoped inventory of executable inputs and prove the closed DOCS/BENCHMARK rules do not omit required real-service suites. If a known Markdown path is executable input, classify that exact path FULL (D05), name consumer. If benchmark files affect real RustFS acceptance, classify exact implicated paths FULL. Do not assume all Markdown is inert or classify by suffix alone. Inspect feature graphs and all workspace targets (`cargo metadata --locked --no-deps --format-version 1`, `cargo tree --locked -p quervant-core -e normal`, `cargo tree --locked -p quervant-distributed -e normal`). No new Rust dependency/build/test necessary for metadata inspection. Verify old scripts and tests do not require a job called `rust` to contain executable commands other than named comparative assertions; audit `git grep` across tracked active text (job names, workflow paths, cargo llvm-cov, test commands, coverage flags), record historical vs active consumers. Do not edit archived data to make grep empty.

Confirm `rustc --version` and `cargo --version` equal 1.98.1, `python3 --version` is 3.12.x, `cargo llvm-cov --version` and `cargo llvm-cov report --help` support planned flags (prior 0.9.1). Run existing narrow toolchain tests, not broad workspace tests:

```bash
python3 tests/toolchain/check_policy.py
python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
bash tests/toolchain/test-install.sh
python3 benchmarks/pr15d/harness/test_pr15d.py ComparativeWorkflowContractTests -v
```

If an existing assertion fails, reproduce on BASE and apply the matrix; no broad baseline run. Record ruleset read (`gh api repos/yduchesne/quervant/rulesets/24886640`), required context `rust` and unchanged permissions. If read unavailable, use published observed rule and mark remote verification BLOCKED until maintainer can verify; no settings mutation. Record exact base and rebase identities, clean worktree status, tools, path inventory, planned invariant/test crosswalk and counterexamples. Before edits, explicitly verify I01–I11 against planned tests; unknown architecture or required scope conflict -> D18. This gate is not a routine approval checkpoint.

## 5. S2 — Implement the conservative scope classifier

### 5.1 Stable interface and Git admission

Implement `tests/qa/classify.py`, importable and executable from repository root:

```sh
python3 tests/qa/classify.py --root "$PWD" --event-name "$GITHUB_EVENT_NAME" \
  --event-path "$GITHUB_EVENT_PATH" --expected-head "$GITHUB_SHA" \
  --github-output "$GITHUB_OUTPUT"
```

Use argparse with required parameters above. `--github-output` optional for local inspection (stdout JSON always). Explicit root must be a real Git worktree; resolve root and use Git via `subprocess.run(["git", "-C", str(root), ...], check=True, capture_output=True, shell=False)`. No shell invocation, interpolation of paths into commands, API changed-files lists, shallow/partial fetch, working-tree filename inspection as a substitute for the commit delta, or GitHub labels as scope input.

Use immutable `ScopeDecision` dataclass (`scope: str`, `reason: str`, `head: str`, `base: str | None`, `paths: tuple[str, ...]`). `reason` is a bounded fixed enum/string selected by code; paths printed in JSON escaped by JSON serializer, never emitted raw to `$GITHUB_OUTPUT`. Main writes exactly `scope=DOCS|RPC|BENCHMARK|FULL\n` once, only after all required checks complete; no other scope outputs. Log decision JSON. A Git/event-data admission failure is a conservative FULL decision, not an uncaught crash; code defects, output write errors, test failures, explicit whitespace validation failures are nonzero and **must not publish a success**. Do not blanket-catch `Exception` or turn assertion failures into FULL success.

Use the following ordered rules. Each `FULL` fallback has a distinct fixed reason in logs. Check `HEAD` with `git rev-parse --verify HEAD`; exact expected SHA match (40 lowercase hex, nonzero), else FULL. If HEAD itself is unreadable, fail the classifier; no checked-out source can be trusted. On GitHub Actions default checkout for `pull_request`, require `pull_request.base.sha` and `pull_request.head.sha` both valid existing commit objects, and `git show -s --format=%P HEAD` exactly `[base, head]` in that order. Require event `pull_request.base.ref == "main"` for selective admission. A stacked/non-main PR is deliberately FULL. Do not accept an arbitrary source head or a merge-base diff in place of the actual merge commit. If merge identity disagrees, FULL (and report actual SHA); never label it a validated PR comparison. For `push`, require event `ref == "refs/heads/main"`, event `after == HEAD`, `before` valid nonzero commit and ancestor of `after`. Use before..after. Require objects using `git cat-file -t <sha>` returns `commit`; validate before composing revspec. For `schedule` and `workflow_dispatch`, FULL unconditionally. Other event names FULL. Use only these event fields, not user-controlled PR title/body/labels. Malformed JSON, absent fields, invalid values, unavailable base or Git diff -> FULL; preserve exact failure diagnostic in a bounded escaped log. No retries required to get a selective result.

For a verified comparison, obtain complete delta with:

```sh
git diff-tree -r --no-commit-id --no-renames --no-ext-diff --no-abbrev --raw -z "$BASE_SHA" "$HEAD_SHA" --
```

Parse **bytes**, not line-split output: each record is a NUL-delimited raw header `:<oldmode> <newmode> <oldoid> <newoid> <status>` then one NUL-delimited path; final NUL required; accept only statuses A, D, M and full old/new object IDs (use `--no-abbrev` explicitly). No `R`/`C`, score-bearing status, `T`, `U`, extra/missing fields, duplicate paths or malformed records. A valid A is absent old mode `000000` / regular new; D regular old / absent new; M both regular. Regular modes exactly `100644` or `100755`; **mode changes** on M are conservatively FULL. Symlinks `120000`, submodules `160000`, other modes select FULL even in docs. `git diff-tree` failure, empty delta or malformed stream selects FULL. Strict UTF-8 path decode, reject NUL, ASCII control characters (including newline/tab), backslash, absolute paths, drive-like path prefixes, empty/`.`/`..` components; select FULL. Treat all comparisons case-sensitive and slash-delimited. Do not normalize away ambiguous input. Old/new rename paths appear as D/A due to no-renames; both are checked. Python filesystem inputs use `Path`, but classifier works on verified Git paths, not filesystem traversal.

Run `git diff --check BASE_SHA HEAD_SHA --` on an admitted comparison regardless of classification; exit nonzero fails scope (whitespace errors are not a scope choice). For schedule/dispatch or an unavailable comparison, record range check N/A with reason and verify tracked checkout clean using `git diff --check` and `git diff --cached --check`; if HEAD has first parent, also `git diff --check HEAD^1 HEAD --`; no claim of checking an unknown multi-commit range. Full hosted checks still execute for conservative fallback. If Git itself cannot read HEAD or checkout is modified in CI, fail. No silent fallthrough on execution failure. Local tests use temp repositories and explicit event JSON, not the working repository's mutable event state.

### 5.2 Closed path decision

Implement `path_kind(path)` returning one of DOCS, RPC, LOCK, BENCHMARK, OTHER. Match in this order:

1. exact known executable-input denylist identified and proved at B02 -> OTHER. Default denylist empty unless a concrete consumer proves a path is not inert (D05); encode exact paths, not wildcard exemptions. Future changes to this list are themselves FULL.
2. root `Cargo.lock` -> LOCK.
3. root exact `README.md`, `AGENTS.md`, `LICENSING.md`, or path starts `docs/` and ends `.md` -> DOCS. No extension case folding. No other root Markdown admitted. `docs/.../fixture.json`, docs scripts/binaries, license text outside exact root names -> OTHER.
4. exact `crates/quervant-distributed/Cargo.toml`, `crates/quervant-distributed/build.rs`, `crates/quervant-distributed/src/lib.rs`; prefix `crates/quervant-distributed/src/rpc/`, `src/service/`, `src/bin/`, `proto/`, `tests/rpc/` (all relative to that crate); or immediate `tests/rpc_*.rs` with at least one character after `_` -> RPC. Path matching uses full path boundaries, not substring (`src/rpc_evil/` is OTHER). Existing unknown distributed paths select FULL. For current implementation, no dynamic attempt to infer transitive service semantics. D02 must expand before introducing new boundaries.
5. path starts `benchmarks/` -> BENCHMARK (including historical benchmark docs/results, since source may consume them); exact executable inputs tied to RustFS from step 1 override. No broad exemption for any code outside benchmarks.
6. everything else OTHER, including `.github/**`, `tests/qa/**`, `tests/toolchain/**`, root Cargo.toml, toolchain, installer, `.cargo/**`, crates core/objectstore, scripts and symlinks.

Reduction algorithm:

```python
kinds = set(path_kind(p) for p in paths)
if not kinds or "OTHER" in kinds:
    return "FULL"
kinds.discard("DOCS")
if not kinds:
    return "DOCS"
if kinds == {"BENCHMARK"}:
    return "BENCHMARK"
if kinds == {"RPC"}:
    return "RPC"
if kinds == {"RPC", "LOCK"} and distributed_manifest_changed and additive_lock_proven:
    return "RPC"
return "FULL"
```

Manifest-change predicate: `crates/quervant-distributed/Cargo.toml` present as M, not deleted/renamed/mode-changed. Root `Cargo.lock` must be M, not deleted/added. A mixed benchmark+RPC/lock change FULL. DOCS cannot mask code. A lock-only PR FULL. No path rule authorizes a dependency version change: this is only execution selection. If future D01 layout differs, accept FULL rather than broadening this rule without review. D02+ explicitly reassess common-service paths before adding a real dependency.

### 5.3 Additive lockfile proof (no dependency solver)

Read exact `git show BASE:Cargo.lock` and `git show HEAD:Cargo.lock` using validated full SHAs and literal path, from committed trees, not local mutable lockfile. Decode UTF-8 strict and parse with `tomllib.loads`; malformed/missing/unknown schema -> false -> FULL. Require top-level dictionaries, `version` integer (not bool), package list of dicts, exact equality of all non-`package` keys and values (including version). Require each package name/version nonempty strings, optional source nonempty string, optional checksum nonempty string; validate `dependencies` if present as list of unique nonempty strings; reject duplicate package keys. Key is `(name, version, source or "")`. Identify exactly one package named `quervant-distributed` with no `source`, present on both sides, identical key. No other entry sharing that name admitted. All old keys must be present after; **all old records except that distributed record must compare equal as parsed dictionaries**, including dependency-list order, checksum, source and any extra keys. For distributed, exact equality excluding `dependencies`; its old dependency strings must all remain in its new list (new list may add entries); cannot change name/version/source/other metadata. Every new key must be unique and not a local package (must have nonempty `source`); no additional first-party crate, no replacing old records, no version substitutions. Additive new package dependencies may refer to existing packages; do not attempt resolution here. If Cargo chooses different shared versions/edges/checksums or ambiguous package identity, fail proof -> FULL. No lock regeneration. This is deliberately stricter than trying to establish semantic dependency compatibility; false positives toward FULL are safe. Record a fixed reason (`LOCK_ADDITIVE`, `LOCK_UNPROVEN`) and relevant package-key counts, not entire lockfile. The normal RPC-only path does not need lockfile parse. The root manifest itself remains OTHER.

## 6. S3 — Required-status and coverage verification helpers

### 6.1 `tests/qa/check_gate.py`

Read `NEEDS_JSON` from environment, no shell eval. In final workflow `rust`, pass `${{ toJSON(needs) }}` as an environment variable (not inline interpolation into shell). Parse JSON strictly, reject duplicate keys via object_pairs_hook. Require exact top-level keys `scope`, `workspace`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`. Each value must be dict with `result` exactly one of `success`, `failure`, `cancelled`, `skipped`; `scope.result` must be `success`, `scope.outputs.scope` a string equal to one enum. Validate no extra/unknown selected flags, no default empty scope. Independent mapping from literal table in §2.1 (do **not** import classifier's reduction logic; shared enum constants allowed but gate's expected job selection is a separate literal mapping). For each job compare result to `success` if selected, `skipped` if omitted. Omitted job that ran (even succeeded) is a failure of routing policy; selected job skipped is failure; any failure/cancelled/missing value is failure. Unexpected job key fails; future workflow must update both dependencies and table. Emit `QA_GATE_PASS scope=...` only after all checks, otherwise stderr `QA_GATE_FAIL <fixed reason + job name>` exit 1. No stdout credentials or raw untrusted JSON. This gate is a correctness requirement, not a UI convenience.

### 6.2 `tests/qa/check_coverage.py`

Use `cargo llvm-cov report` to obtain JSON from the *same* all-feature profiles; do not invoke another test run. Official command reference: https://docs.rs/crate/cargo-llvm-cov/latest/source/docs/cargo-llvm-cov-report.txt and https://github.com/taiki-e/cargo-llvm-cov . Verify actual installed help at B02. Preserve `cargo llvm-cov`'s existing normal file exclusions; no new regex or exclusion. Use `--no-cfg-coverage` for ordinary-equivalent coverage execution (avoids injecting `cfg(coverage)`); before changing command inspect `git grep` for coverage-specific cfgs that would change required behavior. If a required coverage-only case exists, preserve its specific test separately only if exact equivalent proof is possible; otherwise D08 STOP. Do not weaken tests to obtain equality. `--all-targets` retains previous target inventory. Do not add unstable doctest flags; previous all-targets gate did not include doctests. Source-specific tests/child processes must still execute under required topology, and future D01 plan verifies child profiles/target coverage.

Invocation:

```sh
cargo llvm-cov --workspace --all-targets --all-features --locked --no-cfg-coverage --fail-under-lines 85
cargo llvm-cov report --workspace --all-features --locked --json --summary-only --output-path "$RUNNER_TEMP/quervant-coverage.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$RUNNER_TEMP/quervant-coverage.json" --package quervant-distributed
```

The first command must pass including tests and workspace floor. Report command only reads profiles. The helper must not accept rounded percentages, empty/partial package reports or a zero denominator. Use LLVM export JSON `data` array; require exactly one report object, `files` nonempty list, valid `type` of `llvm.coverage.json.export` and string version; require each file's filename nonempty string and `summary.lines` object with `count`/`covered` integers (reject bool, negative, covered>count); duplicate normalized filenames fail. Resolve filenames against root when relative, or absolute path; use component-based containment in `root/crates/quervant-distributed/`. Do not count siblings (`quervant-distributed-extra`); canonicalize without following untrusted outside paths, reject path traversal; require files in owned package are tracked regular Rust source, with any `build.rs` included if present in report. Retain exporter exclusions, no custom path filtering of included owned files. Require actual source rows for at least one `src/` file with positive denominator. Sum integer `count` and `covered` for included package files; check `100 * covered >= 85 * count`, print exact counts and percentage and fail otherwise. Check that the sum over all exported files equals `data[0].totals.lines.{count,covered}`; malformed/inconsistent summary fails (no trust in rounded `percent`). Do not use whole-workspace total as Distributed result. Compare actual report structure to known LLVM format on first hosted FULL run. If version/tool does not support these commands/format, D08 STOP, no guessed parser or second instrumented run. If report includes generated output or missing newly implemented production files, record and require explicit coverage-owner decision; PRE-D01-QA contains only existing distributed foundation, D01 must audit new production code and documented generated/test exclusions. Existing tool's built-in exclusions are not broadened.

### 6.3 Documentation checks

`tests/qa/check_docs.py` handles new/changed Markdown relative links without fetching external sites. Implement narrow, deterministic inline Markdown link validation against checked-out tracked file paths: consume verified comparison base/head from classifier internal decision (call from `classify.py` after valid range, not an untrusted list). Inspect added/modified Markdown paths from verified delta; deleted files need no outgoing link scan, but test changed links in remaining affected documents. Read base and head Markdown with Git; compare multiset of literal local inline link targets (including optional fragment), check newly introduced occurrences only, preserve existing archived broken links. Ignore fenced code blocks (backtick/tilde matching), inline code examples, image alt links may use same path check. Ignore fragment-only links or validate generated headings with simple GitHub slug rules for headings in the changed file; do not promise a complete Markdown parser. For exact `[...] (relative/path)` without space between closing bracket/open paren and no nested parentheses, support normal `[text](path)` and `[text](path#anchor)`; recognize relative paths including `../`, split fragment, URL-decode path, resolve against document parent, require containment in repo and existing tracked file or directory with tracked descendants; reject symlink targets and malformed paths. External URL schemes, mailto, illustrative placeholders inside code, reference definitions/complex Markdown and same-file anchors outside supported grammar are explicitly outside automated syntax scope; author checks new links manually in final doc review. For supported cross-file anchors, verify line anchors `L<number>(-L<number>)?` against target line count; heading slugs are manually reviewed if not supported; no guessed URLs. Fail on new supported broken links, print doc+target escaped. Test real valid/invalid paths with temp repos; no blanket historical exemptions outside base comparison. When no verified range, log link-delta N/A and require review of changed docs at final closeout; FULL still executes. This is not a general-purpose linter. Scope job also always runs classifier/unit tests and diff check regardless of DOCS. Do not modify historic files to satisfy checks. If B02 discovers a docs input of executable tests, exact path FULL; do not silently skip that suite.

## 7. S4 — Implement standard workflow, preserve comparative workflow

### 7.1 Exact trigger and topology

Edit `.github/workflows/ci.yml` only. Keep `name: Rust CI` and `permissions: contents: read`. Use:

```yaml
on:
  push:
    branches: [main]
  pull_request:
  schedule:
    - cron: '23 9 * * 0'
  workflow_dispatch:
```

No workflow-level path filter, no pull_request_target, no branch-specific push trigger, no automatic retries or write permission, no new concurrency policy necessary. Dispatch is explicit full validation (no inputs or path selection), use frozen target ref for release. Scheduled run full standard regression, no performance. Preserve existing comparative workflow byte-for-byte and existing separate trigger behavior. The following exact job order and IDs are authoritative: `scope`, `workspace`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`, `rust`. Job display names must equal IDs (omit name, or `name: <id>`); particularly final `rust`. No other job called `rust`. All jobs `runs-on: ubuntu-latest` as before. Each checkout uses actual default event SHA (no head-ref substitution), `persist-credentials: false`; scope and workspace `fetch-depth: 0` (full history needed by classifier and existing scripts). Preserve read-only job setup and image pin. No `continue-on-error` on any selected step/job. The workspace job is renamed from old `rust`; the new `rust` is an aggregator, not another test runner.

Scope job design (YAML indentation exact under jobs):

```yaml
  scope:
    runs-on: ubuntu-latest
    outputs:
      scope: ${{ steps.classify.outputs.scope }}
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          persist-credentials: false
      - uses: actions/setup-python@v5
        with:
          python-version: '3.12'
      - name: QA policy contract tests
        run: python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
      - name: Classify verified change and check documentation/diff
        id: classify
        run: |
          python3 tests/qa/classify.py --root "$PWD" --event-name "$GITHUB_EVENT_NAME" \
            --event-path "$GITHUB_EVENT_PATH" --expected-head "$GITHUB_SHA" \
            --github-output "$GITHUB_OUTPUT"
```

`scope` has no Rust setup or product build. Its tests use temporary Git repositories and fixtures; `test_workflow.py` reads actual checked-out workflow files but never runs CI or cargo tests. Do not run full benchmark Python suite here. Invalid selection output from scope must not lead to green final gate; choose only explicit recognized enums in each condition. The conditions below (no implicit truthiness of strings) are exact:

```yaml
  workspace:
    needs: scope
    if: ${{ needs.scope.result == 'success' && (needs.scope.outputs.scope == 'RPC' || needs.scope.outputs.scope == 'BENCHMARK' || needs.scope.outputs.scope == 'FULL') }}
    runs-on: ubuntu-latest
    # existing rust job steps, adjusted below
  rustfs:
    needs: scope
    if: ${{ needs.scope.result == 'success' && needs.scope.outputs.scope == 'FULL' }}
    runs-on: ubuntu-latest
    # retain existing service/env/steps
  benchmark-adapter-contract:
    needs: scope
    if: ${{ needs.scope.result == 'success' && (needs.scope.outputs.scope == 'BENCHMARK' || needs.scope.outputs.scope == 'FULL') }}
    runs-on: ubuntu-latest
    # retain existing steps
  python-benchmark-framework:
    needs: scope
    if: ${{ needs.scope.result == 'success' && (needs.scope.outputs.scope == 'BENCHMARK' || needs.scope.outputs.scope == 'FULL') }}
    runs-on: ubuntu-latest
    # retain steps except duplicate plain pytest
  rust:
    needs: [scope, workspace, rustfs, benchmark-adapter-contract, python-benchmark-framework]
    if: ${{ always() }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          persist-credentials: false
      - uses: actions/setup-python@v5
        with:
          python-version: '3.12'
      - name: Require every selected gate to pass
        env:
          NEEDS_JSON: ${{ toJSON(needs) }}
        run: python3 tests/qa/check_gate.py
```

Do not use a success-only implicit final condition; `always()` ensures evaluation even with skipped/failed dependencies. A cancelled whole run may not start the aggregator, which cannot constitute a PASS; do not claim otherwise. No branch protection changes: observed ruleset requires `rust`. Gate script checks all direct dependencies (needs JSON has direct dependencies); if checkout/setup fails the gate fails. Use existing actions versions, no additional third-party routing action.

### 7.2 Workspace job exact commands and order

Move the existing rust setup and checks into workspace. Keep toolchain action `dtolnay/rust-toolchain@master` with `toolchain: 1.98.1`, `components: clippy, rustfmt, llvm-tools-preview`. Add setup-python 3.12 for toolchain and coverage helpers. Commands below (existing commands retained except deliberate equivalent substitutions; `--locked` added to relevant Cargo invocations to prevent lock drift, not a feature change). Keep test and coverage target flags. Do not rerun all-feature ordinary `cargo test` after coverage.

1. Repository toolchain and installer contract (all three commands exactly as in #146):
   ```sh
   python3 tests/toolchain/check_policy.py
   python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
   bash tests/toolchain/test-install.sh
   ```
2. Formatting: `cargo fmt --all -- --check`.
3. Clippy default: `cargo clippy --locked --workspace --all-targets -- -D warnings`.
4. Clippy all features: `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`.
5. Tests default: `cargo test --locked --workspace --all-targets`.
6. Install cargo-llvm-cov (existing `taiki-e/install-action@cargo-llvm-cov`, no version upgrade chosen by this PR; record actual version).
7. All-feature tests + workspace line coverage, Distributed report: exact three commands §6.2 in one step (bash default GitHub -e; specify `shell: bash` for pipefail). Keep the workspace >=85% command, do not rely solely on the per-package parser. Preserve execution counts, ignored-test behavior and feature regimes. All-feature ordinary test step deleted. If instrumentation changes a required behavior, don't waive; D08.
8. Documentation: `cargo doc --locked --workspace --all-features --no-deps`.
9. Separate benchmark build, existing `cargo bench --workspace --no-run` with `--locked` added. **Conditional step** `if: ${{ needs.scope.outputs.scope == 'BENCHMARK' || needs.scope.outputs.scope == 'FULL' }}`.
10. Existing `bash benchmarks/scripts/test-scripts.sh`, same condition as step 9. This script is correctness-only and requires full history. Do not alter its frozen workload checks. It may compile fixtures, not perform qualified timing.
11. Existing whitespace check `git diff --check`; scope already checks actual validated range. Also assert `git diff --exit-code -- Cargo.lock ':(glob)**/Cargo.lock'` after commands. Do not hide command failures.

The ordinary and coverage all-targets configurations must be comparable, not assumed: B02 checks coverage cfg uses and final H01 records actual test counts. Do not add default/all-feature coverage repetitions solely for symmetry. Default test and all-feature coverage are distinct feature graphs, intentionally both retained even if distributed currently has no features; core/objectstore have meaningful distinct `s3` features. Local D01 may use one package run when default/all features demonstrably identical for that package; broad workspace CI keeps both. Coverage report-only commands do not execute tests.

### 7.3 RustFS and benchmark jobs

RustFS: retain existing image `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`, service port, health check, env, secrets placeholders/test credentials, exact steps and repetitions. No new storage provider, external endpoint, skip or alternate test harness. Preserve the 2 S3 adapter tests, 8 core remote commands, M1, 2 compact mutation-state, M2, M3 three runs, M5 three runs, proxy/crash k0, critical k05 ten runs. Confirm actual merged base roster by exact extraction; if #146 changed anything here, stop unless additive existing approved command can be preserved unchanged. Only job dependency/if and checkout credential flag change. RustFS commands remain byte-identical, including no newly inserted `--locked` to avoid unrelated acceptance change.

Benchmark-adapter-contract: keep existing locked Quervant/Tantivy unit tests (synthetic index), JDK21/Gradle compile, toolchain 1.98.1 and setup. No timed run. Python benchmark job: keep existing setup Python 3.12, install editable package + pytest/coverage, compileall, **remove only** redundant `python -m pytest -q benchmarks/quervant_bench/lean/tests` step. Keep exact `coverage run --branch --source=quervant_bench.lean -m pytest -q benchmarks/quervant_bench/lean/tests` and `coverage report --fail-under=85`, both CLI help checks and full checked-in study configuration validation. `coverage run` returns pytest status; do not add `|| true` or combine fail code incorrectly. Scope controls the job, not its test assertions. Keep comparative separate, label/manual full correctness semantics unchanged. This workflow does not add automatic performance or real AWS/etcd jobs.

## 8. S5 — Deterministic acceptance tests and existing consumers

All new tests use `unittest`, stdlib only, no sleeps/real network/container, no cargo build/test invoked by tests. Unit tests inspect actual command lists and use independent expected literals. Each row below must have its own named test or explicitly enumerated subtest asserting every output field. Use temporary Git repo with `git init -q -b main`, local config user name/email, initial commits and branches; no remote/network. Configure Git `core.autocrlf=false` and no external hooks in temp repo, commit known files, build merge using `git merge --no-ff --no-edit`, test actual parents. Clean temp roots on exit. Negative tests assert exact rejection category, not just nonzero where a reason is part of interface. Test code may monkeypatch Git subprocess only for specified error injection; at least U09–U16 use actual Git. No dependency on actual event or user environment.

### 8.1 Classifier and path cases (`test_classifier.py`)

| ID | Input | Expected |
|---|---|---|
| U01 | single root README.md, docs/x.md, docs/nested/a.md separately; all combined | DOCS |
| U02 | `docs/x.json`, `docs/tool.py`, `.github/workflows/ci.yml`, `tests/qa/test_gate.py`, root unknown, uppercase `.MD`, `docs-old/x.md` | each FULL |
| U03 | enumerate every approved RPC exact path/prefix plus docs; include nested rpc module and test | RPC |
| U04 | `crates/quervant-distributed/src/cluster/mod.rs`, `src/rpc_evil/x.rs`, `tests/rpc_.rs`, `tests/other.rs`, `crates/quervant-distributed-other/src/lib.rs` | FULL |
| U05 | benchmark only and benchmark+docs | BENCHMARK |
| U06 | RPC+benchmark, RPC+core, RPC+objectstore, RPC+root manifest, RPC+installer, RPC+CI, docs+unknown, benchmark+root lock | FULL |
| U07 | root lock only; root lock+RPC but manifest unchanged; lock deleted or newly added; manifest deleted | FULL |
| U08 | empty, duplicate, malformed/unsupported path/status/header/mode, invalid UTF-8, absolute, traversal, control/backslash/drive-like path, symlink, gitlink, file mode change | FULL; no output injection |
| U09 | real push before..after with docs only; same with RPC and benchmark | exact expected scopes |
| U10 | real 2-parent PR merge with base/head event SHA; parent base contains unrelated changes already in merge; actual merge delta only RPC | RPC, no false inclusion of base-only paths |
| U11 | actual PR merge modifies both RPC and shared core | FULL |
| U12 | wrong SHA/parent order, head checkout instead of merge, non-main base, non-ancestor push, all-zero before, missing objects/ref/event, malformed JSON | FULL with reason |
| U13 | schedule and workflow_dispatch with even a docs-only latest commit; other event | FULL |
| U14 | rename docs->core or RPC->unknown using D/A in actual Git; docs->docs rename and deletion | FULL for cross-category, DOCS for docs-only; both paths present |
| U15 | genuine symlink addition, type change, executable mode change | FULL |
| U16 | Git subprocess failure, invalid UTF-8/raw parser failure; whitespace error in known valid diff | admission failures FULL; whitespace failure nonzero/no success output |
| U17 | CLI writes exactly one valid scope output with escaped JSON log; output write failure; unexpected internal exception | valid output for success; nonzero on failure |
| U18 | exact known executable-input denylist path, if any | FULL despite docs/benchmark suffix, test for each discovered entry; if none, test matcher with injected exact path and document why real list empty |
| U19 | actual workflow contract assertions in §8.4 | exact roster and commands |
| U20 | toolchain-policy guard unchanged from BASE, runtime reports pinned compiler | existing toolchain tests, no new execution on other compiler |

Lock proof tests (test parsed dictionaries *and* at least one actual Git pair for L01/L03):

| ID | Input | Expected |
|---|---|---|
| L01 | valid old records core/objectstore/distributed; identical old records except added distributed dependency; new unique registry package; root lock + dist manifest + rpc | RPC |
| L02 | reorder package tables, all records semantically equal (same dependency list order), no other changes; eligible delta | RPC |
| L03 | existing core/objectstore/third-party package version replaced, removed old record | FULL |
| L04 | existing package dependency edge added/removed or reordered; checksum/source changed | FULL |
| L05 | lock format version or any non-package key changed | FULL |
| L06 | duplicate identity or malformed/missing name/version/source/dep array | FULL |
| L07 | missing/multiple distributed first-party identity, version changed or local new package | FULL |
| L08 | distributed record changes field other than dependencies; removes old dependency | FULL |
| L09 | new unique registry records but no changed dist manifest, or only lock | FULL |
| L10 | broken TOML, invalid UTF-8, missing old/new blob, absent packages | FULL |
| L11 | eligible lock proof plus unrelated root/core/benchmark/workflow delta | FULL |
| L12 | manifest/lock mode or type changes | FULL |

### 8.2 Required gate (`test_gate.py`)

Construct literal expected needs JSON, with a scope success and job outcomes. Do not generate the expected table from production helper. All four happy scopes A01–A04 pass; A05 selected workspace skipped; A06 selected RustFS failed; A07 selected adapter cancelled; A08 selected Python skipped; A09 omitted job success/failure/cancelled (each must fail); A10 scope failed/skipped/cancelled even if outputs claim DOCS; A11 unknown/empty/missing/nonstring scope; A12 missing/extra job, malformed result or nested outputs, duplicate JSON keys; A13 CLI `NEEDS_JSON` missing/malformed, code exits nonzero and no PASS marker. Include a correct RPC case proving all three expensive boundary jobs must skip while workspace succeeds, and correct DOCS case proving required final status is a real success only after scope success and all skips.

### 8.3 Coverage and docs (`test_coverage.py`, `test_docs.py`)

Coverage fixture is an independent literal LLVM export JSON with workspace file rows. C01 exactly 85/100 lines in Distributed passes; C02 84/100 fails even if other packages make total >=95%; C03 above floor passes; C04 8499/10000 fails (no rounding); C05 empty/missing Distributed or count zero fails; C06 duplicate path fails; C07 invalid counts (negative/bool/float/covered>count), malformed JSON; C08 sibling-prefix and outside-repo path not counted as Distributed; C09 inconsistent totals, missing `summary.lines`, unsupported report structure fail; C10 relative and absolute paths resolve same package, reject ambiguity/traversal; C11 multiple Distributed files aggregate by line counts not average percentages. Check report command does not run tests again (workflow assertion plus actual H01 logs). Tests do not fabricate production coverage receipts.

Docs DCT01 new valid relative file link; DCT02 parent-relative target inside root; DCT03 missing target fails; DCT04 escaping root/symlink target fails; DCT05 external URLs and fenced code examples ignored; DCT06 unchanged pre-existing bad link not relabeled as new failure; DCT07 invalid line anchor fails; DCT08 deleted Markdown not read from HEAD; DCT09 new broken link in modified Markdown fails the CLI without valid scope output. Use literal targets, ensure source remains unchanged. The final manual documentation review checks anchors/reference links outside supported grammar.

### 8.4 Workflow contract tests (`test_workflow.py`)

Use simple scoped text assertions against actual YAML (same approach as existing comparative tests, no added YAML dependency); also run actionlint as prescribed below for syntax/schema. Parse top-level job blocks by known indentation and require exact ID order and job count; compare full normalized guard lines, exact `needs` roster and `if: ${{ always() }}` on final rust. Check `scope` full history, checkout actual event, no workflow-level paths, main-only push, cron and dispatch, exact classifier command, Python 3.12, no Rust tool installation in scope/final gate. Check each selected job guard is exactly §7.1. Verify final rust gate contains no product test commands and only the validated `NEEDS_JSON` consumer. Require `permissions: contents: read`, no write/secret permissions expansion, no `continue-on-error`, no `pull_request_target`, no real timing. Workspace: exactly one plain default workspace test, zero plain all-feature workspace tests, one all-feature llvm-cov execution and one report-only command, one parser, both Clippy commands, format, docs, all existing toolchain checks. Optional bench/script steps must each have explicit BENCHMARK/FULL guard. Python: no plain pytest step, one coverage pytest invocation and 85% branch floor, compileall, CLI helps, config validation. Compare all RustFS steps (including multiline loops) and adapter job run bodies against BASE in final diff audit, with test literals for image, key targets and repetitions; no test relaxation. Confirm no new feature branch automatic trigger.

Update existing two standard assertions in `benchmarks/pr15d/harness/test_pr15d.py` to new roster and inspect `workspace` not `rust` for exact new coverage/format/script/toolchain commands, assert final `rust` exact deps/always and RustFS image. Preserve absence of separate comparative jobs in standard workflow; the historical `assertNotIn("comparative", text)` may remain if no occurrence; if a legitimate comment contains that word, replace only that assertion with precise absence of comparative job IDs. Do not remove any other comparative assertions. Run:

```sh
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
python3 benchmarks/pr15d/harness/test_pr15d.py ComparativeWorkflowContractTests -v
```

Run no full legacy benchmark suites just because their filename is touched; only this deterministic class is changed. The comparative workflow's actual existing 10K smoke is hosted when path filters select it (this file change selects it). Any failure is required evidence and handled by matrix; no opt-in full label created for this PR. Source-specific T7-F2 acceptance v2 remains untouched and out of ordinary QA: verify no standard workflow invokes it. Historical receipts and existing explicit special qualification remain valid only for their own contract; don't generalize the normal dedup policy to rewrite their evidence.

## 9. S6 — Documentation reconciliation and source-level final review

The seven files were authored on the stacked seed and must survive rebase. Do not remove the predecessor's Rust pin, toolchain guard, or historical notes. After S2–S5 implementation, amend only wording needed to describe the delivered behavior, not claim unexecuted acceptance. In `docs/QA_EXECUTION_POLICY.md` state exact job IDs/guards, command equivalence, weekly UTC schedule, locked additive proof, actual path-denylist findings, actual coverage reporting command and exclusions, and that the final required `rust` job aggregates; `workspace` is the broad test job. Document actual scope proof, whitespace and link-check limitations, how to run the classifier against a fixture/event and inspect log decision, and how to request a full dispatch (`gh workflow run ci.yml --ref <approved-frozen-ref>`; not another automatic trigger). Distinguish `scope` FULL fallback from classifier failure (no false green). Replace pending policy text with implemented/pending merge activation wording only when source is complete; no "qualified" until actual hosted acceptance evidence.

- `AGENTS.md`: retain current single-toolchain guidance and local/hosted split, remove any conflicting future command list accidentally introduced by rebase. Preserve test philosophy, licensing, security and source-qualified evidence requirements. Do not expand unsafe cleanup authorization; this plan forbids broad destructive cleanup.
- `docs/TESTING.md`: keep 85% floors and all real/fake/independent oracle guidance. Separate ordinary local/hosted assignments from owning-plan safety qualification. Ensure new plans do not mandate redundant workspace runs. Preserve source-qualified historical testing entries.
- `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`: retain §3F continuous execution and §3G terminal scheduling; explicitly require gate ownership, actual test equivalence, scope proof, full milestones and failure taxonomy. No blanket historical command reuse.
- `docs/RUST_TOOLCHAIN.md`: preserve pin, installer, check_policy, toolchain upgrade semantics; describe scope/conditional workspace policy guard and exact compiler.
- `docs/distributed/ROADMAP.md`: keep D01–D15 planned, W0/IG gates and scope. State PRE-D01-QA prerequisite, D01 local real TCP integration and workspace/Distributed coverage, D02+ route extension obligation; do not mark any work package DONE.
- `benchmarks/pr15d/README.md`: the seed added a dated/current policy note. Clarify the following present-tense sentence that standard CI jobs keep their exact previous design: historical separation remains, current standard gates are the router + required aggregator, with unchanged separate comparative workflow. Do not rewrite measured results or modify adapter semantics.
- Audit other active docs (`docs/benchmarking/*`, `docs/PERF_OPTIMIZATION_PLAN.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md`, `docs/ROADMAP_V01.md`, `docs/PR14_PR15_COMPLETION_SERIES.md`, `benchmarks/README.md`, `README.md`) for genuine prospective *ordinary* local/CI gate contradictions. For an exact contradiction, replace only prospective wording with a link to QA policy (D05). Historical named qualification requirements, old commands, old status/CI receipts remain intact, and an opening precedence note may distinguish them. Do not reinterpret a specific historical campaign's QA receipt as an ordinary gate. Never replace actual evidence numbers. No new dependency on another policy file.

Review each relative link introduced in this PR; use manual target/heading check for unsupported automated syntax, no network check for ordinary external links. Confirm changed Markdown references to new code paths resolve after implementation. Preserve every original source/input artifact outside the allowlist. Record reviewer counterexamples: path prefix false positive, unknown shared dependency, stale merge SHA, selected skipped job, failed scope with fake DOCS output, coverage masked by large core, disabled old service suite, duplicate test command. For each cite exact test ID and source. Close implementation inventory and traceability before terminal freeze.

## 10. S7 — Gate schedule, terminal readiness, publication and hosted acceptance

### 10.1 Gate ledger and readiness

Record evidence outside repository under `$EVID` until final closeout. Commands must be logged with actual exit status (`set -o pipefail`, capture command argv, timestamps, tool version, SHA/tree, counts and logs; do not accidentally record tee's exit as the tested command). Preserve failures as distinct attempts; use fresh filenames, no overwritten logs. No credential dumps. Local filesystem temp Git DAGs are the deterministic real boundary for classifier. GitHub Actions itself is the real integration boundary for this PR.

| Gate | Class / timing | Required command/evidence | PASS rule / invalidation |
|---|---|---|---|
| B01 | Baseline, before work | §4 merge, rebase, source/ruleset/predecessor evidence | Merged #146, PR #147 only delta, exact base. Revalidate on base drift. |
| B02 | Baseline | metadata/toolchain checks; existing toolchain tests; existing comparative contract class; source input audit | Actual pin, baseline known, no unknown routing consumer. Any failure baseline-classified. No full workspace baseline suite. |
| F01 | Incremental S2 | `python3 -m unittest discover -s tests/qa -p 'test_classifier.py' -v` and docs tests | U/L cases pass including actual Git DAG; rerun after affected changes. |
| F02 | Incremental S3 | `python3 -m unittest discover -s tests/qa -p 'test_gate.py' -v`; `python3 -m unittest discover -s tests/qa -p 'test_coverage.py' -v`; `python3 -m unittest discover -s tests/qa -p 'test_docs.py' -v` | A/C/DCT cases pass. |
| F03 | Incremental S4–S5 | `python3 -m unittest discover -s tests/qa -p 'test_workflow.py' -v`; `python3 benchmarks/pr15d/harness/test_pr15d.py ComparativeWorkflowContractTests -v` | All old unrelated assertions preserved; exact new roster. |
| F04 | Incremental S6 | actual diff review, Markdown link targets/anchors, `git diff --check` | no unsupported changed path, no historical artifact mutations. |
| T01 | Terminal local after readiness | complete deterministic QA unit suite and comparative contract class; toolchain guard and installer tests | all prescribed tests pass with counts, no failures/skips for new bodies. Do not repeat full local Rust workspace. |
| T02 | Terminal local | actual source/diff and static workflow checks, actual synthetic Git event route matrix on committed checkout, evidence preservation | exact immutable candidate, all I rows and U/L/A/C/DCT traceability. |
| H01 | Terminal hosted on final retargeted PR | standard workflow on actual PR merge SHA; FULL classification, all six jobs success | all selected jobs actually ran, coverage and counts recorded; no duplicate plain all-feature or Python test execution; required rust success. |
| H02 | Terminal hosted on same final PR merge SHA | existing comparative smoke (due to touched PR15D file) | 10K + lexical-sort smoke success, full correctness opt-in not requested/skipped. Verify no unexpected second timing run. |
| H03 | Final remote/source audit | exact PR head/base/merge identity, ruleset, changed paths, job evidence and dispositions | all mandatory local/hosted gates pass; no unresolved required failure. |

For T01/T02 **ready-to-run predicate**: #146 merged and final BASE fixed; S2–S6 mandatory code and tests complete; all F01–F04 successful on current candidate or identical relevant inputs; all source scope/routing cases inspected; no known mandatory row unfinished; policy and workflow paths final; tools available; committed, clean isolated worktree; no pending source changes. Do not freeze while any required oracle/body is missing. Host CI readiness also requires T01/T02 PASS and current BASE verified against origin/main. No terminal acquisition/benchmark. If prerequisite absent, continue appropriate incremental work or apply matrix. Do not execute broad tests to manufacture progress.

Commit implementation and docs in isolated detached worktree, record `TESTED=$(git rev-parse HEAD)` and `TREE=$(git rev-parse HEAD^{tree})`, `git status --porcelain=v1 --untracked-files=all` clean. Verify exact path allowlist and all untouched domains against BASE. Terminal local commands (once on frozen candidate; use actual paths, not ellipses):

```bash
python3 -m compileall -q tests/qa
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
python3 benchmarks/pr15d/harness/test_pr15d.py ComparativeWorkflowContractTests -v
python3 tests/toolchain/check_policy.py
python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
bash -n tests/toolchain/test-install.sh
bash tests/toolchain/test-install.sh
git diff --check "$BASE" "$TESTED" --
git diff --exit-code "$BASE" "$TESTED" -- Cargo.toml Cargo.lock ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock' rust-toolchain.toml install.sh crates/ .cargo/ .github/workflows/comparative-adapters.yml benchmarks/studies/ benchmarks/reports/ benchmarks/datasets/ benchmarks/workloads/ benchmarks/pr15i_d3_c_t7_f2/ tests/toolchain/
```

`compileall` creates ignored `__pycache__`; ensure no untracked/staged output. Inspect all `git diff --name-status BASE TESTED` and full diffs. Compare extracted RustFS service/env/run blocks and adapter runs to BASE byte-for-byte except explicitly permitted checkout/guard changes; compare Python job before/after, demonstrate only removal of duplicate pytest step and guard/checkout changes. Validate docs and original historical evidence byte-identical outside new own evidence path (`git diff --exit-code BASE TESTED -- docs/pr-artifacts/` before evidence). If `actionlint` installed, `actionlint .github/workflows/ci.yml .github/workflows/comparative-adapters.yml` is additional static evidence; do not install unpinned tools or substitute it for actual hosted validation. A reported actionlint error must be fixed or classified; absence is NOT RUN optional, not waiver of mandatory workflow contract and hosted acceptance. No separate broad local `cargo test`, workspace llvm-cov, `cargo bench`, real provider harness, adapter builds, legacy T7-F2 or timed benchmark required: this PR changes QA infrastructure, not production Rust or provider logic. Hosted FULL must exercise all existing mandatory production boundaries. Any local failure introduced by this PR corrected under D06 and re-freeze; no weakening.

### 10.2 Publish once, on correct base, without racing #146 or user changes

Re-fetch `origin/main` and `origin/dev/pre-d01-qa`; inspect #146 and #147 via `gh pr view`. If main advanced, use D04 (rebase only if safe and reconcile before freezing; rerun invalidated gates); if remote #147 head changed, do not overwrite. Verify `git merge-base --is-ancestor "$BASE" "$TESTED"` and no predecessor changes included. Rebase requires replacing the seed-only branch history, so publish only with **explicit expected-old-head lease** to this exact branch, after verifying remote is still START. This narrow non-fast-forward is authorized by user's rebase instruction; never force main or #146. If no rebase history replacement needed, normal fast-forward preferred. Use:

```bash
# verify fetched remote equals START and explicit remote reference before push
[ "$(git rev-parse origin/dev/pre-d01-qa)" = "$START" ]
git push --force-with-lease="refs/heads/dev/pre-d01-qa:$START" origin "$TESTED:refs/heads/dev/pre-d01-qa"
# GitHub may auto-retarget on #146 merge; explicitly set/verify base main if needed.
gh pr edit 147 -R yduchesne/quervant --base main
gh pr view 147 -R yduchesne/quervant --json state,isDraft,baseRefName,baseRefOid,headRefName,headRefOid,mergeStateStatus,url
```

Avoid a needless `gh pr edit` if already main. Do not retarget before #146 merged. Prefer retargeting before pushing when it avoids a stacked PR workflow, but do not use intermediate CI evidence: final publication must verify base main and exact head. A base-change event may start old workflow; it is not final acceptance. Do not disable CI to avoid interim runs. Preserve all historical run IDs and classify superseded results. No merging, mark-ready or label modifications. User may merge after review.

### 10.3 Hosted evidence (H01/H02)

Use `gh run list -R yduchesne/quervant --branch dev/pre-d01-qa --event pull_request --limit 20 --json databaseId,headSha,workflowName,status,conclusion,url,createdAt` and `gh pr checks 147 -R yduchesne/quervant` to locate exact final PR runs. GitHub run metadata head can be PR head while checkout is merge SHA; record both and actual scope JSON head from logs, verify merge parents match expected base/head when available. `gh run view RUN_ID -R yduchesne/quervant --json databaseId,headSha,event,status,conclusion,jobs,url`; `gh run view RUN_ID -R ... --log` after completion; use exact run IDs in evidence. Do not poll indefinitely: if still running after ordinary bounded observation, report CI_PENDING and exact selected checks, continue independent evidence preparation; do not claim DONE. The agent may resume verification on same identity later without rerunning local or CI. No use of a green earlier #146 or pre-rebase run as final evidence.

PRE-D01-QA modifies CI and tests, so its own actual PR classifier MUST report FULL. All six standard jobs must run and pass (`scope`, `workspace`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`, `rust`); full job matrix is required once on final candidate. Capture:

- `scope` output and actual comparison path inventory/reason; local scope unit tests all pass. `rust` actual gate PASS, required context unchanged; `workspace` separate result.
- workspace compiler and cargo-llvm-cov versions; test counts default/all-features; actual measured workspace and Distributed line counts/percent (no rounding claims); distinct feature regimes retained; one ordinary default suite and one all-feature coverage suite, no extra all-feature ordinary suite. Coverage `report` does not rerun tests. Compare actual logs to planned roster. If JSON structure, counts, target execution or coverage report fails, classify actual defect (D08) not pass. Do not use a previous coverage report.
- real RustFS image and all existing test targets/repetitions, no omissions or unintended skips. Existing adapter tests + Lucene compile; Python branch coverage >=85, pytest execution once, CLI/config checks; selected separate bench build/script checks. Preserve actual exit status, counts and any legitimate existing ignores. No timing/host qualification.
- comparative workflow smoke success, exact same production-path correctness tests and Gradle checksum order; full opt-in skipped unless maintainer had independently selected it (do not label). Verify its source unchanged. If comparative full was explicitly requested by user separately it remains required; no automatic label manipulation.
- `rust` job must be an actual success, not skipped, and `needs` selection table enforced. Ruleset read confirmation. Check no unexpected duplicate feature-branch push runs. Job cancellation/failure/malformed selection prevents acceptance.

**Selective hosted scope proof limitation:** #147's actual workflow change must select FULL. Do not create throwaway PRs, retarget to a fake base, alter labels or modify workflows solely to simulate hosted DOCS/RPC/BENCHMARK. The deterministic tests with real local Git merge/push DAGs, negative needs JSON, exact YAML guards and actual hosted FULL integration qualify the classifier/aggregator design. The first normal docs-only and D01 RPC PRs after merge provide real hosted selective-path evidence (record as follow-up, not claimed executed here). D01's own plan requires verification that its selected job results/skips match actual classifier; if D01 lock proof fails it runs FULL rather than force an exception. If maintainer requires live selective hosted evidence before merge, request explicit separate approval; do not invent another workflow/PR. This is the bounded residual risk of GitHub skip/evaluation semantics; source-level proof and real hosted FULL do not equal live skipped-dependency observation. Do not claim scheduled dispatch actually executed unless it did; static trigger/route tests and later scheduled operation suffice for this preparatory PR. No manual dispatch just to duplicate final FULL.

### 10.4 Evidence and status closeout

Store append-only compact evidence under `docs/pr-artifacts/pre-d01-qa/`: exact plan copy (`DETAILED_PLAN.md`), `implementation-and-verification.md`, `commands.tsv`, `test-traceability.tsv`, `decisions.md`, `scope-inventory.md`, `ci-results.md`, hashes of logs (retain raw full logs locally; do not commit huge logs/secrets). Every command entry: gate ID, candidate SHA/tree, cwd, argv, UTC start/end, exit, result, test counts/coverage where applicable, evidence path/hash. Record base, rebased seed, tested HEAD and published HEAD, merge SHA and run/job IDs, final exact source diff, rejected/blocked cases, local/hosted statuses. Old PR #147 failing run documented as inherited and superseded, not erased. Historical #146 probe/benchmark failures remain historical; do not classify an actual new failed required gate as pre-existing without baseline evidence. Never claim unrelated local RustFS or full workspace suite executed.

Prefer one final evidence-only commit after hosted observation (under own evidence subtree), normal fast-forward (do not force after initial authorized rebase). Source-qualified receipts refer to TESTED, prove `git diff --exit-code TESTED FINAL -- . ':!docs/pr-artifacts/pre-d01-qa/**'` or exact name-status proof. Because CI checks PR merge diff not only latest commit, an evidence-only update may trigger another FULL hosted run; do not suppress, don't generate an evidence commit repeatedly in a loop. Record final hosted run IDs/status in PR body/comment or delivery report (not another commit). If final evidence commit is pending, report source-qualified tested result plus final CI_PENDING, not merge-ready. Prefer recording raw logs outside Git and adding exact CI run IDs in PR description after final candidate (no source-triggered update) if avoidable; a small evidence-only commit and final CI rerun may be necessary per repository policy. Any non-evidence source change invalidates affected receipts and requires new freeze; do not claim all-feature instrumented coverage from different code. Never alter old artifacts. Update policy status to implemented for new work after merge only; no D01 status changes. Use truthful PR description below, preserve scope, no merge.

## 11. Preauthorized architectural decisions and exception handling

Use the most restrictive applicable row. Record rule ID, exact trigger/source/command, action, evidence, affected gate and escalation owner. AUTO means act and continue; DEFER means independent safe work continues, dependent gate remains BLOCKED; HARD STOP means halt affected work, entire plan only when necessary. The maintainer is the approval owner for all non-AUTO architectural choices. Unforeseen condition not covered by a row: HARD STOP affected work, no improvisation; continue only demonstrably independent authorized tasks. The following matrix is closed, not illustrative.

| ID | Observable trigger | Category / authorized action | Prohibited action | Evidence / affected gates / escalation |
|---|---|---|---|---|
| D01 | #146 not merged or merge not ancestor of fresh main; toolchain/Clippy correction not accepted | HARD STOP global before work. Report predecessor status. Resume when merged and verified. | Fix #146 in #147, merge #146, suppress Clippy, run old stacked QA | PR metadata, BASE; B01; maintainer |
| D02 | User checkout dirty/untracked or branch checked out elsewhere; #147 seed head still exact | AUTO use detached isolated worktree; preserve user files. If remote head not seed, inspect; only reuse if all existing additional commits explicitly belong to this plan and evidence is reconciled, otherwise D18 | Clean/reset primary checkout, overwrite unknown changes | status, SHA, diff; B01 |
| D03 | Rebase doc conflict only in seven seed paths | AUTO preserve final merged #146 pin/installer/coverage semantics and seed QA-specific section changes; exact non-doc equality. If semantic conflict or non-doc delta appears -> HARD STOP affected | Replay #146 source, discard predecessor policy, broad conflict resolution | range-diff and final paths; B01/S6; maintainer if ambiguous |
| D04 | origin/main advances before final push | AUTO fetch and rebase private candidate onto fresh main only when #146 included and diff does not change approved routing/CI/feature/toolchain assumptions; re-run invalidated checks. If affected contracts drift -> HARD STOP | Force main, use stale base, blindly resolve changed source | new BASE tree/diff, rerun ledger; B01/T/H |
| D05 | Exact active docs contradiction or exact Markdown/benchmark path is consumed by real executable boundary; evidence exists | AUTO update narrow prospective wording or denylist exact path FULL + explicit test and rationale; historical inputs remain byte-identical. If broad dependency requires design, D18 | Generalize allowlist, rewrite historical results, ignore service consumer | path/symbol/consumer proof; S2/S6, U18 |
| D06 | New deterministic QA script/test/workflow defect or typo within prescribed design | AUTO make smallest correction to specified helper/guard/test, preserve oracle and roster; rerun focused then freeze and affected terminal gates | Redesign classifier, weaken assertion, waive coverage, edit production Rust/locks | failing and passing logs, diff; affected F/T/H |
| D07 | Unverifiable event/diff, nonregular/path/lock ambiguity or unknown changed scope at runtime | AUTO choose FULL with precise reason, not skip. Whitespace/implementation errors fail as specified | Approximate diff, optimistic skip, infer dependency safety from names | scope JSON; U/L, H |
| D08 | Coverage tooling flag/export mismatch, required cfg-specific behavior or coverage <85%, test inventory differs | HARD STOP affected coverage/acceptance. Gather exact version/help/JSON/log, identify cause. Only exact bug in prescribed parser D06 repair; no additional duplicate suite unless approved specific required topology | Lower floor, exclude production, round percentage, substitute old result, install alternate compiler, guess report schema | commands/profile/counts; H01; maintainer |
| D09 | Optional actionlint unavailable | AUTO record NOT RUN optional, continue mandatory static tests/hosted parsing. If installed and reports error, D06 or D18 | Treat absent optional tool as mandatory fail or claim executed | tool check; T02 |
| D10 | Temporary dependency/service/CI environment unavailable, runner capacity, credentials | DEFER AND CONTINUE independent local verification/docs; attempt safe documented setup or one retry only if clear transient (retain failed receipt). Mandatory selected gate remains BLOCKED until real execution succeeds | Switch provider, fake real-service, disable gate, force unapproved install/cleanup | error/attempts; B/T/H; maintainer if unresolved |
| D11 | Gate fails on candidate; suspected pre-existing | AUTO narrowly reproduce exact failing command on BASE at 1.98.1 if safe/available; classify per guide. If baseline same fail, DEFER affected gate pending maintainer decision; independent work continues | Declare "unrelated" without reproduction; fix unrelated core/legacy benchmark/probe | both SHA logs; relevant gate; maintainer |
| D12 | Workflow or selected job fails/cancels/skips, final rust context missing/incorrect | HARD STOP acceptance; if routing defect in specified helper apply D06, otherwise preserve fail and seek decision. Missing selected job never pass | Rerun blindly, allow failure, make selected omitted, change branch rules | run/job/step IDs, needs values; H01/H02; maintainer |
| D13 | Hosted run still queued/running or exact merge SHA not yet observable | DEFER AND CONTINUE reporting, status CI_PENDING; resume same identity on completion. No redundant local/hosted rerun | Claim PASS or merge-ready, poll forever, run broad local substitute | exact run IDs/status; H01/H02 |
| D14 | Remote #147 head moved, push lease rejects or PR base/status changed unexpectedly | HARD STOP publication; inspect head and preserve all work, request reconciliation if not exact known evidence-only addition. Normal fast-forward for own later evidence commit | Force without lease, overwrite user commits, create another PR | remote/local SHAs; publication; maintainer |
| D15 | Existing comparative contract assertion still refers to old `rust` job/roster | AUTO update only the two specified standard assertions, preserve comparative tests and stronger new routing oracles | Remove comparative checks, change workflow or full label trigger | exact test diff + logs; F03/T01/H02 |
| D16 | Source-specific frozen benchmark/receipt command contains a duplicate test execution | AUTO preserve byte-identical; record source-specific contract not ordinary CI. No execution unless separate authorized task | Rewrite old schema/receipts, silently weaken special qualification, run archived timing | source diff and no workflow caller; S6/T02 |
| D17 | User wants live selective hosted check or full comparative beyond this PR's admitted scope | DEFER until explicit separate approval/normal subsequent PR; record expected follow-up; do not claim real hosted selective proof here | Temporary PRs, labels, fake base, rerun full merely to simulate scope | residual risk and follow-up owner D01/maintainer; H03 |
| D18 | Any condition outside exact rows, conflicting contract, unknown dependency/QA consumer, required-status rule changed, scope expansion or unverifiable identity | HARD STOP affected work, explain smallest decision needed. Continue safe independent work only | Improvise, infer permission, weaken tests, mutate settings, merge or release | decision register and blocker; maintainer |

Failure taxonomy for all mandatory commands: introduced regression, feature implementation defect, deterministic pre-existing (proven on BASE), nondeterministic/flaky (actual differing observations; not inferred), environment/harness failure. Record evidence and remaining gate status. A failure is not converted into PASS by retry or by passing unrelated checks. All selected gates require execution and pass. No coverage or real-service waiver without explicit maintainer authorization.

## 12. Reviewer checklist and objective PR acceptance

### Implementation gate

- [ ] #146 merged; #147 retargeted to main and rebased with no predecessor source replay; correct exact BASE/TESTED/FINAL recorded.
- [ ] Seven seed docs coherent; QA policy active only after verified merge; guide and D01 prerequisites updated.
- [ ] Standard CI trigger roster, scope/classifier, final `rust` required name and conditions exactly implemented. No branch protection or comparative workflow changes. Complete Git delta, mode/path/lock proof, conservative FULL and failing gate behavior.
- [ ] Default ordinary + all-feature coverage once each; Python suite once under coverage. All selected prior real-provider/adapter/benchmark build/scripts/CLI/configuration gates retained; no new timing. Coverage report same profiles, nonzero >=85% Distributed and workspace, no exclusions changed.
- [ ] No production Rust, dependency, lockfile, legacy receipt, old evidence, datasets, configs, formats or product functionality changed. Source-specific T7-F2 preserved. All allowed files inspected; actual RustFS/adapter commands compare to merged BASE.

### Correctness and evidence gate

- [ ] I01–I11 traceability complete, U/L/A/C/DCT tests executed, actual Git DAG and failure cases passed, no fake PASS for hosted/real tests. Existing comparative contract class passed; no loosened assertions. Local T01/T02 actually ran on frozen candidate.
- [ ] Hosted H01 FULL and H02 comparative smoke actual final candidate; every selected job passes; exact required `rust` pass; actual coverage/counts and run/job/merge identity recorded. No test suite silently skipped; no new warnings ignored. Distinguish any superseded/failed historical run.
- [ ] Source-level final adversarial review complete, independent oracle expectations match design; false-negative skip risk addressed via closed allowlist, proof and future boundary obligation. Disclose unobserved live selective hosted routes and follow-up; no claim of live release/full scheduled execution. Provider and product semantics unchanged.
- [ ] Final status truthful. `PRE_D01_QA_LOCAL_PASS_CI_PENDING` only when local gates pass and CI unobserved/pending; `PRE_D01_QA_IMPLEMENTED_AND_QUALIFIED_READY_FOR_REVIEW` only when all local/hosted mandatory gates and final source/identity audit pass; `PRE_D01_QA_INCOMPLETE_DECISION_REQUIRED` or `..._BLOCKED` with exact open gates otherwise. No DONE if a selected mandatory check fails. No merge or release.

### Suggested PR description (replace placeholders with actual evidence)

> PRE-D01-QA establishes change-aware verification on Rust 1.98.1. The coding agent performs affected package and real-boundary acceptance locally; hosted CI owns broad workspace regression. A complete, verified Git delta selects DOCS, RPC, BENCHMARK or FULL. Shared/unknown paths or unproved lock changes conservatively select FULL. The existing required rust context aggregates every selected job fail-closed. Default and all-feature execution remain distinct, all-feature coverage replaces equivalent ordinary tests, Python tests execute once under coverage. Workspace and Distributed line coverage floors are 85%; existing real RustFS, benchmark adapter, comparative and configuration contracts remain intact. Full standard CI runs weekly and on explicit dispatch. No production or dependency changes, no performance acquisition, no D01 implementation. Base/tested/final SHA, exact gates, counts, coverage and run IDs: [insert observed evidence]. Live selective-route observations remain follow-up at actual docs-only and D01 PRs; no synthetic hosted evidence claimed.

## 13. Next-PR context and final instructions

Sequence: #146 single-toolchain merge -> #147 PRE-D01-QA rebase, implement, qualify, human review/merge -> D01 detailed plan/implementation. D01 uses only 1.98.1, new Distributed-specific tests plus true cross-process TCP RPC, package coverage and hosted broad regression. Its actual dependency delta determines RPC vs FULL; do not force RPC. D02 and later must revisit scope/real-service roster before new executable boundaries (etcd in catalog/placement, RustFS publication/reader recovery, real cluster query/streaming), not rely on D01 path exception. Maintain D04/D14/D15 safety gates and separate release/benchmark qualification. No changes to graph/ontology/Valkey scope.

Execute only after predecessor gate opens. No routine stops, no speculative design, no local duplicate broad workspace campaign, no performance or old compiler. Preserve source/evidence and stop on unknown conditions. Deliver completed PR #147 (draft unless maintainer changes it), exact disposition and evidence; user owns merge.
