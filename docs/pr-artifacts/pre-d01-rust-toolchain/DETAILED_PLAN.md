# PRE-D01 — Eliminate the separate minimum-Rust-version policy and standardize on Rust 1.98.1

**Detailed PR execution plan — 2026-12-04**  
**Repository:** `yduchesne/quervant`  
**Proposed branch:** `dev/pre-d01-single-rust-toolchain`  
**Base:** `66cd0d61654c54aad32ca9d98d3eca62919718d7` (`main`, merged PR #145, W0 contract review); tree `8c0202a8d055c327c9432db81d5be92358076d94`.  
**Release position:** after W0, before Distributed D01. This is a standalone repository-wide engineering-policy PR, not D01.  
**Plan status:** ready for maintainer authorization and execution; no implementation, PR creation, or new test results are asserted by this plan.

## 0. Execution contract (read first)

The maintainer has decided that **Rust 1.98.1 is the only supported development, build and qualification toolchain for every Quervant component**. Remove the separate MSRV concept, Rust 1.85 compatibility work, and the associated active jobs, commands, installer behavior, declarations, tests and prospective documentation. Do not merely remove the CI job. Do not preserve a separate minimum-version policy for the core, ObjectStore, Distributed, adapters or probes.

**Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

The agent implements this design; it does not select an alternative policy. Use the matrix in §12 before responding to surprises. **Any condition not covered by the matrix requires a STOP of the affected work and a plan amendment; do not improvise.** Keep unrelated safe work moving. Do not merge or tag a release; do not start D01. Create one reviewable PR and deliver its evidence. Do not run real performance benchmarks, host performance validation, Rust 1.85, floating `stable`, beta, nightly, or a second Rust release, even for baseline diagnostics. Existing test coverage, feature regimes and real-service correctness obligations are independent of compiler version and are not waived.

**Interpretation of historical records.** Eliminate active requirements and executable old-toolchain selection, not the fact that past runs used an older compiler. Do not delete, rewrite, re-sign, retime, or relabel immutable historical evidence (including old QA logs, signed/hashed receipts, configurations/results, source-pinned archived plans and dependency rationale). This is a forward policy change. Old evidence may continue to contain historical MSRV wording, toolchain strings, filenames and recorded job names. A historically dated plan or decision is not an active build instruction on new main. Add explicit precedence notes to mixed-authority documents as prescribed below. No exemption for a runnable current-main script merely because its directory name starts with `pr15` or `perf`.

**Cost discipline.** Use scoped initial/incremental checks. Freeze all implementation, test, CI and policy changes before the terminal suite. Normally run the terminal matrix once on the frozen candidate; rerun only after a classified failure or relevant input change. Documentation/evidence-only delivery commits do not cause a second local full run if their equivalence is proven. CI remains required and its observed outcome is reported separately. This plan does not introduce the broader proposed change to CI-only qualification, alter feature coverage, or remove any unrelated RustFS job.

## 1. Current-main review and scope reconciliation

### 1.1 Verified source anchors

The author inspected the actual merged main via GitHub's repository API on 2026-12-04, including the [authoring guide](https://github.com/yduchesne/quervant/blob/66cd0d61654c54aad32ca9d98d3eca62919718d7/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md) (including §§3B–3G, 27, 28–40), repository tree, current CI and installer, all Cargo manifests, active testing/roadmap documentation, the BM-10 preparation identity and T7-F2 acceptance/freeze code. The recursive tree was not truncated and contained 3,478 blobs. PR #145 is merged. GitHub ruleset 24886640, `Main Branch Protection`, is active for the default branch and its required status context is `rust` (integration ID 15368). Direct classic branch protection details were inaccessible to the author (HTTP 403); verify locally through authorized read-only means as available. Do not mutate rulesets or protection settings in this PR.

**Audit limitation:** direct Git transport was unavailable in the author's environment (DNS failure); GitHub code-search did not return useful matches. Consequently the findings below are source-verified anchors, **not a claim of exhaustive byte-level inspection of all 3,478 blobs**. The agent must perform the complete tracked-tree inventory in §5 before editing and the independent final scan. The exact mechanical rules and STOP conditions cover additional occurrences; no open-ended design is delegated.

Use all paths relative to repository root. Line numbers below are baseline anchors, not patch offsets. Inspect actual surrounding text before editing.

| ID | Observed baseline | Required delta |
|---|---|---|
| S01 | Root `Cargo.toml` `[workspace.package]`: `edition = "2024"`, `rust-version = "1.85"`; three workspace members. | Remove explicit minimum-version declaration, preserve edition, resolver, dependencies and workspace topology. |
| S02 | `crates/quervant-{core,objectstore,distributed}/Cargo.toml`: `rust-version.workspace = true`. | Remove all inherited declarations. |
| S03 | `rust-toolchain.toml`: `channel = "stable"`, components `rustfmt`, `clippy`. | Exact 1.98.1 pin; minimal profile; add existing coverage component. |
| S04 | `.github/workflows/ci.yml`: `rust` already uses 1.98.1 and runs default/all-feature Clippy/tests, coverage, docs, bench compile, script tests; separate `msrv` job uses 1.85.0 and repeats fmt/Clippy/test. `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework` are independent. | Delete only `msrv`; preserve other jobs and checks. Add narrow toolchain-policy and installer regression gate to `rust`. |
| S05 | `.github/workflows/comparative-adapters.yml`: both jobs already use 1.98.1; opt-in full correctness; no timing. | Preserve exact trigger policy, version, commands, checksums and jobs. Do not touch unless inventory proves an old-toolchain reference requiring a rule below. |
| S06 | Twelve independent benchmark/probe Cargo manifests explicitly set `rust-version = "1.85"` (full inventory §6.1). | Remove all declarations, including the Tantivy comparison adapter. |
| S07 | `install.sh`: `install_rust()` installs `stable` plus 1.85.0; bootstrap calls rustup-init without a pinned default-toolchain option; sets missing global default to stable; tool installations invoke ambient cargo. Mock state models toolchains/components/default and cargo tools. | One exact compiler install, no floating compiler bootstrap, exact cargo selection even outside repo, preserve user-global defaults and mock isolation. |
| S08 | Core manifest comments cite 1.85 for `icu_casemap =2.0.1`, `robust =1.2.0`, `criterion =0.7.0`; ObjectStore manifest comment cites default MSRV build. | Remove current-policy rationale, preserve dependency versions, feature and TLS boundaries. |
| S09 | `benchmarks/pr15i_d3_c_t7_f2/acceptance_gate.py`: two Python QA commands + four explicit 1.85 commands + five current-toolchain commands; asserts 11 receipts, schema `pr15i-d3c-t7f2-acceptance-v1`. `freeze_gate.py::prepare_final` also requires 11; frozen 13-file inventory and 60 named cases. | Remove old executions and migrate live acceptance receipt/consumer together (§6.5). Preserve historical provenance/validation semantics. |
| S10 | `benchmarks/quervant_bench/lean/preparation.py`: hashes `rust-toolchain.toml`, Cargo manifests/crate trees and captures actual rustc/cargo identity; also supports source-pinned revision arms. | Reuse this identity mechanism; never rewrite old results or reuse a cache by ignoring the new pin. Ensure current executions use the chosen toolchain. |
| S11 | `AGENTS.md` mandatory local validation paragraph explicitly requires both 1.85.0 and stable; authoring guide §3G example says multi-toolchain/feature matrix. `README.md` uses unspecified stable; `docs/TESTING.md` has runnable `cargo +stable` examples. | Replace prospective requirements, commands, and examples with the single-toolchain policy, retaining all unrelated quality rules. |
| S12 | Active roadmap and architecture docs contain mixed historical/forward language (see §7); PR 4 decision docs include old dependency gate. | Supersede only obsolete policy, preserve approved analyzer pins, historical facts and release gates. |

### 1.2 Scope classification

Outcome A under the guide: one dominant architectural concern, no split required. There is no in-progress implementation branch to extend. W0 is merged; D01 is not started. Existing compiler 1.98.1 CI jobs and feature tests are retained, not rebuilt. The source contracts for segment formats, public APIs, reader/writer publication, graph/ontology integration, query budgets, ordering, remote storage and performance are unchanged. This task changes build/qualification behavior, so source correctness is established through exact source/dependency preservation and normal regression verification rather than new search/codec tests.

## 2. Fixed design and invariants

### 2.1 Single version policy (not a moving alias)

`rust-toolchain.toml` is the authoritative selection for in-repository Rustup commands. It must be exactly:

```toml
[toolchain]
channel = "1.98.1"
profile = "minimal"
components = ["rustfmt", "clippy", "llvm-tools-preview"]
```

Rustup's installed toolchain may have a host triple suffix; `rustc --version` and `cargo --version` must report release token exactly `1.98.1`. The project guarantees only this qualified release. A different compiler might happen to build it; that is unsupported and must not be tested as another support dimension. Future upgrades require an explicit PR, not a floating channel, automatic nightly fallback or tolerance range.

**Cargo metadata decision:** remove all first-party `rust-version` declarations, including inherited declarations. This field is a minimum version declaration, not an exact compiler pin; retaining it at 1.98.1 would retain the notion the maintainer asked to remove. Rust editions retain their intrinsic language requirements. Do not change edition 2024/2021, resolver 3, Rust features, crate names, dependency versions or lockfiles. Do not add a `build.rs` compiler-version restriction, runtime version check, or a global Rustup override. Qualification verifies the exact compiler at the engineering boundary. Project-installed Cargo developer tools use this release too; already installed user tools are not automatically rebuilt/uninstalled.

### 2.2 Traceability

| Invariant | Observable positive and counterexample | Implementation | Acceptance |
|---|---|---|---|
| I01 Exact selection | Ordinary commands in the repo use 1.98.1; wrong effective compiler is rejected by validation, no alternate build launched. | §6.1–6.3 | B02, F01, T01, T09 |
| I02 One compiler, all crates | All 16 owned manifests (root + three member + twelve isolated) omit explicit minimum-version metadata; no inherited/dangling field. | §6.1 | F01, F02, T02 |
| I03 Installer safety and idempotency | Fresh install chooses one exact toolchain; second run installs nothing; missing component repairs only it; preexisting unrelated user default remains; skip flags obey contract. | §6.3 | U01–U08, T01 |
| I04 No residual active qualification | No active old/floating compiler selection, jobs, conditional compatibility guards, documentation or aliases; every inventory match accounted for. | §5–7 | F03, T02, T10 |
| I05 Quality preserved | All retained job commands, feature regimes, coverage floor, required real-boundary oracles/CI remain. No timed run. | §6.2, §9 | T03–T09 |
| I06 Evidence truthful | Old receipt remains byte-identical; new seven-command T7-F2 receipt has new schema and exact argv, rejects missing/extra/nonzero/wrong commands and old receipt as current acceptance. | §6.5 | U09–U13, T02, T06 |
| I07 No semantic drift | Production Rust executable tokens unchanged, only qualifying comments if necessary; dependencies and persisted fixtures unchanged; no public API or serialization changes. | §6.1, §6.4 | F02, T02–T05 |
| I08 No accidental toolchain switch in a child build | Current-main builds against an old source checkout select the exact current pin; old receipt identity remains historically accurate, not relabeled. | §6.4 | F03, U14 as applicable, T06 |
| I09 Safe delivery | Only scoped tracked changes, protected required status `rust` remains, no obsolete required check workaround or merge. | §8–12 | T09–T10 |

For each invariant record expected, actual, command, exit status and immutable tested revision. These invariants are separate from numerical coverage.

### 2.3 Failure/state boundaries

| State / risk | Required behavior |
|---|---|
| No Rustup installed | Fresh bootstrap must install Rustup itself with `--default-toolchain none` and no shell-profile edit, then install only the pin with the required components. Never install stable as a side effect. |
| Pin installed, missing components | Use existing component detection and add only the missing components to the pin. No toolchain reinstall. |
| Existing unrelated toolchain/default | Preserve it. Do not uninstall old host toolchains, alter global default if present, modify shell profiles, clean shared caches or override another project's environment. |
| Explicit `--skip-rust` with tools requested | Do not bootstrap, install a toolchain or components; verify the pin is already available before invoking Cargo tools. Missing pin is an actionable nonzero error; no ambient fallback. Both skip flags together do not require a Rust user or toolchain. |
| Wrong effective compiler/override | Reject validation before building; use a task-local clean environment or explicit pin after recording the conflicting setting. Do not edit global Rustup configuration. |
| Missing network/dependency/CI permissions | Classify blocker; no alternate version, dependency relaxation, or false PASS. Continue safe independent work. |
| Old acceptance/receipt or modified source | Reject as current acceptance; use original source revision to reproduce historic analysis, not a newly issued receipt pretending to be the original. |
| Unknown residual or compiler-related code branch | Apply decision matrix; no architectural improvisation or warning suppression. |
| Crash during installer | Existing idempotent mock/real state semantics remain; next invocation detects actual installed components. No new destructive cleanup. |

Durable search storage, crash publication, concurrency, cancellation, query overflow/limits, codec migration and distributed protocol behavior are not changed here. Existing regressions cover them. No new search fault-injection matrix is justified; installer and qualification boundaries are the actual feature under test.

## 3. Explicit scope and exclusions

**In scope:** all first-party Rust manifests, repo/toolchain selection, setup/install scripts and their mocks, CI Rust toolchain jobs, active benchmarks/adapters/probes including frozen-history distinctions, live QA command producers and consumers, prospective instructions and source comments, local/CI acceptance of the change, read-only inventory/receipt preservation, and new narrow verification tests. Document this pre-D01 dependency in the distributed roadmap without changing D01 scope or any W0 gates.

**Not authorized:** upgrading dependencies (including ICU, robust, Criterion, Tantivy, AWS SDK or any transitive crate), refreshing lockfiles, upgrading Rust beyond 1.98.1, converting compatibility-era Rust code to let-chains or newer APIs, dependency/feature changes, clippy allow attributes, changing production Rust tokens, new services, etcd, Valkey, distributed functionality, release changes, changing RustFS topology or repeat counts, host tuning, Criterion measurement, real comparative campaigns, altering statistical policies or archived data, branch protection changes, CI trigger redesign, global uninstall/cleanup or deleting prior logs. Do not solve old issues simply because they become possible with a newer compiler. Separate dependency modernization can be planned later with its own semantic tests.

## 4. Worktree, identity, and pre-implementation correctness gate

Run in Bash from the existing clone. Store logs in a unique task directory outside the worktree and outside shared benchmark targets. Do not use `git reset --hard`, `git clean`, `git stash`, broad `cargo clean`, deletion of user files or force-push. Use full Git history; if shallow, fetch required history without changing other branches.

```bash
set -euo pipefail
REPO=$(git rev-parse --show-toplevel)
cd "$REPO"
git remote get-url origin
git fetch origin main
REVIEW_BASE=66cd0d61654c54aad32ca9d98d3eca62919718d7
BASE=$(git rev-parse origin/main)
git merge-base --is-ancestor "$REVIEW_BASE" "$BASE"
git log -1 --oneline "$BASE"
git diff --name-status "$REVIEW_BASE" "$BASE"
git status --porcelain=v1 --untracked-files=all
TASK=$(mktemp -d "${TMPDIR:-/tmp}/quervant-pre-d01-rust.XXXXXXXX")
BRANCH=dev/pre-d01-single-rust-toolchain
# If a branch/worktree already exists, use D02 instead of this command.
git worktree add -b "$BRANCH" "$TASK/repo" "$BASE"
cd "$TASK/repo"
export QUERVANT_PRE_D01_EVIDENCE="$TASK/evidence"
mkdir -p "$QUERVANT_PRE_D01_EVIDENCE"
printf '%s\n' "$BASE" > "$QUERVANT_PRE_D01_EVIDENCE/base.txt"
git rev-parse HEAD^{tree} > "$QUERVANT_PRE_D01_EVIDENCE/base-tree.txt"
```

Verify remote identity is the intended repository (SSH or HTTPS), current `main` includes the W0 merge, and any base advancement is handled by D01. Record `BASE` and tree, initial branch cleanliness, prior PR status and repo path. If any local branch exists, inspect first (D02). Do not replace another branch. No broad baseline suite. A pinned compiler may already be installed; verify it, installing only exact pin/components if missing under D03.

```bash
rustup toolchain list
rustup run 1.98.1 rustc --version --verbose
rustup run 1.98.1 cargo --version
# Install only if needed, and never the previous compiler:
# rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview
```

Before any edits:

1. Complete §5 inventory and compare it with the source anchors in §1. Read current `AGENTS.md`, `docs/TESTING.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, both workflows and all affected files. This approved task explicitly supersedes the old two-compiler instructions only. Do not follow archived commands even if they appear imperative.
2. Produce an invariant-to-file/test mapping using §2. Identify exact old commands, inherited metadata, jobs, receipt counts, historical assertions and dependencies. Challenge counterexamples: fresh bootstrap installing stable implicitly; installer running cargo in an unrelated cwd; hidden qualification receipt count still 11; a standalone probe retaining metadata; a cache built with different compiler reused; old CI required status left orphaned. Record the answer for each. If an unhandled active source requirement is discovered, apply D05/D06/D10/D18 rather than invent a design.
3. Capture the before inventory, source hashes, manifest/lockfile roster, archived evidence tree IDs and CI step/triggers inventory. Baseline checks B01–B03 establish identity, syntax and available tooling, not feature acceptance. Do not run any legacy command to demonstrate a failure.

## 5. Exhaustive inventory and residual audit (mandatory)

The source review in §1 is a seed, not an allowlist of all possible matches. Perform a complete local scan of **tracked** files, including dotfiles, Rust source and tests, shell/Python and other script languages, build/config templates, all independent Cargo projects, docs, CI, fixtures, lockfiles, archived source and results. Git history/untracked generated target artifacts are not current source; enumerate those separately only as needed. Never search only `.github`, never use global replacement.

Execute the following in the isolated checkout before changes, and again after candidate freeze. `git grep` exit 1 means no matches; any other nonzero is a scan failure. Do not mask errors with `|| true`. These expressions intentionally overmatch data and ordinary prose. They are a discovery mechanism, not the final policy classifier.

```bash
E=$QUERVANT_PRE_D01_EVIDENCE
TAG=before # change to after for final committed candidate
export LC_ALL=C
git ls-files -z > "$E/$TAG-tracked-paths.nul"
git ls-tree -r HEAD > "$E/$TAG-tree.tsv"
scan() {
  local label=$1 pattern=$2 rc=0
  git grep -nI -i -E -e "$pattern" -- . > "$E/$TAG-$label.txt" || rc=$?
  if ((rc > 1)); then return "$rc"; fi
}
scan policy 'msrv|minimum[ _-]+(supported[ _-]+)?rust|rust[ _-]+minimum|rust[-_]version|1[.]85([.]0)?|both[ _/-]+toolchains|multi[ _-]+toolchain|two[ _-]+toolchains|older[ _-]+compiler|minimum[ _-]+compiler|stable[ /+-]+msrv'
scan selector 'rustup|RUSTUP_TOOLCHAIN|rust-toolchain|rust_toolchain|rustc[ _-]+version|rustc_version|rustversion|cargo[[:space:]]+[+]|rust-toolchain@|toolchain[[:space:]]*[:=]|channel[[:space:]]*=|stable[ _-]+rust|rust[ _-]+stable|stable[ _-]+toolchain|nightly|beta'
scan t7 'T7F2_QA_INCOMPLETE|T7F2_ACCEPTANCE_INVALID|pr15i-d3c-t7f2-acceptance-v1|pr15i-d3c-t7f2-acceptance-v2|acceptance_gate[.]py|freeze_gate[.]py|len[(].*qa'
scan compatibility 'clippy[[:space:]]*::|#\[.*(rustversion|version)|rustc[[:space:]]+--version|cargo[[:space:]]+--version|CARGO_HOME|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|--manifest-path|cargo[[:space:]]+install'
scan old_ci 'required_status_checks|check-runs|status[ _-]+checks|needs:|jobs[.]msrv|CI[[:space:]]+matrix'
python3 - "$E/$TAG-tracked-paths.nul" > "$E/$TAG-paths-of-interest.txt" <<'PY'
import pathlib, sys, os, re
paths = pathlib.Path(sys.argv[1]).read_bytes().split(b'\0')
for raw in paths:
    if not raw: continue
    p = os.fsdecode(raw)
    if re.search(r'msrv|1[.]85|rust-toolchain|rust_toolchain|Cargo[.]toml$|Cargo[.]lock$|(^|/)AGENTS[.]md$|(^|/)[.]github/|(^|/)[.]cargo/|(^|/)clippy[.]toml$', p, re.I):
        print(p)
PY
```

Review additional exact occurrences of every name or alias identified by this scan; search command argument arrays, generated manifest strings, encoded templates and workflow dependencies, not just literal shell text. Look for implicit `stable` when code launches `cargo` with `cwd` outside the pinned tree, rustup defaults, platform-specific installers, test fixture assumptions, Python test expectations and docs in archived paths that might actually be executable via current entrypoints. Use `git grep -F` for discovered symbols and `git log`/`git show` for frozen evidence. Inventory any non-text tracked paths by type and Git blob identity. Do not decompress/rewrite historical archives simply to erase strings; if an archive is executable input to current code, determine its actual role. Do not classify opaque active executable inputs as historical by default.

### 5.1 Mandatory classification ledger

Create `inventory.tsv` under task evidence (later publish a concise summary, see §11). For each active or ambiguous match record `path:line`, exact excerpt or symbol, classification, rule ID, disposition, proposed change or reason retained, and dependent test. For path names and binaries record path, blob, classification. Repeated matches in one identical generated receipt family may be grouped **only** when a baseline tree/blob identity proves all such archived content is preserved. Include counts by class, total scanned paths, full raw scans and exact exception list. No unclassified entries when claiming PASS.

| Class | Treatment |
|---|---|
| A — executable selector, manifest, CI, live QA producer/consumer | Apply exact transformations §§6–7. No old/floating toolchain execution remains. |
| B — prospective normative text or live instructions | Replace obsolete requirement; remove obsolete job checklist; keep other obligations. |
| C — historical report, data, receipt, frozen artifact or old design decision | Preserve bytes for sealed evidence. In mixed live docs label dated evidence or add explicit precedence note, not a new passing claim. Verify immutable path/tree equality. |
| D — non-policy match (float 1.85, stable ordering, upstream provenance, actual version observation, compiler version detection for provenance, source checksum) | Leave unchanged with rationale. Never erase true historical measurements or third-party requirements. |
| E — rejection test, audit pattern or change record specifically proving absence of the old policy | May mention legacy strings only as negative assertions or history; cannot launch an old compiler or reestablish support. |
| U — unknown/ambiguous or active frozen protocol dependency | D06/D10/D18; stop affected implementation, document exact conflict. No arbitrary exclusions. |

Preserve **all** preexisting `docs/pr-artifacts/**`, `benchmarks/studies/**` (configurations AND results), `benchmarks/reports/**`, frozen dataset/workload inputs and golden/binary/index fixtures byte-for-byte. New documentation for this PR under its own `docs/pr-artifacts/pre-d01-rust-toolchain/` is allowed. Historical scripts outside those paths remain subject to A/B/D/U; if code asserts a historical source hash, keep that check. No blanket exemption for executable code. If a file in a preserved path turns out to be an active runtime/CI input selecting the old compiler, D10 applies: preserve the artifact and request an explicit migration decision rather than edit a sealed object.

## 6. Implementation design (execute in order; no alternative designs)

### 6.1 Manifests, exact compiler and immutable dependency graph

1. Replace the entire root `rust-toolchain.toml` with the exact text in §2.1 (newline at EOF).
2. Delete the single `rust-version = "1.85"` from `[workspace.package]` in root `Cargo.toml` and the single `rust-version.workspace = true` from each member's `[package]` table. Do not add `rust-version = "1.98.1"`.
3. Delete the explicit `rust-version = "1.85"` from each following independent `[package]`. Preserve standalone `[workspace]`, all dependency constraints, feature and binary settings and lockfiles. These are **twelve** manifests in addition to the root and three members:

```text
benchmarks/pr15d/adapters/quervant/Cargo.toml
benchmarks/pr15d/adapters/tantivy/Cargo.toml
benchmarks/pr15f/reopen_probe/Cargo.toml
benchmarks/pr15i_0/mutation_probe/Cargo.toml
benchmarks/pr15i_a/remote_probe/Cargo.toml
benchmarks/pr15i_a/reopen_probe/Cargo.toml
benchmarks/pr15i_b/codec_lab/Cargo.toml
benchmarks/pr15i_b/remote_probe/Cargo.toml
benchmarks/pr15i_b/reopen_probe/Cargo.toml
benchmarks/pr15i_b/selected_probe/Cargo.toml
benchmarks/pr15i_c/score_probe/Cargo.toml
benchmarks/pr15i_c/stage_probe/Cargo.toml
```

**Manifest total:** twelve independent manifests (two adapters + ten probes/labs), root and three workspace members = **16** owned manifests. Use the literal list and tracked-tree inventory as authoritative. (The entire set was read at planning time.) Any newly discovered owned manifest is handled by D04; record the actual count. Preserve all first-party Cargo.lock bytes, even if older lockfile format or compatibility-era dependency choices remain. Do not run `cargo update` or `cargo generate-lockfile`. `cargo metadata --locked --no-deps` must pass for every manifest. A stale historical probe lockfile is classified via D07, not silently refreshed. A lockfile missing at BASE is not introduced solely by this change.
4. Core manifest comments: replace the `icu_casemap` comment with `# Full Unicode case folding (opt-in); retain the approved, pinned Unicode semantics.` Replace the `robust` comment only where it mentions the minimum compiler; preserve robust exact orientation, PR 12, and no hand-written orientation logic. Replace the Criterion comment with `# Statistical microbenchmark harness; keep the qualified benchmark dependency pinned.` Keep `icu_casemap = "=2.0.1"`, `robust = "1.2.0"`, `criterion = { version = "=0.7.0", default-features = false, features = ["cargo_bench_support"] }` and all adjacent dependencies identical. ObjectStore: replace `default MSRV build` with `default build` in the HTTP-only/TLS comment; do not change any TLS behavior. Similar first-party comments discovered by audit may be corrected by D05 only. **No functional `.rs` edits**; a compatibility-era implementation is valid on the new toolchain and need not be modernized. If active compiler-dependent cfg/build logic exists beyond this inventory, STOP under D06.
5. Validate first-party manifest parsed structure using Python 3.11+ stdlib `tomllib` and `git show "$BASE:$path"`: remove only root `workspace.package.rust-version` or member/isolated `package.rust-version` from the parsed baseline; the resulting full object must equal the parsed candidate. A member's `rust-version.workspace` parses as a nested value under `package['rust-version']`. Assert `edition`, resolver, all dependency specifications and feature tables identical. Compare all existing lockfile Git blobs/bytes. No lockfile edits allowed by this PR.

### 6.2 CI

In `.github/workflows/ci.yml`, delete the entire `jobs.msrv` mapping starting at `  msrv:` and ending immediately before `  rustfs:`. Delete no other job. Keep job IDs `rust`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework` unchanged; keep every existing command, `--ignored` selector, RustFS image digest/env, repeats, features, coverage thresholds, permission, trigger and action version. The `rust` setup already sets toolchain 1.98.1. Keep it. Add the following step **immediately after** setup of Rust in `jobs.rust`, before Formatting:

```yaml
      - name: Repository toolchain and installer contract
        run: |
          python3 tests/toolchain/check_policy.py
          python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
          bash tests/toolchain/test-install.sh
```

Implement those tests in §8. Python3 is already used by benchmark scripts on this runner; no new service or third-party package. Verify explicit exact toolchain pins in every retained `dtolnay/rust-toolchain` invocation across both workflows (3 in `ci.yml` after deletion and 2 in `comparative-adapters.yml`). Preserve comparative workflow `pull_request` paths, label gating, manual dispatch and real adapter smoke commands. That workflow will naturally be triggered by edits under `benchmarks/pr15d/**`; do not add the full-correctness label. The two workflows serve distinct assertions; do not add overlapping `push` triggers. No old job alias, stub, dummy green status, alternative job name or workflow dispatch to retain it.

Read repository rulesets/branch protection for references to the deleted status. Planning observation: ruleset 24886640 requires `rust` only; retain exactly that context. If an additional classic/ruleset context requires the deleted job, D11. Do not change external settings or bypass protections. If read permissions are unavailable, report the limitation and inspect observable merge/required-check status; do not assert the settings were verified.

### 6.3 Installer: preserve ownership and idempotency

Reuse `install.sh` functions `run_user_env`, `mock_has`, `mock_add`, `rustup_toolchain_install`, `rustup_component_installed`, `setup_target_user`, existing privilege boundary and mock-state marker. No Python dependency in installer; no toolchain manager abstraction. Put one readonly constant near `SCRIPT_DIR`:

```bash
readonly PROJECT_RUST_TOOLCHAIN=1.98.1
```

The root pin is authoritative; the regression guard independently proves this literal matches it. Explicit changes:

- Update header/help/logs to refer to **one** pinned toolchain and required components. Keep all flags and OS mappings.
- In both the mock and real Rustup bootstrap commands in `install_rustup()`, add `--default-toolchain none` to the existing `-y --profile minimal --no-modify-path`. Do not change bootstrap URL, privilege, temporary cleanup or shell-profile behavior. This prevents the bootstrap from implicitly installing a floating toolchain. Existing Rustup discovery stays intact.
- In `rustup_toolchain_installed()`, keep mock `mock_has`; replace regex matching of the requested toolchain in the real branch with exact token or exact token + `-` host suffix matching, e.g. `awk -v tc="$tc" '$1 == tc || index($1, tc "-") == 1 { found=1 } END { exit !found }'` over `rustup toolchain list`. Do not accept `1X98Y1` or `1.98.10`. Preserve installed-component name handling (`llvm-tools-preview` maps to `llvm-tools`).
- `install_rust()`: call `rustup_toolchain_install "$PROJECT_RUST_TOOLCHAIN" rustfmt clippy llvm-tools-preview` exactly once, delete the second call. Preserve `--skip-rust` early return. Set a **missing** global default to the exact pin only, both mock and real, using the existing absence check; replace every old `stable` default write/log with the constant. If a global default already exists, leave it unchanged. Project `rust-toolchain.toml` and explicit cargo commands determine the compiler independently. Do not set a directory override.
- `install_cargo_tool()`, `cargo_run_bin_installed()`, `install_cargo_run_bin()`, `sync_cargo_bin_aliases()` must invoke `"$CARGO_CMD" "+$PROJECT_RUST_TOOLCHAIN"` before `install` or `bin`, including `sh ... exec "$@"` arguments in alias sync. Keep flags and `--locked`; preserve installed-binary detection and `--without-flamegraph`. No tool install uses ambient cargo. For mock mode preserve existing no-execution guarantees; emitted commands include the pin.
- In `install_cargo_tools()` when `SKIP_RUST=1` and `SKIP_TOOLS=0`: resolve `RUSTUP_CMD` and `CARGO_CMD` as in the existing Rustup discovery (prefer paired binaries in target user's `.cargo/bin`; otherwise use target user's `command -v rustup` and `command -v cargo`). Do not call `install_rustup()` or perform a download. In mock mode set both commands to the existing mock names. Require `rustup_toolchain_installed "$PROJECT_RUST_TOOLCHAIN"` before any cargo-tool operation; fail through `die` with the exact missing pin and instruction to run without `--skip-rust`. In real mode verify `cargo +1.98.1 --version` via `run_user_env` before installing tools; check release token equals `1.98.1`. In mock mode use state membership and printed pinned commands, no real Rustup/Cargo subprocess. If both skip flags set, no Rustup check or bootstrap. The same exact version check applies in normal real install before cargo tools. An already-installed Cargo developer tool may be reused without claiming its historic build compiler.
- No global Rustup default replacement when one exists. No uninstalls (including 1.85), OS package changes, sudo behavior change, removal of existing tool/cache state, or new env var to allow arbitrary versions.

Use the existing mock CLI for deterministic tests. Do not perform a real OS package installation or require root. The actual selected Rustup commands and a real pinned Cargo metadata/build/test path establish the relevant boundary; simulated fresh installation tests verify argv without network.

### 6.4 Build scripts, adapters and benchmark provenance

Inventory all runnable entry points, including `benchmarks/scripts`, `benchmarks/quervant_bench`, `benchmarks/pr15*`, `crates/quervant-core/tests/m1_compat/run.sh`, `.cargo`, and test fixture generators. Apply these exact rules:

1. Commands selecting `+stable`, `+1.85.0`, `+1.85`, or an alias for those versions for **current code**: if the old command is redundant with a retained pinned command for the same targets/features/flags, delete only the redundant command and any paired count/label/receipt expectation (see D05/D10); otherwise replace the selector with `+1.98.1`. Commands with no selector and a repo-root/current subtree cwd inherit the pin; leave them unchanged. Never replace a unique feature/configuration check with nothing.
2. For current-main code building a **historical source revision** (e.g. pinned Quervant A/B builds or M1 compatibility fixtures) in an isolated old worktree, propagate the exact selected compiler without modifying that checkout: if using `cargo`/`rustc` directly in a different worktree cwd, supply `+1.98.1` in argv or `RUSTUP_TOOLCHAIN=1.98.1` in the existing child-process environment (choose argv for direct shell calls, the existing environment for Python runner subprocess groups including identity probes). Keep source revision, environment hashing, lockfile/feature flags, working directory and command boundaries intact. For M1 `run.sh` the observed `cargo build --manifest-path "$BASE_WT/Cargo.toml"` is launched from the current root; confirm actual cwd before changing. If a sealed protocol mandates a different compiler as a historical input, do not silently alter it; current-main launch must not execute that old compiler; D10 applies. Do not rerun sealed historical campaigns in this PR.
3. BM-10 preparation hashes the root toolchain file and actual `rustc`/`cargo` versions; do not weaken or bypass that identity, do not relabel source commits, and do not change existing benchmark configs/results. If any current launch path starts a child under an old root with a floating pin, enforce the selected version at that child boundary and test argv/env using existing mocked subprocess tests, not real acquisition. Ensure metadata reflects actual compiler; an unsupported effective compiler is a blocked build, not a silent fallback. Reuse existing `MeasurementBlocked` for live BM-10 setup failures if this boundary must be changed. Preserve cache identity and admission on environment/toolchain changes.
4. Preserve existing source-proven historical fixture tokens and recorded toolchain values. A test that parses an old recorded version is not testing compiler compatibility. If a legacy source-proof comparison is tied to exact old source bytes, execute the historical replay only on the recorded source revision; do not rewrite digest anchors. Do not introduce a second execution framework or speculative version negotiation.

### 6.5 T7-F2 live qualification command/receipt correction (required, not optional)

At BASE, `benchmarks/pr15i_d3_c_t7_f2/acceptance_gate.py::main` schedules 11 QA commands and produces schema `pr15i-d3c-t7f2-acceptance-v1`; `freeze_gate.py::prepare_final` checks `len(qa) == 11`. Removing four calls without changing the consumer would break qualification. Simply changing 11 to 7 while continuing to advertise the old schema would obscure the changed evidence contract. Make this narrow forward change:

- In `acceptance_gate.py`, define `QA_COMMANDS` (tuple of tuples) at module level and `ACCEPTANCE_SCHEMA = "pr15i-d3c-t7f2-acceptance-v2"`. Preserve original two Python commands and five current compiler commands, in the exact order below. Use explicit `+1.98.1` for the five Cargo commands, to prevent ambient selection. Pass `[list(command) for command in QA_COMMANDS]` to the existing `check_qa` (so JSON receipt argv remains a list). Check the exact seven receipts with the function below; preserve `--run-qa` required, output exclusivity, nonzero propagation, exact 60 named tests and 13-file source inventory. Do not issue an acceptance receipt on a failure.

```python
QA_COMMANDS = (
    ("python3", "-m", "unittest", "discover", "-s", "benchmarks/pr15i_d3_c_t7_f2", "-p", "test_*.py", "-v"),
    ("python3", "-m", "unittest", "discover", "-s", "benchmarks/pr15i_d3_c", "-p", "test_*.py", "-v"),
    ("cargo", "+1.98.1", "fmt", "--all", "--", "--check"),
    ("cargo", "+1.98.1", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"),
    ("cargo", "+1.98.1", "test", "--workspace", "--all-targets"),
    ("cargo", "+1.98.1", "llvm-cov", "--workspace", "--all-targets", "--fail-under-lines", "85"),
    ("cargo", "+1.98.1", "doc", "--workspace", "--no-deps"),
)
```

- In the same module define `validate_qa_receipts(qa)`: require `type(qa) is list`, length equals `len(QA_COMMANDS)`; each entry is dict with `argv` exactly equal to `list(expected_command)` in order, `type(exit) is int` and `exit == 0`, `sha256` a string matching `re.fullmatch(r"[0-9a-f]{64}", ...)`. On any violation raise `SystemExit("T7F2_QA_INCOMPLETE")`. Do not validate only the count. Call after `check_qa`. The digest remains the captured subprocess stdout digest; no fabricated receipts in production. Use `ACCEPTANCE_SCHEMA` in the newly emitted receipt.
- In `freeze_gate.py`, import acceptance_gate using the existing package-or-local import pattern. In `prepare_final` require the new schema, `status == "PASS"`, `tests_run == 60`, and exact `tests == list(C.MANDATORY_TEST_IDS)` (import constants if needed). Require `source` is a dict with exactly `FILES` keys and matching current digests. Invoke `validate_qa_receipts`; convert its rejection to `SystemExit("T7F2_ACCEPTANCE_INVALID")`. Preserve existing source mismatch error `T7F2_ACCEPTANCE_STALE:{f}`, output exclusivity, freeze record format (`pr15i-d3c-t7f2-freeze-v1`, whose existing shape and digest semantics are unchanged), current commit ancestry and exact Git blob/current-byte checks in `verify`. Never accept a v1 acceptance as current v2 qualification. Keep `prepare` (preliminary source-only receipt) and its tests unchanged. If other *live* consumers discovered in §5 require the old acceptance schema/11-command count, apply D05 only when it is the same exact receipt validation with no historical input; otherwise D10.
- Do not change the historical freeze/acceptance archives, policy analysis, 60-name roster, 13-file roster, strategy selection, statistical evidence or replay behavior. A historical freeze bound to the original source must continue to be validated on its original recorded checkout; current-main `verify` must not relax exact byte equality merely because the QA implementation changed. Document this historical-replay boundary in the new policy report and any affected active README. Do not rewrite original hashes or artificially issue new historical acceptance. Do not invoke T7-F2 `--run-qa`, `--prepare-final`, official campaign runner or real timing for this PR. Test the command producer/consumer deterministically; use normal single-compiler QA separately.
- Add regression cases in the existing `test_acceptance_gate.py` and `test_freeze_gate.py` files (so `FILES` stays 13). Retain the exact 60 named legacy tests; new cases are discovered by the ordinary Python discovery invocation and explicit focused test invocation, not added to the frozen 60-name roster. Test §8.3. The new schema asserts the updated QA protocol only; it is not evidence that a historical benchmark became requalified.

## 7. Documentation and precedence (mandatory, whole repository)

Create one concise normative developer policy at `docs/RUST_TOOLCHAIN.md`. Use the following meaning without adding unrelated rules:

> All Quervant workspace crates and first-party benchmark adapters/probes use exactly Rust 1.98.1 for development, builds and qualification. `rust-toolchain.toml` pins that version plus rustfmt, clippy and llvm-tools-preview. There is no separately supported minimum compiler release and no older-compiler CI or local test matrix. Do not use floating channels. Run ordinary Cargo commands from the pinned repository root; use the explicit pin when invoking tools outside it. Verify actual `rustc` and `cargo` versions before qualification. Change the pin, installer, CI and relevant commands together only in a separately reviewed toolchain-upgrade PR. Preserve locked dependencies and existing feature, coverage, and real-boundary correctness gates. Historical receipts and source-specific plans describe their execution-time conditions and are not present-day compatibility instructions. Old source-pinned receipts remain immutable; reproduce them only under their recorded historical contract, outside normal current qualification.

Document `rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview`, `rustc --version`, `cargo --version`, installer mock/skip behavior, no global override/uninstall, explicit pin for child builds, and link AGENTS/TESTING. Do not imply an exact compile-enforcement mechanism exists in Cargo itself. Link from README and AGENTS.

Specific edits (then sweep all residual active references under §5):

| Document | Required modification |
|---|---|
| `README.md` Development | Replace unspecified edition-2024 stable setup instruction with pinned 1.98.1 and link `docs/RUST_TOOLCHAIN.md`. Keep existing commands, add explicit version checks. |
| `AGENTS.md` Mandatory local validation | Replace entire old two-toolchain bullet with single exact policy and link; preserve all other mandatory local gates, CI semantics, coverage floor and real-boundary obligations. Clarify default/all-feature regimes are not compiler variants. |
| `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` | §3G terminal example: `Full multi-toolchain/feature matrix` → `Full required feature matrix on the pinned Rust toolchain`. Add requirement under current-main inspection to read the pin and never prescribe older/floating releases; future plans must identify exact supported pin and actually used compiler. Do not change authoring/STOP/readiness gates. |
| `docs/TESTING.md` | Add single-toolchain policy near mandatory coverage/CI. Convert current runnable `cargo +stable` examples (PERF-07-F at baseline lines 406–414) to `cargo +1.98.1` or ordinary `cargo` from repo root; keep flags. Keep historical reports/coverage values. |
| `docs/ROADMAP_V01.md` | Prospective 15A `green stable/MSRV` → `green pinned-toolchain`; prospective 15F `rust`, `msrv`, `rustfs` → `rust`, `rustfs`. Historical implementation/status clauses retain observed compiler/job outcomes and are explicitly execution-time history. |
| `docs/PERF_OPTIMIZATION_ROADMAP.md` | Replace prospective stable/MSRV checks at common acceptance and milestone-exit rules with pinned toolchain. Retain all historical PERF performance/test outcomes and receipts. No new performance work or reopening retired investigations. |
| `docs/PERF_OPTIMIZATION_PLAN.md` | Replace prospective stable/MSRV QA wording at ~line 149 with default/all-feature pinned-toolchain QA, all other requirements unchanged. |
| `docs/PR14_PR15_COMPLETION_SERIES.md` | Replace prospective 14C stable/MSRV gate with pinned compiler gate; historical status paragraph stays. |
| `docs/benchmarking/BENCHMARKING_ARCHITECTURE.md` | Replace source/build qualification example `Rust/MSRV checks` with `pinned Rust toolchain checks`, preserve actual toolchain/source provenance. |
| `docs/benchmarking/BENCHMARKING_ROADMAP.md` | Add precedence note distinguishing historical BM acceptance records from current policy; leave numeric/test outcomes unchanged. |
| `benchmarks/README.md` | Current compile gates use exact 1.98.1 only; Criterion pin remains, remove current compatibility claim. Keep historical version/provenance reports. |
| `benchmarks/pr15d/README.md` | Mark A1 dependency/toolchain correction and old adapter test status as historical where applicable; current Comparative CI paragraph names retained `rust` and `rustfs` only. Do not correct unrelated historical Tantivy version or rewrite protocol. Link current policy and preserve trigger semantics. |
| `docs/decisions/PR04_ANALYZER_PARAMETER_DECISIONS.md`, `docs/decisions/PR04_ANALYZER_PARAMETER_APPROVAL_AMENDMENT.md` | Add a dated precedence note at top immediately after status/authority: original compiler constraints and commands are historical/superseded for new work by `../RUST_TOOLCHAIN.md`; approved exact dependency selections, Unicode identity, licensing, and all analyzer/format semantics remain binding; no upgrades authorized. Keep the original decision table and execution-time verification facts unchanged. For unambiguously current instructions outside dated history replace obsolete compiler gates. |
| `docs/distributed/ROADMAP.md` | In baseline/design authorities add a pre-D01 link to `../RUST_TOOLCHAIN.md`: use exact 1.98.1, prepare/merge this policy PR before D01 implementation; no change to D01–D15 dependencies, W0 gates, feature scope or status. Do not mark the pre-D01 PR DONE before evidence. |

For mixed docs, add the exact semantics of the precedence note once near the opening: "Toolchain policy for new work is defined in [Rust toolchain policy](relative-path). Dated implementation/qualification entries below retain the conditions and outcomes recorded at the time; they do not impose additional compiler support today." Do not append misleading 1.98.1 labels to old 1.85 receipts. In active docs outside the explicit table, apply D05 to clear forward-looking commands and requirements, and D09 to history. Any unresolved contradictory normative requirement not captured by these rules: STOP and record the authority conflict. Historical PR artifacts and benchmark reports retain their original bytes, no sweeping edit through them.

## 8. New acceptance tests and permanent guard

Use only Python standard library and Bash; do not add Rust/Python dependencies, create a new framework, or test a second compiler. New files are `tests/toolchain/check_policy.py`, `tests/toolchain/test_policy.py`, and `tests/toolchain/test-install.sh`. The checker is narrow and runs on each ordinary Rust CI job as specified in §6.2. Preserve `benchmarks/scripts/test-scripts.sh` and its historical contract; new installer tests do not belong to that benchmark script count.

### 8.1 Exact policy guard

`check_policy.py` uses `Path(__file__).resolve().parents[2]` as repo root, `subprocess.run(..., cwd=root, check=True, capture_output=True)` and `tomllib`. Define three testable functions:

- `read_pin(root: Path) -> str`: load `rust-toolchain.toml`, require only `[toolchain]` keys `channel`, `profile`, `components`, a release token matching `[0-9]+\.[0-9]+\.[0-9]+` by fullmatch (no alias or suffix), `profile == "minimal"`, exact component list `["rustfmt", "clippy", "llvm-tools-preview"]`. Return channel. A deliberate future toolchain upgrade will change the root value and synchronized literals; today's candidate must be exactly 1.98.1 independently checked in the terminal gate.
- `validate_manifests(root: Path, paths: list[str]) -> None`: receive paths from `git ls-files -z -- 'Cargo.toml' ':(glob)**/Cargo.toml'`, decode using `os.fsdecode`, deduplicate, require root and three named workspace manifests present. Parse each tracked manifest; reject any `rust-version` key in `[package]` or `[workspace.package]` (including inherited table form). Reject missing/unreadable files or invalid TOML. Do not inspect third-party registry metadata. Do not count dependency fields as project-level policy.
- `validate_versions(pin: str, rustc_output: str, cargo_output: str) -> None`: first line split into tokens, require respectively `rustc` and `cargo` as first token and exact pin as second; require two tokens or more. Reject `1.98.10`, wrong compiler, nightly/suffix, unavailable output, nonzero subprocess status. No subprocess launches another compiler to test rejection.

`main()` reads the pin, checks manifest policy, reads the single `readonly PROJECT_RUST_TOOLCHAIN=<release>` declaration in `install.sh` (anchored full-line regex; require exactly one declaration and its literal equals pin), runs actual `rustc --version` and `cargo --version` in repo root, validates, prints `QUERVANT_TOOLCHAIN_POLICY_PASS version=<pin> manifests=<count>` and exits 0. On malformed config, mismatch, missing executable, bad subprocess exit or invalid manifest, print a useful path/field/version diagnostic to stderr and exit nonzero. Avoid stack traces for expected policy failures. `if __name__ == "__main__": ...` entrypoint. No writes. Do not rely on a global `rustup default`, PATH alias or a hardcoded set of 16 in the permanent guard; inventory all tracked owned manifests. Verify 16 at current BASE in evidence. Do not run `rustup` to install anything in this checker. Keep the policy file usable in future explicit pin-upgrade PRs. Verify today’s literal pin in the terminal preflight.

`test_policy.py` imports this module (normal unittest discovery in its own directory). Use temporary TOML files or pure string fixtures; no real external process or alternative compiler. Required cases: valid root and member without declaration; root `workspace.package.rust-version` rejects; direct package declaration rejects; `rust-version.workspace = true` rejects; additional nested independent manifest rejects; missing/invalid TOML rejects; floating alias pin rejects; omitted coverage component rejects; correct compiler version tokens pass; old/mismatching/future/suffixed or malformed compiler/Cargo token rejects. Test both Rust and Cargo mismatch separately. Add assertion that installed mock test paths cannot be mistaken for active manifests only if such case exists; do not change classification. Run `python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v` locally and in the CI step in §6.2. Check actual normal `cargo` selects the correct toolchain independently in T01.

### 8.2 Installer behavior matrix

`tests/toolchain/test-install.sh` is an executable Bash script (`set -euo pipefail`) using `ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)` and an owned fresh `mktemp -d` directory per run. `trap` cleans only its own temporary root. Run as ordinary developer user, not root; if the operator runs tests as root, use an existing explicitly selected non-root user with an isolated accessible worktree or report BLOCKED, never fabricate a passwd user. Reuse real `install.sh --mock --skip-os --pm apt --os-id ubuntu --mock-state "$state"`; invoke as `bash "$ROOT/install.sh" ...`. Mock setup already uses the user's real HOME for identity but performs no sudo/package-manager/rustup/cargo effects. Capture stdout/stderr and exit for every case; use fixed-string checks of state files (`grep -Fx`) and emitted argv, not only a success message. The exact output quoting is determined by existing `print_cmd`; verify the command tokens in the log, not fragile whitespace. Use a different state directory for each independent case. Assert no log emits an actual old or floating-toolchain selection (match argv such as `toolchain install`, `component add --toolchain`, `rustup default`, `cargo +...`, not the word `stable` in unrelated text). Use `diff -ru` or hashes to prove seeded user-default/old-toolchain state preserved; do not compare logs that legitimately differ.

| Test | Setup / command (in addition to common mock arguments) | Exact expected assertions |
|---|---|---|
| U01 Fresh | New mock state, no skip flags. | Exit 0; rustup-init argv contains `--default-toolchain none`, `--no-modify-path`; one toolchain install with `1.98.1`, components rustfmt/clippy/llvm-tools-preview; `toolchains` contains exactly one line `1.98.1`, `components-1.98.1` contains those three names exactly, `default` exactly `1.98.1`; all three Cargo tool installs and alias sync explicitly use `+1.98.1`; existing expected cargo-tools state present. No floating/old selection. |
| U02 Idempotency | Repeat U01 on same state, without reset. | Exit 0; no rustup bootstrap, toolchain install, component add, `rustup default` mutation or `cargo install` commands; alias sync allowed and pinned; state bytes unchanged. |
| U03 Component repair | After U01 delete only `llvm-tools-preview` line from owned mock component file, leaving two others. Run with `--skip-tools`. | Exit 0; exactly one `component add --toolchain 1.98.1 llvm-tools-preview`; no install or default mutation; exact three restored component lines. |
| U04 Existing global default | Initialize mock state using U01; replace only owned mock `default` file with sentinel `other-toolchain` and add `other-toolchain` to mock toolchains; run again. | Exit 0; no default mutation/uninstall; both toolchain state entries preserved; pinned Cargo selection despite unrelated default. Do not actually install sentinel. |
| U05 Existing other toolchain only | Initialize mock state, remove only pin from mock `toolchains` file and its component file, seed `other-toolchain` and default sentinel, run `--skip-tools`. | Exactly one pinned install; no other installation, no default mutation; both names present after. |
| U06 Skip Rust, pin present | U01 state; remove a single installed mock cargo-tool entry (e.g. cargo-llvm-cov), then run `--skip-rust`. | Exit 0; no Rustup bootstrap/install/component/default operation; exactly missing Cargo tool installed with `+1.98.1`; pinned alias sync. |
| U07 Skip Rust, pin absent | Fresh mock state, `--skip-rust` (tools not skipped). | Nonzero with missing exact pin diagnostic; no rustup bootstrap/install or cargo installs/alias sync; no toolchain fabricated. |
| U08 Skip both | Fresh state, `--skip-rust --skip-tools`. Also test `--without-flamegraph` on another fresh state with normal Rust install. | First exits 0 without toolchain/default/cargo tool records or operations. Second installs exactly pin/components and other Cargo tools but not flamegraph. |

Additionally run `bash -n install.sh tests/toolchain/test-install.sh` (invoke `bash -n` separately per file; Bash accepts subsequent args as positional parameters, not additional files). Verify mocked root refusal / reset ownership checks in existing installer logic by preserving their implementation and not broadening removal behavior. Optional tests may assert `--reset-mock` rejects an unmarked nonempty temporary directory and preserves its marker file; if added, use own isolated state only. Do not introduce real sudo/network tests just to prove a mocked command.

### 8.3 Historical QA producer/consumer tests

Add these test methods to the existing test modules without changing `MANDATORY_TEST_IDS` or `FILES`. Refactor only the pure validation into `freeze_gate.validate_final_acceptance(ar)` as described below so tests can call it without touching `target/pr15i-d3-c/t7f2/acceptance-final` or creating historical freeze evidence. In `prepare_final`, read the existing acceptance JSON, call the helper, then execute the same exclusive publication/digest logic. Helper checks new schema, exact named roster/count, source dict keys and actual digests, exact successful QA receipts. On shape/schema/QA mismatch `T7F2_ACCEPTANCE_INVALID`; on mismatched digest of a known `FILES` key `T7F2_ACCEPTANCE_STALE:{f}`. No old schema accepted as current qualification.

| Test | Case and oracle |
|---|---|
| U09 `test_single_toolchain_qa_roster` | Independently construct literal seven-command expected list from §6.5 in the test, assert exact argv order and count. Patch `subprocess.run` in acceptance module, return synthetic zero exit with distinctive stdout per command. Call `check_qa` with the actual list, assert seven calls, exact `shell=False` and capture behavior, expected output hashes using hashlib, successful validation. No real subprocess or QA suite. |
| U10 `test_qa_receipt_rejects_wrong_entries` | Start from seven exact synthetic zero-exit receipts with valid hashes. Independently mutate one field at a time: missing, extra, duplicate, reordered, wrong selector token, wrong feature/flag, exit 1, bool exit, invalid hash, absent hash, invalid argv type. Require typed `T7F2_QA_INCOMPLETE` for each. Correct list passes. |
| U11 `test_qa_subprocess_failure_is_terminal` | Mock a failure on the third command, assert `check_qa` raises `T7F2_QA_FAIL:cargo`, no fourth subprocess call; no receipt publication. Keep old named G06 test. |
| U12 `test_current_final_acceptance_schema` | Pure valid v2 synthetic record with exact `list(C.MANDATORY_TEST_IDS)`, 60, `PASS`, actual `F.FILES` digests and seven QA entries. Accept. Independently mutate schema to old v1, count to 11/60 mismatch where relevant, missing source key, extra source key, nonzero command, different argv, wrong roster order or status. Each rejects with `T7F2_ACCEPTANCE_INVALID`. No re-signing a historical artifact. |
| U13 `test_final_acceptance_source_stale` | Valid record with one known source digest replaced by `"0" * 64`; assert specific `T7F2_ACCEPTANCE_STALE:<file>`. Preserve old verify tests requiring immutable Git/worktree bytes. |
| U14 (conditional) | If §6.4 changes a child build selector/env, add a focused test to its existing test module asserting actual spawned command on a fake historical cwd, exact pin, unchanged arguments/environment contract and no incorrect reuse. Simulate wrong effective version via fake output, not another compiler. If no child path change needed, report N/A with cwd/provenance proof. |

Focused commands from root (do not invoke official receipt-producing CLI):

```bash
python3 -m unittest -v benchmarks.pr15i_d3_c_t7_f2.test_acceptance_gate benchmarks.pr15i_d3_c_t7_f2.test_freeze_gate
python3 -m unittest discover -s benchmarks/pr15i_d3_c_t7_f2 -p 'test_*.py' -v
python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
bash tests/toolchain/test-install.sh
```

The T7-F2 suite may use its own deterministic temporary target under the worktree. Keep the agent's task worktree separate from user benchmark evidence; do not run there if it contains pre-existing external evidence. If legacy named tests depend on missing external archives or historical frozen objects, reproduce and classify D07/D08 on BASE with exact current compiler or read-only tests, not old compiler. No successful new acceptance status for that historical study is required or claimed. Newly added producer/consumer tests are mandatory.

## 9. Verification cadence, admission, and commands

### 9.1 Gate schedule and readiness

Use a per-command runner that records exact argv, cwd, compiler identity, start/end UTC, exit status and stdout/stderr in `$E`. An ordinary shell pipeline with `tee` must retain the actual command exit (`PIPESTATUS[0]`); a failure is not PASS because `tee` succeeded. Use `set -o pipefail`; no command substitution to conceal failure. Capture test counts, ignored/skipped/failed, and **Lines** percentage (not Regions/Functions). Record coverage exclusions exactly as existing policy. Preserve failure logs. Do not claim historical tests executed in this task.

| Gate | Class; purpose | When admitted | Required invocation/topology | Outcome / invalidation |
|---|---|---|---|---|
| B01 | Baseline identity and branch/inputs | Before edits | §4, tree and before scan; Git history | PASS on identities/clean isolated worktree; D01/D02 otherwise. |
| B02 | Baseline exact release availability | Before Cargo use | `rustup run 1.98.1 rustc --version --verbose`, `rustup run 1.98.1 cargo --version`, installed components; no plain cargo on floating baseline | PASS exact; D03 if absent or wrong. No old compiler. |
| B03 | Baseline compatibility and test setup | Before affected code | Inspect manifests, scripts, CI, historical identity; `bash -n install.sh`, verify Python supports tomllib; check policy prerequisites | PASS when known delta/replay cases mapped. No comprehensive baseline. |
| F01 | Incremental config/installer | After §6.1–6.3 and policy guard files | Parsed manifest comparison; `python3 tests/toolchain/check_policy.py`; §8.1–8.2 tests; both shell syntax commands | PASS when metadata/installer complete; rerun if affected config/installer/tests change. |
| F02 | Incremental dependency/source preservation | After manifests | §9.2 locked metadata for each manifest; baseline parsed comparison; lockfile/evidence equality | PASS all active projects; D07 for proven historical lockfile failure. No lock refresh. |
| F03 | Incremental QA consumer/docs/selector | After §6.4–7 | §8.3 focused tests; source search exact command/schema references; after scan preview; docs link/command review | PASS all changed behavior and mapped cases; D10 on unknown frozen consumer. |
| T01–T10 | Terminal acceptance | Only once readiness below is true | §§9.2–9.5 | PASS only actual evidence; FAIL/BLOCKED otherwise. Rerun policy §9.6. |

**Terminal readiness predicate R:** (a) every mandatory implementation row, test body, assertion and relevant consumer identified by inventory is implemented; no active residual old compiler selector or support policy; (b) F01–F03 pass, or a classified isolated historical/environment blocker is recorded with dependency map (a mandatory affected gate remains blocked); (c) exact candidate `TESTED` is committed, `git status --porcelain=v1` clean, all build inputs including test, CI and manifest files frozen; (d) full Git history used by existing tests, pinned release and components available, required cargo-llvm-cov/Python/JDK tools available where required, sufficient disk; (e) all known input preservation checks pass, no missing assertion or decision required for any admitted terminal gate. If R false due unfinished work, continue implementation/focused checks, not comprehensive testing. If independent terminal groups are safe and an external blocker is isolated, execute only their admitted groups and report other groups blocked; no global acceptance until all mandatory groups pass.

### 9.2 Exact version, manifest and source gates

At candidate freeze record:

```bash
TESTED=$(git rev-parse HEAD)
E=$QUERVANT_PRE_D01_EVIDENCE
printf '%s\n' "$TESTED" > "$E/tested.txt"
git rev-parse HEAD^{tree} > "$E/tested-tree.txt"
git status --porcelain=v1 --untracked-files=all
rustup show active-toolchain
rustc --version --verbose
cargo --version
rustup component list --installed --toolchain 1.98.1
python3 tests/toolchain/check_policy.py
```

T01 requires ordinary rustc/cargo exact version plus three components (allow host triple suffix only on component names). On a conflicting task-local environment remove only the offending task-local override with D03 and record. Set `export RUSTUP_TOOLCHAIN=1.98.1` for the terminal session **after** ordinary selection has been demonstrated, to pin subprocesses including old-source compatibility builds. This does not modify global defaults. Record the environment setting (not full secrets). Never use `--ignore-rust-version`. `cargo` commands below are from the task worktree root and execute one release.

Run once before freeze (F02) and on frozen source if inputs changed; otherwise verify exact input identity and re-use F02 receipt for locked metadata. For every tracked `Cargo.toml`, including the 12 isolated ones:

```bash
python3 - "$BASE" "$E" <<'PY'
import json, os, pathlib, subprocess, sys, tomllib
base, evidence = sys.argv[1:]
root = pathlib.Path.cwd()
paths = sorted({os.fsdecode(p) for p in subprocess.check_output([
    'git','ls-files','-z','--','Cargo.toml',':(glob)**/Cargo.toml']).split(b'\0') if p})
assert 'Cargo.toml' in paths and all(f'crates/quervant-{n}/Cargo.toml' in paths for n in ('core','objectstore','distributed'))
for p in paths:
    old = tomllib.loads(subprocess.check_output(['git','show',f'{base}:{p}']).decode())
    new = tomllib.loads((root/p).read_text())
    for section in (old.get('package',{}), old.get('workspace',{}).get('package',{})):
        section.pop('rust-version', None)
    assert old == new, f'Non-policy manifest delta: {p}'
    assert 'rust-version' not in new.get('package',{}) and 'rust-version' not in new.get('workspace',{}).get('package',{}), p
    print('MANIFEST_PARITY', p)
    # Do not repeat the workspace's metadata build for each member.
    # Still check the owned member declarations above, and every independent manifest separately.
    if p in ('crates/quervant-core/Cargo.toml','crates/quervant-objectstore/Cargo.toml','crates/quervant-distributed/Cargo.toml'):
        continue
    name = p.replace('/','--')
    cmd = ['cargo','metadata','--locked','--no-deps','--format-version','1','--manifest-path',p]
    with (pathlib.Path(evidence)/f'metadata-{name}.json').open('wb') as out, (pathlib.Path(evidence)/f'metadata-{name}.stderr').open('wb') as err:
        proc = subprocess.run(cmd, cwd=root, stdout=out, stderr=err)
    print('METADATA', p, proc.returncode)
    if proc.returncode:
        # Continue independent manifest inventory; terminal classification below is mandatory.
        (pathlib.Path(evidence)/f'metadata-{name}.failed').write_text(str(proc.returncode)+'\n')
        continue
    result = json.loads((pathlib.Path(evidence)/f'metadata-{name}.json').read_text())
    for pkg in result['packages']:
        # Only --no-deps packages belonging to this owned workspace.
        assert pkg.get('rust_version') is None, (p,pkg['name'],pkg.get('rust_version'))
PY
```

Every expected manifest has a result or member-parity row. The Python loop records independent failures instead of early abandoning others; its exit 0 **does not** mean every command passed. Enumerate `metadata-*.failed` and classify each under D07. If repeating metadata after a repair, use new evidence directory/subdirectory so no stale `.failed` marker or overwritten log. Check all tracked `Cargo.lock` paths (including isolated projects) against BASE: `git diff --exit-code "$BASE" -- 'Cargo.lock' ':(glob)**/Cargo.lock'` and no staged/untracked additions. Preserve actual graph via locked builds; `--no-deps` metadata alone does not prove locked dependency resolution. Test at least the two active standalone adapters with `--locked`; historical probes with unmodified lockfiles use `cargo check --locked --manifest-path ...` once each unless a source-pinned special harness requires a different topology (D07/D10). Do not run probe binaries, storage mutation or timing. If a probe has no baseline lockfile, check metadata only and document why locked compilation is not possible without new artifacts; no new lockfile. Any new current-source lock resolution failure blocks adoption rather than updating dependencies.

T02 also requires §5 after inventory and these preservation checks:

```bash
# No archived artifact changed. Include reports/configs/results/goldens and datasets.
git diff --exit-code "$BASE" "$TESTED" -- docs/pr-artifacts benchmarks/studies benchmarks/reports benchmarks/datasets benchmarks/workloads crates/quervant-core/tests/fixtures
# (Before new PRE-D01 evidence delivery; if plan copy added at candidate, use
# :(exclude)docs/pr-artifacts/pre-d01-rust-toolchain/** for that exact new subtree.)
git diff --exit-code "$BASE" "$TESTED" -- 'Cargo.lock' ':(glob)**/Cargo.lock'
git diff --check "$BASE" "$TESTED"
git diff --name-status "$BASE" "$TESTED"
git diff --stat "$BASE" "$TESTED"
```

For each `.rs` touched by a comment-only edit, manually compare exact diff and prove only comment text changed, with no doctest code change; normally zero Rust source/test changes. No blanket token stripping (comments can contain doctests). Inspect every changed path and validate allowed changes §10. New tests and plan copy are explicit additions, not evidence of runtime functionality. T02 fails if any active occurrence is unclassified, any legacy declaration remains, any old/floating build is selected by current tools, required CI jobs other than `msrv` are dropped, or historic bytes are modified. Compare before/after ledgers and source/lockfile hashes. For mixed docs preserve exact historical paragraphs except explicit precedence notes and prospective lines.

### 9.3 Normal Rust quality suite (one release, preserve feature dimensions)

Run once on `TESTED` after readiness. Commands are the existing CI/local expectations expressed with exact task-local pin, with `--locked` for Cargo resolution commands where Cargo accepts it. Retain feature regimes. Do not run another toolchain. Do not use `cargo +stable`. Record each command individually; run independent commands after isolated failure if safe; no acceptance until all mandatory rows pass.

| Gate | Command from repo root | Required outcome |
|---|---|---|
| T03a | `cargo fmt --all -- --check` | PASS, no formatting differences. |
| T03b | `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS default. |
| T03c | `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` | PASS all features. |
| T04a | `cargo test --locked --workspace --all-targets` | PASS default; report counts and ignored tests. |
| T04b | `cargo test --locked --workspace --all-targets --all-features` | PASS all features; report counts and ignored tests. |
| T05a | `cargo llvm-cov --locked --workspace --all-targets --fail-under-lines 85` | PASS, default production workspace Lines >=85%. |
| T05b | `cargo llvm-cov --locked --workspace --all-targets --all-features --fail-under-lines 85` | PASS, all-features production workspace Lines >=85%; independent logs/reports. |
| T05c | `cargo doc --locked --workspace --no-deps` | PASS. |
| T05d | `cargo doc --locked --workspace --all-features --no-deps` | PASS. |
| T05e | `cargo bench --locked --workspace --no-run` | PASS build-only; never invoke benchmark timing. |

If installed `cargo-llvm-cov` version does not accept `--locked`, do not alter dependencies; use existing authoritative AGENTS/CI invocation without `--locked` only after locked build/metadata PASS and byte-check lockfiles before and after (D12). Do not omit existing mandatory feature checks. Coverage runs may overlap test execution but this PR is not an authorization to restructure existing QA; preserving feature/test scope takes priority. Use current toolchain once per applicable command, not per version. Maintain coverage/tooling version and thresholds. If a known benchmark adapter-parity integration test cannot run due to actual host CPU topology, classify the observed failure, reproduce only relevant test on baseline at 1.98.1, and report BLOCKED, do not edit harness or invent topology. No separate host benchmark qualification or new timing campaign.

### 9.4 Script, adapter, Python and real-boundary gates

**T06 — scripts/qualification:** Run policy checker and all new tests as §8, `bash benchmarks/scripts/test-scripts.sh` (existing deterministic suite; preserve test inventory, count may depend on installed profilers), T7-F2 focused/discovery tests and any targeted new child-selector test. Run `python3 -m compileall -q benchmarks/quervant_bench` and `python3 -m pytest -q benchmarks/quervant_bench/lean/tests` in existing benchmark Python environment; use repository `benchmarks/pyproject.toml` installation if required, as CI (`python3 -m pip install -e ./benchmarks`, pytest, coverage) in an isolated task-owned venv, no system package modification. Run `python3 -m coverage run --branch --source=quervant_bench.lean -m pytest -q benchmarks/quervant_bench/lean/tests` and `python3 -m coverage report --fail-under=85`; both CLI help entrypoints; validate all checked-in benchmark configurations with the exact existing `python-benchmark-framework` job heredoc. No prepare, run or timing. If no live BM-10 code changed, ordinary full Python/branch coverage in required hosted CI may supply that **separate hosted gate**, but local T06 above remains prescribed for this PR; no repeated executions for an evidence-only commit. Record actual commands, counts, skipped and coverage. Legacy `pr15i_d3_c` suite only if the T7-F2 affected command roster/consumer needs deterministic regression; do not launch `acceptance_gate.py --run-qa` (it repeats full suites and writes historical-shaped evidence). Run `python3 -m unittest discover -s benchmarks/pr15i_d3_c -p 'test_*.py' -v` once on final source, classify historical environment blockers explicitly.

**T07 — standalone adapters/probes:** Current independent manifests changed; exercise actual isolated locked build/metadata path, not only root workspace. Run these exact commands from the task root:

```bash
cargo test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml
cargo test --locked --manifest-path benchmarks/pr15d/adapters/tantivy/Cargo.toml
./benchmarks/pr15d/adapters/lucene/gradlew --no-daemon -p benchmarks/pr15d/adapters/lucene compileJava
```

Lucene source and Java toolchain unchanged; compile is the existing independent CI check, not a new feature requirement. Use JDK21 and checked-in Gradle wrapper, verify existing checksum before execution as comparative CI. Run `cargo check --locked --manifest-path <exact path>` once for each of the 10 independent probe/lab manifests listed in §6.1 (the two adapters already tested). If independent crate has special required baseline, check lockfile first; apply D07 on stale lock, no dependency updates. No benchmark, probe execution, codegen/perf capture, corpus performance run or service launch here. Expected CI `comparative-smoke` does its existing real three-adapter exact-hit/native-sort correctness validation because adapter manifests changed; **no full-correctness label/manual dispatch**. Local compile/test and hosted comparative smoke have different scopes. Require actual smoke results via CI, not synthetic timing. If CI cannot execute, report blocker; do not claim smoke pass from compile alone.

**T08 — real service regression, scope:** No production storage, ObjectStore or remote test code, provider selection, service image or RustFS behavior changes, so no new local RustFS session, etcd or D01 RPC integration is required for this policy-only delta. Existing CI `rustfs` job is mandatory and unchanged, including every listed S3/remote/oracle/proxy/mutation suite and the existing 3x/10x repetitions. Require it to execute on the new candidate/PR merge input at 1.98.1. Local FsDirectory integration already executes in T04. If inventory discovers a need to edit executable storage tests or provider behavior, D06 hard stop; no scope expansion. Do not waive CI RustFS or replace it with mocks. A locally unavailable provider is not a reason to change the job. Evidence states local real-service additions N/A; hosted real-service PASS/FAIL/BLOCKED separately.

**T09 — hosted CI:** After all code/config and tests are frozen, create/update PR and observe ordinary GitHub Actions jobs on the exact PR head or verified GitHub PR merge ref. Required expected executed jobs: `rust`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`, and `comparative-smoke` (because adapter manifests changed). `comparative-full-correctness` legitimately skipped absent opt-in. `msrv` must not be present as a job on the new run; do not treat a skipped old job as success. Capture workflow run IDs, tested head/merge commit relation, job statuses and actual logs confirming pin. Preserve `rust` required context. No obsolete job on current run, no old workflow retrigger, no automatic merge. If GitHub's PR merge ref includes a later base, prove candidate diff/source identity or D01. Do not say CI PASS without observation. A pending run is `CI_PENDING`, not an excuse to invent completion; leave PR ready for independent review if local gates passed. If required status settings inaccessible, record what is actually visible and check merge requirements; orphaned required check is D11.

**T10 — documentation/audit:** Verify all new/modified relative links resolve, policy instructions match actual scripts and workflows, gate list no longer requires two compilers, only historical/rejection/non-policy matches remain. Use `git diff --check` and source-level review of headings, literal commands, manifest parser and CI diff. Confirm no changes to W0 shared contracts, D01 scope, historical artifacts or dependency graph. Verify final delivery commit only adds allowed evidence/documentation and no code/test/config input changes. New docs link from README, AGENTS, TESTING and distributed roadmap. No additional performance or provider tests for documentation-only follow-up.

### 9.5 Invariant and test closeout

The agent must write the explicit mapping I01–I09 → implementation paths → U/F/T tests and command evidence. In particular, check false-success counterexamples: a removed CI job but installer still installs two toolchains; bootstrap installs stable implicitly; child worktree runs an old pin; a stale receipt has seven entries but wrong argv; current docs still instruct 1.85; unchanged source graph but unverified lockfile; missing component hidden by existing global default. Explain which named assertion rules out each. Coverage alone is not an oracle for these risks. Mark failure modes not applicable only for production invariants unchanged by this policy task. Do not declare acceptance while a mandatory test case is unimplemented or a required check is unobserved.

### 9.6 Rerun policy

- During implementation run focused checks only after changes affecting them. Never run a terminal suite simply because an unrelated phase is done.
- Source/test/manifest/toolchain/installer/CI changes after frozen `TESTED` require a fresh immutable `TESTED2`; redo affected tests and full affected Rust quality gates under existing AGENTS requirements. Reuse independent results only if input hashes, actual compiler, features, topology and scope are proven equivalent and the gate policy permits. Never reuse an old two-toolchain receipt as current evidence.
- A documentation/evidence-only closeout commit (no source/fixture/test/manifest/CI/script/policy-command changes) requires T10 and explicit `git diff --name-status TESTED..FINAL` proof, not a second local full run. Hosted CI on latest PR head is independently tracked as required.
- Failure diagnosis: classify introduced regression, implementation defect, deterministic pre-existing, nondeterministic/flaky, or environment/harness failure per guide §3C. Reproduce only the smallest relevant failing command on `BASE` using exact 1.98.1 to establish a pre-existing classification. Use a detached baseline worktree and explicit pin/environment, not the old installer. Keep failure receipts. If same-source evidence shows nondeterminism, report both outcomes and classification; do not suppress it. No unconditional retries or claiming success from a different topology.

## 10. Expected file changes and reuse boundaries

Required changes: 16 manifests from §6.1 (only declared field/comment delta); `rust-toolchain.toml`; `.github/workflows/ci.yml`; `install.sh`; 3 new `tests/toolchain` files; `benchmarks/pr15i_d3_c_t7_f2/{acceptance_gate,freeze_gate,test_acceptance_gate,test_freeze_gate}.py`; new `docs/RUST_TOOLCHAIN.md`; named active docs in §7; new evidence directory. Additional changes allowed only as exact mechanical A/B-class transformations under D04/D05/D09, with inventory row, literal diff and affected tests. Current child build propagation changes under §6.4 only when source inspection proves required. If changing a live script requires an extra file in a source-locked roster or changing a schema/protocol beyond the explicit T7-F2 transition, D10. Do not silently refactor older tools.

Normally unchanged: `.github/workflows/comparative-adapters.yml` (already pinned), `.cargo/config.toml`, all `Cargo.lock`, all Rust production algorithms, Rust tests except comment-only if truly necessary, benchmark result/measurement/configuration code except the specific build-selector correction, datasets, golden fixtures, actual RustFS settings, `tests/rustfs/run.sh`, `disk-cleanup*.sh`, Gradle files/wrapper/checksums, licenses and upstream third-party metadata, all historic artifacts. Reuse existing `install.sh` mock/state and privilege functions, normal Cargo/Rustup, CI jobs, existing QA gates, existing Python harnesses and immutable evidence contract. No new runtime crate, transport, cache service or feature. Review exact diff to ensure no accidental dependency resolver/edition/feature changes. Verify branch protection remains unchanged.

## 11. Delivery, acceptance evidence and report

After focused work and before terminal suite, create a candidate commit with all code, tests and prospective documentation. Commit the approved plan copy under `docs/pr-artifacts/pre-d01-rust-toolchain/DETAILED_PLAN.md` if the operator supplied it as a file; retain bytes. Keep large raw logs in task evidence, not under tracked targets or old evidence directories. Produce concise durable evidence in this new subtree:

- `implementation-and-verification.md`: base/source/branch/tree/remote identity, exact policy, old vs new inventory counts, key findings, T7-F2 producer/consumer change, installer and CI results, all named invariants and tests, actual coverage **Lines**, unresolved blockers, scoped N/A, decision IDs and proof of historical preservation. State source revision actually tested.
- `inventory-summary.tsv`: every active/ambiguous path and classification disposition, test, exception ID; group historical tree families only as allowed in §5; include before/after counts and tree hashes. Do not include giant raw historical matching lines or credentials.
- `commands.tsv`: gate, candidate, command, cwd/topology, toolchain, timestamp, exit, status, evidence path/digest. Include all failed attempts, relevant baseline probes, actual unit/integration/script counts and coverage. Store raw logs locally under task evidence and record SHA256. Publish small selected logs if needed for review; never copy secrets or massive build outputs. Record whether reviewer can retrieve each external log (do not claim uploaded when only local).
- `decisions.md`: decision matrix rule ID, trigger, proof, resolution, affected gates, residual risk and escalation. Include zero-use rows only if necessary to explain an open decision. No fabricated PASS.

Objective acceptance:

1. Implementation complete: one exact root pin, all owned explicit minimum declarations gone, no active older/floating selector, old CI job deleted, no active docs require obsolete compiler. Installer fresh/mock/repair/skip behavior and pinned Cargo tools proven. Historical T7-F2 new receipt and exact consumer checks pass deterministic tests. No active unknown classification. `rust` remains required.
2. Correctness complete: manifest semantic parity except intended removal, unchanged locked graph/fixtures/runtime algorithms, all U/F/T required local gates actually pass on identified tested source, coverage >=85% each prescribed regime, historical/source boundaries maintained. Real service CI remains unchanged and observed independently. All unsupported conditions explicitly disclosed.
3. Delivery complete: remote branch contains exactly the tested candidate plus permitted evidence-only commits, no unexpected changes, PR open, final checks observed on appropriate revision or pending explicitly recorded. Human review/merge only. Do not mark D01 implemented or approved automatically. Mark pre-D01 policy acceptance complete only when its mandatory gates actually pass. Preserve current W0 decisions and later qualification obligations.

Dispositions (choose exactly one, not a new label):

- `PRE_D01_SINGLE_RUST_LOCAL_PASS_CI_PASS_REVIEW_REQUIRED`: local and required hosted gates PASS, inventory/identity complete, PR published, independent merge review still required.
- `PRE_D01_SINGLE_RUST_LOCAL_PASS_CI_PENDING`: local required gates PASS, PR published, one or more required hosted jobs genuinely pending/not yet observed, no known failure.
- `PRE_D01_SINGLE_RUST_IMPLEMENTED_VERIFICATION_BLOCKED`: implementation complete but mandatory verification blocked/failed, including a confirmed pre-existing issue or inaccessible required CI/merge state. State exact blockers; not acceptance.
- `PRE_D01_SINGLE_RUST_INCOMPLETE_DECISION_REQUIRED`: required implementation or inventory unresolved, scoped HARD STOP or dependency, preserve safe completed work and report.

Suggested publish sequence (do not run if an unresolved condition makes publishing unsafe; draft partial work if clearly labeled and safe):

```bash
git diff --check "$BASE" HEAD
git status --porcelain=v1 --untracked-files=all
# stage only reviewed exact paths, never git add -A; print staged name/status
# commit source candidate before terminal verification; evidence-only commit after.
FINAL=$(git rev-parse HEAD)
git diff --name-status "$TESTED" "$FINAL"
git push -u origin "$BRANCH"
git ls-remote origin "refs/heads/$BRANCH"
```

Check `gh pr list --state open --head "$BRANCH"` or equivalent authorized GitHub action; create **one** draft PR if no existing exact branch PR, title `Pre-D01: adopt Rust 1.98.1 as the sole supported toolchain`, base `main`, then observe CI. If prior same-branch PR exists, D02 and update it, not a duplicate. No force-push, no merge, no release. A normal push race is D15. If remote delivery credentials missing, D16; provide local commit/evidence, no claim of published PR. If all local gates passed, draft may be marked ready for review; do not mark verification blocked as ready. Observe CI with `gh pr checks <PR>` / `gh run view ...` or authorized equivalent; no infinite polling or reruns. Include latest observed status in final report, not a promise.

## 12. Preauthorized decision and exception matrix

Apply most restrictive matching row **before** acting. `A` = AUTO-RESOLVE; `D` = DEFER AND CONTINUE; `H` = HARD STOP. All decisions require trigger evidence, actual action and gate disposition in `decisions.md`. The user is maintainer/approval owner unless a technical external prerequisite must be supplied by the operator. An isolated blocker does not justify stopping safe independent work. No matrix rule authorizes change to product semantics, lock graph, history, compiler pin or required test policy.

| ID | Observable trigger | Category / authorized action | Prohibited | Evidence, affected gate / escalation |
|---|---|---|---|---|
| D01 | Fetched `main` is reviewed base or descendant; later changes only docs/evidence unrelated to toolchain, active policy, manifests, CI or tested inputs | A: use fresh SHA; list delta and rerun inventory. If advancement touches relevant inputs or changes W0/D01 dependency, H on affected work pending plan reconciliation. | Blindly reset to stale main or assume equivalent implementation | Git ancestry/diff; B01; maintainer for relevant changes |
| D02 | Existing branch/PR or dirty original checkout | A: preserve original; use isolated worktree. If exact same task branch exists with clearly identified candidate/evidence, inspect against base, resume only verified pending plan steps without duplicating. Otherwise H branch identity. | Reset, stash, overwrite user changes or create duplicate PR | Branch/PR refs, tree/diff; B01/delivery; maintainer if conflict |
| D03 | Pin/components absent, ambient override or wrong effective version | A: install only 1.98.1 and specified components via Rustup in user's authorized environment; remove only task-local override or start clean task-local shell; prove ordinary selection. If installer/bootstrap/network unavailable, D for dependent builds; continue audit/docs. | Install old/stable/nightly, set global default/override, uninstall versions, silently accept wrong compiler | Version outputs, exact setup attempts; B02/T01; operator |
| D04 | Additional tracked first-party Cargo manifest discovered | A only if owned ordinary manifest declaring old/direct or inherited `rust-version`: delete precisely that field, parsed parity, locked metadata and prescribed compile-only check. If third-party vendored/opaque/frozen source, D10. | Change edition, dependency graph, resolver, lockfile | Path/blob, before/after TOML parity; F02/T02/T07 |
| D05 | Additional unambiguous live selector, prospective compiler gate, old job mention or pure comment; no frozen protocol dependency | A: apply literal rules §§6–7; remove only duplicate compiler run, retain unique check pinned; update matching live mock assertions and counts without weakening any other dimension. Add focused selector test if executable change. | Generic search/replace; remove unique tests, alter compiler-dependent algorithm or historical receipts | Exact line/argv and dependency trace, focused test; F03/T02/T06 |
| D06 | Active compiler-dependent production Rust logic, build script, dependency constraint or new architecture not covered | H affected work; preserve source and report required choice. Continue independent policy changes. | Modernize code, change API/feature/version, add suppression, change lock graph | File/symbol, failing invariant, smallest proposed decision; I02/I07/T02; maintainer |
| D07 | Locked metadata/check/test fails for a probe or suite | A diagnostic only: run same minimal failing command on detached BASE with exact pin; preserve logs. If same deterministic failure pre-exists, D and mark affected verification BLOCKED (do not silently waive), continue independent checks. If introduced and caused by exact policy edit, correct narrowly under D05/D13; otherwise H. | Refresh lockfile, ignore resolution errors, call unrelated without proof, execute old compiler | Base/candidate receipts, exact manifest/lock hashes; F02/T04/T07; maintainer if unresolved |
| D08 | Tool/host/provider/archive prerequisite missing; flaky existing test | D: record actual missing dependency or reproduce minimal relevant test; bounded one diagnostic repeat at same source for nondeterminism if justified; preserve both outcomes and classify; continue independent gates. | Fake topology, synthesize archive, relax mandatory assertions, turn skipped into PASS | Commands/errors/topology; affected gates; operator/maintainer |
| D09 | Match is dated historical fact, frozen artifact, true third-party requirement, numerical non-policy or negative assertion | A: preserve sealed bytes; mark historical or non-policy with concrete source proof, add precedence note to mixed current docs if needed. Negative test strings are permitted only for rejection/no old execution. | Rewrite receipts, delete historical logs, global replace numeric 1.85 or stable ordering | Inventory record, baseline blob equality, authority note; T02/T10 |
| D10 | Frozen live code/protocol asserts old command count/schema/hash or active artifact requires old compiler | A only for the explicitly designed T7-F2 producer/consumer migration in §6.5 and exact equivalent live consumer validation; preserve old receipt bytes and replay on original source. For any other protocol/receipt/source hash ambiguity H affected work. | Re-sign, change pinned hash, silently reinterpret historic schema, bypass source proof, run old compiler | Exact producer/consumer trace, test, old blob; F03/T06; maintainer for other protocols |
| D11 | External ruleset/branch protection references deleted job, or read permission denied | D: keep job deleted and `rust` unchanged; record rule/context/visible merge status; request maintainer to remove obsolete external requirement if truly present. Continue all local/CI work. | Edit settings, create dummy job, bypass protection, merge | Rule ID/API response/required status; T09 delivery acceptance blocked if orphaned; maintainer |
| D12 | Existing cargo-llvm-cov CLI rejects `--locked` | A: only if actual tool help/error confirms flag unsupported, run authoritative existing command without that flag after locked metadata/build and compare lockfiles byte-for-byte before/after; no other flag changes. If lock changes H. | Disable coverage, upgrade tool/dependencies opportunistically, lower floor | CLI help/error, before/after hashes, Lines result; T05 |
| D13 | New installer/guard/receipt regression or formatting/syntax failure caused by own implementation | A: correct the exact prescribed behavior/test or formatting within allowed paths; rerun focused cases, freeze new source, rerun affected terminal gates per §9.6. | Broaden scope, change tests to accept wrong version, lower threshold, weaken source proof | Red/green evidence and new SHA; affected F/T gates |
| D14 | Existing dependency download temporarily fails (explicit 429/5xx, DNS interruption) | A: one bounded retry of same command if external service recovered; retain first receipt. If persistent D and continue independent. | Switch toolchain, dep versions or arbitrary registry, infinite retries | Exact error and retry result; affected gate/operator |
| D15 | Normal push rejected because remote tip advanced | A only if same task branch and remote delta is verified additive evidence/docs-only, no source/input conflict: fetch, integrate non-destructively, prove tested inputs unchanged, retry normal push once. Otherwise H delivery. | Force-push, overwrite remote branch, silently take a new base | Remote old/new SHA/diff; delivery/CI; maintainer |
| D16 | GitHub authentication, network or workflow API unavailable | D: finish safe local work, record exact command/output and local immutable source; mark unpublished/pending/blocked accurately. | Invent PR/CI status, bypass checks, publish secrets | Local SHA/log and blocked operation; delivery; operator |
| D17 | Documentation-only delivery after verified source | A: verify exact path delta, rerun T10; reuse relevant local gates with source-equivalence proof, observe hosted CI separately. | Rerun all local suites routinely; change acceptance inputs under docs-only label | `TESTED..FINAL` diff, tree/proof; T10 |
| D18 | Condition does not match any rule, contradiction in a governing active source or mandatory test cannot be mapped | H affected work immediately; record precise decision request and continue only demonstrably independent tasks. | Improvise a solution, omit mandatory test, claim acceptance from incomplete work | Exact source/ambiguity, dependent work, alternatives and smallest decision; maintainer |

## 13. Ordered execution checklist

- [ ] G0: fresh base/branch identity and isolation; inspect sources and authoring guide; complete raw scans and classification ledger; pre-implementation counterexample mapping; exact toolchain available.
- [ ] G1: pin root; remove metadata across all 16 manifests and qualifying comments; preserve all dependency/lock bytes; targeted locked metadata checks.
- [ ] G2: remove old CI job, retain all other gates/triggers; installer pin and bootstrap/skip/idempotency changes; implement checker and new deterministic tests, F01.
- [ ] G3: trace every remaining selector, child process and receipt consumer; implement T7-F2 paired migration and tests; focused script checks and lock/source proofs. No historical campaign.
- [ ] G4: update active documentation and W0→pre-D01 link; final scan preview and classification; verify no open implementation/test inventory; review all changes and commit fixed `TESTED`.
- [ ] G5: admit terminal checks under R. Run single-toolchain matrix once; record exact evidence, failures, coverage and source. Apply matrix and rerun only as authorized.
- [ ] G6: publish report, inventory, decisions and command ledger, verify evidence-only delta, push normal branch, open one PR, observe appropriate CI; no merge. Return disposition and blocker/decision details.

### Reviewer checklist

- [ ] Exact root toolchain 1.98.1 with three components; ordinary Cargo and outside-root installer/build paths choose the same version.
- [ ] All first-party Cargo minimum-version metadata gone, including isolated projects. All existing dependency/edition/feature/resolver definitions and lockfiles identical.
- [ ] `msrv` job absent, no dummy alias; all original nonremoved jobs/commands, provider digest, repeats, coverage and trigger policies preserved. `rust` context remains.
- [ ] Fresh installer cannot implicitly install stable; only exact pinned install; existing user default not overwritten; `--skip-rust`, `--skip-tools`, mock and component repair correctly exercised.
- [ ] T7-F2 no older compiler invocation, exact seven receipts new schema, strict final acceptance consumer, unchanged 60-case and 13-file roster, old frozen proof intact; no historical result rewritten.
- [ ] Full tracked inventory including docs, scripts, fixtures, generated manifests and hidden CI dependencies reconciled; all residuals specifically historical/non-policy/negative assertions, with proof. No archived evidence mutation.
- [ ] No functional Rust behavior change; active dependency pins not loosened; no broad source refactor or feature drop.
- [ ] All new tests actually executed; current compiler, local gates and hosted CI results identified by revision. Both feature regimes and 85% production Lines requirement preserved. Real RustFS job and comparative smoke observed where required; no timing or D01 work.
- [ ] CI pending/blocked, known failures and inaccessible settings disclosed; no status inflation or automatic merge; historical and new evidence clearly distinguished.

## 14. Suggested PR description

**Title:** Pre-D01: adopt Rust 1.98.1 as the sole supported toolchain

**Purpose:** Before implementing Distributed D01, eliminate the old compiler compatibility axis throughout Quervant. Pin the repository to 1.98.1, remove explicit minimum-version declarations and redundant CI/local/tooling commands, make installation and isolated build paths deterministic, and align live qualification tooling and developer documentation. Preserve all feature regimes, required correctness/coverage and real-service CI, existing dependencies/lockfiles, runtime behavior, and immutable historical evidence.

**Verification:** Insert actual tested SHA/tree, invariant and test results, inventory counts and exact residual classifications; default/all-feature Lines values; installer and receipt regression outcomes; historical-preservation proof; CI job results and exact blockers. Do not use a boilerplate statement that all passed without actual evidence.

**Exclusions:** no dependency upgrades, production refactor, benchmark measurement, D01 code or cluster service, old-toolchain test execution, release or merge.

## 15. Next-PR dependency and critical rules

After this PR is independently reviewed, required acceptance completed and merged by the maintainer, D01 planning/implementation starts against fresh `main` with one pinned compiler. The W0 `IG-01`–`IG-04` and D01–D15 architectural gates remain unchanged. Separate later work may address broader CI/local test scheduling, dependency upgrades, persistent cache reuse/Valkey, graph and ontology foundations, or toolchain upgrades, but none is authorized here.

**Do not design.** Follow this plan's literal transformations and test cases; use the exact decision table. Execute continuously without routine stops. Hard-stop unforeseen dependent work, preserve safe independent progress, and state what was not done. Do not fabricate test counts, coverage, provenance, historical qualification, or a PR/CI outcome. All current Quervant code and tooling should use the one chosen release; history records what actually happened.
