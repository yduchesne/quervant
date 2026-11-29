# PERF-07-B-F1 — Close review findings F1–F4 on PR #136

**Status:** ready for execution against the verified source in §1. This is the complete prescribed fixup design; §16 records the plan author's checks. It does not claim that the fixup has been delivered or accepted.

**Date:** 2026-11-28, America/Los_Angeles. **Repository:** `yduchesne/quervant`. **Existing branch:** `dev/perf-07-b`. **Existing PR:** [#136](https://github.com/yduchesne/quervant/pull/136). Continue this PR; do not create a replacement PR.

**Dominant objective:** make the already implemented postings-validation optimization's acceptance tests prove the required failure boundaries and complete response semantics, while correcting its stale API documentation.

**How to use this plan:** read §§0–16, extract the exact patch and two control helpers from the appendices using §4, and execute the ordered steps. The patch is part of the prescribed design. Do not redesign the test fixtures, production cache, decoder, query routes, or validation framework.

**Execution order:** perform §4 preparation, baseline and exact patch application; use §§5–8 as the design specification; execute §9 to commit `FIX_TESTED`; run the first §10.2 ordinary B-unit command; execute both §5.1 controls; complete the remaining §10 verification; then execute §§11–12. Reuse that first final B-unit run rather than repeating it merely because of section order. Apply §13 whenever an exception arises, and report the separate §14 acceptance items.

## 0. Execution authority and precedence

**Continuous execution authorization:** Once assigned execution of this plan, execute it through the prescribed implementation, verification, evidence, normal push, and update of PR #136 without routine reconfirmation. Continue automatically after successful preflight, stage completion, and applicable AUTO-RESOLVE rules. Classify every obstacle using §13 before pausing. An isolated external blocker leaves its dependent acceptance item open; continue independent safe work. An unforeseen condition is a HARD STOP for the affected work until a plan amendment resolves it. A progress report is not a request for permission.

The current `AGENTS.md`, `docs/TESTING.md`, and `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` apply. This is a narrow fixup under the guide's §37. The original `docs/pr-artifacts/perf-07-b/PERF07B_DETAILED_IMPLEMENTATION_PLAN.md` remains the B implementation contract. This fixup specifies the review corrections and final validation; it does not rewrite the original plan or waive its local QA, coverage, real-service, or CI requirements.

The following are explicit amendments/clarifications for this fixup:

1. Edit only the four Rust paths and exact regions in §3, using Appendix A.
2. Keep all permanent test registrations and ignore attributes unchanged. Add two disposable, test-only lock-regression controls; they never enter delivered source.
3. Q04 still makes 22 searches. Report its actual accounting as **15 primary searches + seven controls**; the independent Full-reader probe is separate. The original report's six-control counter excluded the first healthy control. This plan changes the bookkeeping, not the number of query calls.
4. The broad `segment::tests::` substring filter selects **85** tests: the exact 83-name codec prefix plus two `storage::segment::tests::` collisions. Require all 85 selected tests to pass and preserve the exact 83-name prefix set. Do not reintroduce the original plan's inaccurate displayed-count expectation.
5. Preserve the original B RED witness, report, plan, manifests, receipts, and evidence bytes. New fixup artifacts occupy new paths. Historical evidence does not establish acceptance of the changed tests.

No timing acquisition, profiler, performance claim, baseline promotion, new production behavior, merge, release, reviewer invitation, or person-directed message is authorized. PERF-07-I owns timing. C–I remain outside this fixup.

## 1. Verified source basis and work already delivered

The plan author fetched `main` and the implementation branch and re-read PR #136 before preparing this plan. At authoring, the PR was OPEN, draft, unmerged, based on `main`, and its head matched the following identities.

| Identity | Exact value |
| --- | --- |
| `MAIN_BASE` / original `BASE_B` | `8a89fc6d1bca88941967ddc9b29d686b64a0a97a` |
| `FIX_BASE` / reviewed B head | `5a2b79219e441bf7eadb2362601befcc0ea3956b` |
| `FIX_BASE` tree | `c5f3cfd7ebcc1222266a6a51267b50f1ccaa8906` |
| Original B `TESTED` | `25649c49b7be45cf47129230d1396409fa7ecd00` |
| Original B `RED` | `5a625c8ae23b903921999198d6942d48a5e152c8` |
| Frozen R01 body SHA-256 | `64aa93f8dfbf813d53caa5726e8b811e433ea769df429193cd5856452e93f5ea` |
| Authoring guide Git blob | `c871d370dc050fad9457bfa81a8421dbb846fbf2` |
| Authoring guide SHA-256 | `8b72ca511a902b61740ee0726d2cd0e3772e939d9a419c8aba6392fb328350db` |
| Original B plan SHA-256 | `4b4954e9014489f79cc92293cff44122b37e583e6d522824d3734feb8c6f0ea9` |
| Existing command recorder SHA-256 | `987e0330a3840c4567176668d4d96c805409ac8b21a762669115870429ff80a7` |
| Canonical Appendix A patch SHA-256 | `fc8ff19805c79dba2f0c848f93372673b4c03aa8d16ac7df1c026623983d5eb2` |

Starting source blobs:

| Path | Git blob at `FIX_BASE` |
| --- | --- |
| `crates/quervant-core/src/segment/reader.rs` | `abf4f520760c218de243058ea9583ea8b6183ff9` |
| `crates/quervant-core/src/search/unified.rs` | `8aea459f7d0f0410fc53693092c64708acf1a3f2` |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | `0aca8ccad19d9797a48d6572008d00b320cf6f29` |
| `crates/quervant-core/src/segment/postings.rs` | `f4d3a72163fbf26c15d8edc865d957faa2d220d6` |
| `.github/workflows/ci.yml` | `e8aeae6a892c76a295c27541397c1a504c77c4e3` |
| `AGENTS.md` | `08fcd3dea6e4cd62bde52d597e0a6be7ddf4f39c` |
| `docs/TESTING.md` | `91c8643eaa041b0cb475949bcefa7c074ae27fe3` |

### 1.1 Current-main and branch reconciliation

`main` contains merged PERF-07-A/F1, the prior PERF-06 execution work, immutable verified segment owners, existing optional metadata accounting, and the standalone local/RustFS storage paths. B's production cache and its tests are on the current PR branch. The workspace remains `quervant-core`, `quervant-objectstore`, and `quervant-distributed`; this fixup changes no crate boundary or dependency.

| Capability / finding | Classification at `FIX_BASE` | Required treatment |
| --- | --- | --- |
| Owner-scoped 64-slot postings validation cache, clean-EOF publication, certified detail | DONE + VERIFIED for reviewed source | Preserve production code exactly; retain regression tests. |
| Original R01–R15/Q01–Q04/P01 and FsDirectory/RustFS execution | Executed and green, with the specific review coverage gaps below | Preserve working tests; correct only the named gaps. |
| F1: R12 releases the mutex before joining on timeout | PARTIAL / defective cleanup ordering | Repair both contention cases and prove their bounded rejection paths. |
| F2: Q04 callback, proof, byte, and independent-probe assertions | PARTIAL | Add the exact observations and fixed oracles in §6. |
| F3: RF01 singleton/absent literal response assertions | PARTIAL | Add the two assertion blocks in §7. |
| F4: API comments describe certified positional reuse accurately | NOT STARTED | Replace exactly three documentation blocks. |
| Original hosted CI | DONE + VERIFIED at the old head | Retain as historical starting evidence; obtain matching new-head CI after delivery. |
| Final fixup validation and independent re-review | NOT STARTED | Execute this plan; leave independent review and merge to the maintainer. |

Historical CI run [46179046765](https://github.com/yduchesne/quervant/actions/runs/46179046765) passed all five jobs. Its RustFS log names the B RF01 body as passed; synthetic merge checkout `6f0e406c9b12d719431e8fec035b0e233bd4a414` has the same tree as `FIX_BASE`. Do not report that old run as validation of `FIX_TESTED` or `H_FIX`.

### 1.2 Explicit reuse

Reuse the existing `PostingsValidationCache::hold_lock`, real `SegmentReader`/verified-owner fixtures, TLS `perf07b_observation`, `physical::callbacks()` and route witnesses, `CopiedSegment`, real container rebuilding, `c2_f1_snapshot`, `c2_f1_run_snapshot`, `reset_witnesses`, `ForceValidationGuard`, scalar score oracles, `FsDirectory`, and existing RustFS `RemoteIndex` harness. Use the current pinned dependencies. No new crate, fault framework, production hook, callback, observer, or test registration is needed.

## 2. Correctness contract and impact

### 2.1 Invariant-to-step-to-evidence map

| ID | Falsifiable invariant | Implementation | Positive and rejecting evidence |
| --- | --- | --- | --- |
| F1-I1 | The parent cache guard has been dropped before either contention worker is joined or its timeout is reported. | §5 / Appendix A R12 blocks | Normal four-case R12 passes; separate Empty and Ready blocking controls fail with the intended Timeout diagnostic and exit 101 before the outer timeout. |
| F1-I2 | The callback witness observes the actual normal query route; every primary Q04 error completes zero candidate callbacks. | §6 helpers and attempts | Healthy first/repeat each complete 30 callbacks with one strict evaluator; all 15 error attempts assert zero and exact route/evaluator counts. |
| F1-I3 | Q04 observes complete proof publication, reuse, and failed/incomplete traversal behavior on the same owner. | §6 full Counts matrix | D0 first publishes, repeat hits, forced traversal completes without reinserting; failed/incomplete rows publish/hit nothing. |
| F1-I4 | The late positional fault is independently demonstrated without warming a query owner. | §6 Full-reader probe | Separate unmetered Full cursor accepts docs 0–28 then the exact doc-29 corruption; 147 position-varint attempts and bytes, all cache counters zero. |
| F1-I5 | Every RF01 response has independently checked snapshot metadata, and the singleton has the complete literal projection. | §7 | Real RF01 passes all first-pass literal assertions plus unchanged repeated-response/score-bit/provider assertions. Consistently wrong repeated output would fail the literal checks. |
| F1-I6 | Public/source comments describe ordinary and certified access accurately. | §8 | Exactly three approved comment replacements; documentation builds. |
| F1-I7 | Production tokens, inherited test registrations, fixtures outside Q04, R01, and historical evidence stay unchanged. | §3 / §9 | Complete Rust diff equals Appendix A; unchanged inventories; protected paths and historical blobs; source freeze. |
| F1-I8 | Acceptance identifies the executed fixup revision and distinguishes execution, evidence, CI, delivery, and review. | §§9–14 | Actual command receipts, final QA/real-service results, new-head CI, terminal receipt after `H_FIX` is fixed. |

### 2.2 States and failure boundaries

| Boundary | Expected behavior and cleanup |
| --- | --- |
| R12 Empty/Ready lock, ordinary production worker | Worker completes while parent holds the lock; existing ordinary fallback/state/accounting assertions pass. Join occurs after unlock. |
| R12 worker blocked on the parent-held mutex | Receive times out after the existing five seconds; parent unlocks; worker can finish and be joined; retained timeout is reported as failure. |
| R12 worker panic / channel disconnection | Unlock before joining. Resume a worker panic after join. A disconnected channel with a successful worker join is a contextual failure, never a successful case. |
| Q04 no positions, late corrupt positions, corrupt key, eager corrupt column, early scanned cap | Exact typed errors and precedence from §6; no partial success and zero completed callbacks. |
| D0 complete postings followed by key error | Completed immutable validation may remain; later repeat still returns the key error. |
| Independent Full probe | No snapshot ownership or optional proof binding; drop after the prescribed error. |
| RF01 absent / singleton / multiple hits / repeated cursor request | Literal membership/metadata/projection checks precede retention of expected responses; full same-snapshot repeats remain equal. |
| Missing compiler, container, service or logs | Mark affected verification BLOCKED/NOT VERIFIED; continue independent work under §13. |
| New source, oracle, contract or unexpected failure | Stop affected work; retain evidence and request a plan amendment. Never change expectations to obtain green. |

No new durability, transaction, format, storage identity, remote retry, crash-recovery, cancellation, memory-cap, or public error semantics are introduced. Their existing regression and real-boundary tests remain mandatory. New fuzzing, random inputs, stress campaigns, and performance experiments are inapplicable to this assertion/cleanup fixup; the fixed negative cases already target the reviewed defects.

### 2.3 Cross-component scope

| Component | Delta | Verification |
| --- | --- | --- |
| Reader test module | Two R12 contention cleanup blocks | Four normal cases plus two disposable blocking controls. |
| Unified query test module | Q04 helper/test region only | Fixed typed errors, complete observations, healthy positive witnesses, independent Full probe, 22 searches. |
| RustFS integration body | Singleton/absent assertions only | Existing real S3ObjectStore → RemoteIndex → cold reopen → reader → query path. |
| Postings API/source documentation | Three comment blocks only | Exact patch and docs build. |
| Cache/decoder/search/scoring/projection/ledger production code | None | Exact canonical source diff plus complete inherited QA. |
| Local storage, objectstore/distributed crates, codecs/writer/merge, schemas/manifests, features/build/CI/benchmarks | None | Protected-source comparison and inherited local/hosted regression. |

### 2.4 Pre-implementation correctness worksheet

Before applying the patch, record brief answers with source symbols: (1) why joining while holding the mutex deadlocks a blocked worker; (2) why the join must precede inspection of the retained receive error but follow unlock; (3) where the completed callback counter increments; (4) why healthy callbacks=30 prevents a vacuous zero witness; (5) why D0 may publish despite query failure; (6) why its forced repeat has a validated finish but no insertion; (7) why the probe owner cannot prime the query; (8) why repeated response equality alone cannot establish literal correctness. Map each to the invariant table. Missing/contradictory source is a scoped stop, not an invitation to design another mechanism.

## 3. Exact edit boundaries

### 3.1 Required Rust changes

Appendix A is the complete approved Rust delta, generated with `git diff --full-index --no-color --no-ext-diff --unified=0` against `FIX_BASE` and formatted with Rust 1.98.1.

| Path | Authorized region |
| --- | --- |
| `crates/quervant-core/src/segment/reader.rs` | Only the Empty and Ready contention blocks inside `perf07b_r12_contention_poison_and_unwind_release`. |
| `crates/quervant-core/src/search/unified.rs` | Only the existing B Q04 fixture/helper/test region, beginning at `// ---- Q04 fixtures` and ending before `// PERF07B_TESTS_END`. |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | Two insertions inside `perf07b_rf01_real_rustfs_lexical_cold_and_warm`, immediately before singleton counting and absent-response retention. |
| `crates/quervant-core/src/segment/postings.rs` | Documentation immediately above `DocFreqPosting`, `read_one_with`, and `DocFreqPostingsReader::next`; no declarations, attributes, or body changes. |

The patch fixes all four review findings. `F1` in `PERF-07-B-F1` names this fixup; finding labels F1–F4 retain the review's meanings.

### 3.2 New documentation/evidence paths

Create only these task artifacts:

- `docs/pr-artifacts/perf-07-b/PERF07B_F1_DETAILED_FIXUP_PLAN.md`: this delivered file verbatim.
- `docs/pr-artifacts/perf-07-b/PERF07B_F1_EXECUTION_REPORT.md`: current fixup report described in §11.
- `docs/pr-artifacts/perf-07-b/evidence/f1/**`: new receipts, raw logs or lossless Base64, fixed helpers/patch, source audit, inventory, rule ledger, new manifest.
- Append one dated **PERF-07-B-F1 review-fixup status** subsection to `docs/PERF_OPTIMIZATION_ROADMAP.md`. Preserve all existing bytes before the appendix.

All other paths and earlier evidence are protected, including `search/execute.rs`, `tests/perf06_c2_physical.rs`, all other B test bodies, original B/A/F1 reports and manifests, `AGENTS.md`, the authoring guide, `docs/TESTING.md`, architecture contracts, Cargo files, toolchains, workflows, and `benchmarks/**`. Do not update the original hashed B report to reflect the fixup. The new report supplies the current disposition and links the preserved history.

## 4. Source preparation and exact patch application

### 4.1 Refresh and establish the execution checkout

1. Read the repository instructions and this entire file. Fetch `origin/main` and `origin/dev/perf-07-b`; read PR #136 metadata and body. Record actual source identities, branch, state, readiness, base, and body. Both remote heads must match §1 on a fresh execution. Do not guess that the PR is still open.
2. On a clean checkout of `dev/perf-07-b`, pull with `git pull --ff-only origin dev/perf-07-b`. Require resulting HEAD=`FIX_BASE`. Preserve all foreign untracked files. If the original checkout has unrelated tracked edits or untracked inputs, use a separate detached worktree at the verified `FIX_BASE` under rule D03; never stash/reset another actor's work. This also avoids the inherited recorder's refusal of untracked inputs outside `docs/`.
3. Record tool versions: Git, Python, `gh` or equivalent connector, Rust 1.98.1 and 1.85.0, `cargo llvm-cov`, container runtime and GNU `timeout`. The explicit CI pin is 1.98.1 even though `rust-toolchain.toml` says stable. Normal installation of missing prescribed tools is allowed; changing project pins or dependencies is not.
4. Record relevant environment variable names and effective Cargo profile/target configuration. Clear inherited `QUERVANT_PR15I_*` injection variables and `RUST_TEST_THREADS` for ordinary acceptance. Do not dump secrets. An unexplained compiler/target override that changes semantics is a scoped stop.
5. Create one new ignored task-owned evidence directory. Use task-specific variables, for example:

```sh
PERF07B_F1_ROOT="$(git rev-parse --show-toplevel)"
PERF07B_F1_BASE=5a2b79219e441bf7eadb2362601befcc0ea3956b
PERF07B_F1_MAIN=8a89fc6d1bca88941967ddc9b29d686b64a0a97a
PERF07B_F1_EVIDENCE="$PERF07B_F1_ROOT/target/perf07-b-f1-evidence-$$"
test ! -e "$PERF07B_F1_EVIDENCE"
mkdir -p "$PERF07B_F1_EVIDENCE"
```

Check each command's status. A collision requires another new task-specific directory, not overwriting an existing receipt. Set `PERF07B_F1_PLAN` to the actual absolute path of the supplied Markdown file. Do not repurpose `HOME` or `CODEX_HOME`.

### 4.2 Extract the approved patch and control helpers

Run this exact bootstrap with the supplied file path and evidence directory. It creates files exclusively, or reuses byte-identical prior extractions. A mismatch stops extraction.

```sh
python3 - "$PERF07B_F1_PLAN" "$PERF07B_F1_EVIDENCE" <<'PY'
import hashlib
from pathlib import Path
import re
import sys

plan = Path(sys.argv[1]).read_text(encoding="utf-8")
out = Path(sys.argv[2])
items = [
    ("PERF07B_F1_PATCH", "diff", "perf07b-f1.patch"),
    ("PERF07B_F1_INJECT", "python", "inject_r12_blocking_control.py"),
    ("PERF07B_F1_RUN", "python", "run_r12_blocking_control.py"),
]
for marker, language, filename in items:
    pattern = (
        r"<!-- " + marker + r"_BEGIN -->\n```" + language
        + r"\n(.*?)\n```\n<!-- " + marker + r"_END -->"
    )
    blocks = re.findall(pattern, plan, flags=re.S)
    if len(blocks) != 1:
        raise SystemExit(f"STOP: expected one {marker} block, found {len(blocks)}")
    data = (blocks[0] + "\n").encode("utf-8")
    if filename.endswith(".patch"):
        want = "fc8ff19805c79dba2f0c848f93372673b4c03aa8d16ac7df1c026623983d5eb2"
        if hashlib.sha256(data).hexdigest() != want:
            raise SystemExit("STOP: supplied patch differs from the validated design")
    path = out / filename
    if path.exists():
        if path.read_bytes() != data:
            raise SystemExit(f"STOP: refusing to overwrite different {path}")
    else:
        with path.open("xb") as handle:
            handle.write(data)
    print(filename, len(data), hashlib.sha256(data).hexdigest())
PY
```

The appendices are self-contained; none of the plan author's scratch paths is needed by the coding agent.

### 4.3 Baseline and application

Capture the three inventories from §10.1 on the clean starting revision. Run the two small baseline checks below once, using the existing command recorder. Existing authentic receipts at this exact starting revision may be adopted for baseline only when argv, source identity, actual execution, and complete raw bytes match; do not manufacture missing evidence or repeat complete QA solely for a baseline.

```sh
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07b_ -- --nocapture --test-threads=1
```

Expected: 20 and two tests respectively, zero failed/ignored. They establish the starting behavior; they do not close the review findings. Reuse the original R01 RED history. Do not create a new R01 RED commit or rerun its historical expected failure.

Apply Appendix A only after the worksheet and source checks are complete:

```sh
git apply --check --unidiff-zero "$PERF07B_F1_EVIDENCE/perf07b-f1.patch"
git apply --unidiff-zero "$PERF07B_F1_EVIDENCE/perf07b-f1.patch"
cargo +1.98.1 fmt --all -- --check
git diff --check
git diff --full-index --no-color --no-ext-diff --unified=0 > "$PERF07B_F1_EVIDENCE/applied.patch"
cmp "$PERF07B_F1_EVIDENCE/perf07b-f1.patch" "$PERF07B_F1_EVIDENCE/applied.patch"
```

Run/check these sequentially; do not continue after a nonzero status. The patch is already formatted. A failed application or comparison is not permission for fuzzy application, context guessing, new expected values, or production edits. D05/D06 define the only correction of a task-owned transcription/application mistake.

## 5. F1 design — unlock before join in both R12 cases

The existing `hold_lock` closure retains the mutex until it returns. Each repaired closure returns `(handle, received)` after `rx.recv_timeout(Duration::from_secs(5))`. Outside the closure, join the worker. If the worker panicked, use `std::panic::resume_unwind(payload)` after unlock/join. Otherwise unwrap the retained receive result with the case-specific diagnostic. All semantic, fallback, accounting, later-recovery, poison/unwind assertions and the four-case total remain intact.

The order is fixed: **receive under held lock → return from closure/unlock → join → propagate worker panic or report retained receive error → semantic assertions**. Do not move receipt waiting after unlock, detach workers, increase the five-second timeout, add sleeps, or serialize the suite globally. The current production `try_lock` implementation is unchanged.

### 5.1 Mandatory bounded rejecting controls

Normal R12 already passes both before and after the fix. It cannot establish that the failure handler is repaired. Execute two disposable controls after `FIX_TESTED` is committed:

| Control | Test-only injection immediately before worker drain | Expected rejection |
| --- | --- | --- |
| LOCK-EMPTY | `reader.shared.postings_validation.hold_lock(|| ());` in case 1 | Exact case-1 Timeout diagnostic, one selected/failed test, binary exit 101. |
| LOCK-READY | `worker_reader.shared.postings_validation.hold_lock(|| ());` in case 2 of a separate clean copy | Case 1 succeeds normally, then exact case-2 Timeout diagnostic, one selected/failed test, binary exit 101. |

Each injection blocks the worker on the exact cache mutex held by the parent. The repaired parent must unlock before the worker can finish. This is a deliberate test-only lock regression, not a production deadlock claim. Neither injection is delivered.

Use a fresh detached worktree at the same `FIX_TESTED` for each control. Appendix B makes only the named injection and refuses the implementation checkout or a previously injected body. Appendix C selects the exact already-built lib-test executable and applies a 30-second outer timeout with five-second termination grace. Compilation is outside that timeout. No success/failure conclusion is inferred from elapsed speed.

For case 1 and then case 2, use a new exclusive attempt directory below the full `FIX_TESTED` identity. This directory owns the disposable worktree and all evidence for that one invocation. Never restart an incomplete or failed invocation into its old output files. A completed authentic same-revision result may be adopted under D02; an actual failing/ambiguous control still follows D12 and is not authorization to retry. A known interruption before a conclusive runtime result may resume under D02 in a fresh directory only after the prior process is known to have stopped; preserve the interrupted attempt and mark it unaccepted. A changed `FIX_TESTED` gets its own source-specific parent directory.

Set `PERF07B_F1_CASE` to literal `1` or `2`. Check the result of each block before proceeding. `mktemp -d` creates the attempt directory exclusively. `set -C` prevents shell redirection from overwriting an existing evidence file.

```sh
set -eu
PERF07B_F1_CONTROL_PARENT="$PERF07B_F1_EVIDENCE/controls/$PERF07B_F1_TESTED"
mkdir -p "$PERF07B_F1_CONTROL_PARENT"
PERF07B_F1_CONTROL_RUN="$(mktemp -d "$PERF07B_F1_CONTROL_PARENT/case-$PERF07B_F1_CASE-XXXXXXXX")"
PERF07B_F1_CONTROL="$PERF07B_F1_CONTROL_RUN/worktree"
git worktree add --detach "$PERF07B_F1_CONTROL" "$PERF07B_F1_TESTED"
```

```sh
(
    set -eu
    set -C
    test "$(git -C "$PERF07B_F1_CONTROL" rev-parse HEAD)" = "$PERF07B_F1_TESTED"
    git -C "$PERF07B_F1_CONTROL" rev-parse HEAD > "$PERF07B_F1_CONTROL_RUN/source-head.txt"
    git -C "$PERF07B_F1_CONTROL" rev-parse HEAD^{tree} > "$PERF07B_F1_CONTROL_RUN/source-tree.txt"
    python3 "$PERF07B_F1_EVIDENCE/inject_r12_blocking_control.py" \
      --repository "$PERF07B_F1_CONTROL" \
      --implementation-repository "$PERF07B_F1_ROOT" \
      --case "$PERF07B_F1_CASE" \
      > "$PERF07B_F1_CONTROL_RUN/injection.stdout" \
      2> "$PERF07B_F1_CONTROL_RUN/injection.stderr"
    git -C "$PERF07B_F1_CONTROL" diff -- crates/quervant-core/src/segment/reader.rs \
      > "$PERF07B_F1_CONTROL_RUN/control.patch"
)
```

Compile from the disposable worktree, outside the runtime timeout. The build exit status is retained even on compilation failure; a nonzero block result stops that control.

```sh
(
    set -eu
    set -C
    cd "$PERF07B_F1_CONTROL"
    if cargo +1.98.1 test --locked -p quervant-core --lib --no-run --message-format=json \
      --target-dir "$PERF07B_F1_EVIDENCE/control-target" \
      > "$PERF07B_F1_CONTROL_RUN/build.jsonl" \
      2> "$PERF07B_F1_CONTROL_RUN/build.stderr"
    then
        PERF07B_F1_BUILD_EXIT=0
    else
        PERF07B_F1_BUILD_EXIT=$?
    fi
    printf '%s\n' "$PERF07B_F1_BUILD_EXIT" > "$PERF07B_F1_CONTROL_RUN/build.exit"
    exit "$PERF07B_F1_BUILD_EXIT"
)
```

Run only after that build returned zero. The runner is invoked from the same control worktree and consumes only that attempt's build output. It creates its raw log exclusively; the shell also protects the receipt, stderr and wrapper-status files from overwrite.

```sh
(
    set -eu
    set -C
    cd "$PERF07B_F1_CONTROL"
    if python3 "$PERF07B_F1_EVIDENCE/run_r12_blocking_control.py" \
      --build-json "$PERF07B_F1_CONTROL_RUN/build.jsonl" \
      --log "$PERF07B_F1_CONTROL_RUN/control.raw" \
      --case "$PERF07B_F1_CASE" \
      > "$PERF07B_F1_CONTROL_RUN/receipt.json" \
      2> "$PERF07B_F1_CONTROL_RUN/runner.stderr"
    then
        PERF07B_F1_RUNNER_EXIT=0
    else
        PERF07B_F1_RUNNER_EXIT=$?
    fi
    printf '%s\n' "$PERF07B_F1_RUNNER_EXIT" > "$PERF07B_F1_CONTROL_RUN/runner.exit"
    exit "$PERF07B_F1_RUNNER_EXIT"
)
```

For acceptance, require build.exit=0, runner.exit=0, the receipt's underlying returncode=101, all expected-diagnostic/one-test/one-failure predicates true, and source-head.txt=`FIX_TESTED`. Preserve hashes of these files in the new fixup manifest. A nonzero build is not the expected test rejection; a nonzero wrapper is not acceptance. Do not infer source identity solely from a binary filename.

Return to the implementation checkout. Verify that the control's only tracked difference is the exact saved two-line injection. Restore `crates/quervant-core/src/segment/reader.rs` in that task-owned control worktree to `FIX_TESTED`, then remove the now-clean worktree with ordinary `git worktree remove "$PERF07B_F1_CONTROL"`. Do not remove `$PERF07B_F1_CONTROL_RUN`: its evidence files must survive cleanup. Confirm the implementation checkout remained at clean `FIX_TESTED`. Execute the next case in its own new attempt directory.


Binary exit 0, outer timeout 124/137, a different panic, zero selected tests, compilation failure, or missing evidence leaves F1 acceptance failed/unverified. Do not treat those outcomes as the prescribed rejection, increase timeouts, or retry to obtain the intended diagnostic.

## 6. F2 design — complete Q04 observations and independent corruption proof

### 6.1 Fixed fixture and routes

Keep `documents(30) + other_documents(2,30)`, one segment, `request_asc(term_common(),3)`, default duplicate configuration, default limits except the existing scanned cap, and the five existing error rows. The patch guards physical doc_count=32, key order from `bounded_key(0..32)`, actual effective-live mask length 32/all true, persisted grp field norms, grp/common df=30, and the 218-byte payload.

Keep header `[7,1,30,30,30,30,0x96,0x01]` and the existing document/frequency layout guards. The only positional mutation remains relative payload byte 214 from 1 to 0; assert the rebuilt POSTINGS body changes exactly one byte. Real `CopiedSegment::rebuild` recomputes the container's existing digests. No encoder or cryptographic primitive is implemented or modified.

`physical::callbacks()` counts successful completed callbacks in the shared `visit_strict_term_payload_with<const DEFERRED>` body, so it covers the normal deferred/eager choice. Preserve that normal choice. No ForceEager, ForceLegacy, or new route is introduced. Each healthy control requires one strict route, one physical evaluator and 30 callbacks. Every primary error requires zero completed callbacks. C0 fails before physical dispatch; its strict/evaluator counts are both zero. The remaining primary cases enter one strict route/evaluator. Legacy route count is zero for these healthy and primary attempts.

### 6.2 Fixed errors

| Row | Required primary error, all three attempts |
| --- | --- |
| P29 | `SearchError::Segment(SegmentError::Corrupt { context: "postings", detail: "zero position length" })` |
| P29+D0 | The same positional error wins over key corruption. |
| C0+P29+D0 | `SearchError::Index(IndexError::Segment(SegmentError::InvalidUtf8 { context: "keyword", .. }))` |
| D0 | `SearchError::Segment(SegmentError::InvalidUtf8 { context: "doc key", .. })` |
| Early-cap+P29 | `SearchError::ResourceLimit { limit: 5, requested: 6 }` precedes the late positional fault. |

Retain exact variant/context/detail/limit/requested matching. Do not replace it with `is_err`, a substring, or another error variant.

### 6.3 Complete counter matrix

Reset existing route/physical witnesses and B observations before each measured query, while retaining the same row snapshot for its first, repeat and forced attempts. `ForceValidationGuard` applies only during the third search and is dropped before assertions. Resetting observations must never clear a cache or rebuild a snapshot.

`V` = position-varint attempts; `B` = consumed position bytes; `H` = cache hits; `F` = fully validated ordinary finishes; `I` = inserted keys; `A` = table admissions. Refusals and evictions are zero throughout this matrix. Assert the entire `Counts` value, including those zeros.

| Row | Attempt | V = B | H | F | I | A | Strict / evaluator | Completed callbacks |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | ---: |
| P29 | First, repeat, forced | 147 | 0 | 0 | 0 | 0 | 1 / 1 | 0 |
| P29+D0 | First, repeat, forced | 147 | 0 | 0 | 0 | 0 | 1 / 1 | 0 |
| C0+P29+D0 | First, repeat, forced | 0 | 0 | 0 | 0 | 0 | 0 / 0 | 0 |
| D0 | First | 150 | 0 | 1 | 1 | 1 | 1 / 1 | 0 |
| D0 | Repeat | 0 | 1 | 0 | 0 | 0 | 1 / 1 | 0 |
| D0 | Forced | 150 | 0 | 1 | 0 | 0 | 1 / 1 | 0 |
| Early-cap+P29 | First, repeat, forced | 30 | 0 | 0 | 0 | 0 | 1 / 1 | 0 |
| Healthy | First | 150 | 0 | 1 | 1 | 1 | 1 / 1 | 30 |
| Healthy | Repeat after matrix | 0 | 1 | 0 | 0 | 0 | 1 / 1 | 30 |

D0's first search finishes postings before key resolution fails, so a validation fact is retained. Its repeat hits that fact and must still expose the same key error. Its forced attempt finishes ordinary validation again, but publication finds the existing key: **F=1, I=0, A=0**. Do not change that expected state to another insertion or zero ordinary finishes.

The early cap permits decoding six frequency-one records before the unchanged scanned meter rejects requested=6 against limit=5. Thus 30 positional components/bytes are observed, and no terminal EOF or publication occurs.

The five existing absent controls remain on their respective mutated snapshots. Require `Counts::default()` for each. Four return total zero, empty hits, no cursor; C0 preserves its eager keyword-column error. The healthy first control also asserts the three literal keys and next-cursor presence. The healthy repeat retains full response/cursor and score-bit parity through `c3_assert_full_response`.

### 6.4 Independent Full-reader probe

Add exactly one direct codec probe before the query matrix:

1. Build a position-only corrupted container from pristine bytes, preserving exact extent/count and real checksums.
2. Open it using unmetered `SegmentReader::open`, separate from every query snapshot owner. Never call `into_doc_freq`.
3. Verify grp/common extent and df=30; reset B observations just before opening its Full cursor.
4. Accept literal doc IDs 0 through 28 inclusive, each frequency one and one materialized occurrence.
5. The next call for doc 29 must return the exact `SegmentError::Corrupt` zero-position-length error.
6. Require V=B=147 and every other B counter zero. Drop the cursor after the error; it never warms a query owner.

The probe is not a search or a new test registration. The final Q04 receipt is **15 primaries + seven controls = 22 searches; independent Full probes=1**. The `primaries` and `controls` bookkeeping increments only after the corresponding assertions pass; operation observations record activity during execution. Per-attempt output records actual observations; printed constants do not replace assertions.

## 7. F3 design — complete RF01's literal oracles

Insert the Appendix A singleton block immediately before its existing `per_hit += 1`. Preserve total=1, key=`d00007`, no cursor, and exact score bits from `perf07b_oracle(1,1,1,260,260)`.

The complete projected fields must be exactly this ordered vector:

| Field | Required typed value |
| --- | --- |
| `title` | `FieldValues::Single(FieldValue::Text("alpha alpha alpha alpha gamma gamma".to_owned()))` |
| `n` | `FieldValues::Single(FieldValue::I64(7))` |
| `tag` | `FieldValues::Single(FieldValue::Keyword("t7".to_owned()))` |

The title is derived independently from input index 7: four alpha tokens and two gamma tokens. Use the supplied literal, not the output or a second search. Assert singleton generation/view equal the held snapshot and aggregation is None before retaining the response.

Immediately before retaining the absent response, assert its generation/view equal the same snapshot and aggregation is None. Preserve its zero total, empty hits and no cursor.

No requests, providers, helpers, imports, counters or registrations are added. Keep **28 successful requests / 14 full-response pairs / 121 first-pass literal hit checks plus 121 corresponding repeated-response comparisons = 242 per-hit comparisons**. Preserve explicit score-bit comparisons and unchanged provider requests on repeats. A green job or a compiled ignored test does not replace an actual real-service execution of the modified RF01.

## 8. F4 design — correct three documentation blocks

Use the exact Appendix A comments. They say that ordinary access validates positional fields, while eligible owner-bound certified access reuses a completed validation of the same immutable extent and omits positional payload decoding/checks. Document/frequency checks and limits remain in place.

Only the `DocFreqPosting`, shared `read_one_with`, and `DocFreqPostingsReader::next` comment blocks change. Keep `into_doc_freq` and all declarations/bodies unchanged. The architectural contract already describes the behavior correctly; it needs no rewrite.

## 9. Freeze the candidate and prove scope

After applying the exact patch and any development checks, require a clean `git diff --check` and byte-for-byte equality between the complete current Rust diff and Appendix A. Stage **only the four listed Rust paths** and commit as the actual `FIX_TESTED`. Do not stage foreign files with `git add .` or `git add -A`.

Record:

- `FIX_BASE`, `MAIN_BASE`, `FIX_TESTED`, their trees, and all four before/after source blobs.
- The complete changed-file set: exactly the four Rust paths before the documentation commit.
- The canonical patch SHA-256 and actual source-diff bytes.
- Clean tracked status and the preserved untracked-file list.

Set `PERF07B_F1_TESTED` to the actual full commit ID. Run the controls and final acceptance on that immutable revision. The supplied `docs/pr-artifacts/perf-07-b/evidence/record_command.py` can record the clean main-checkout commands unchanged. Verify its §1 hash and copy it to task-owned scratch or invoke it in place. Use unique `f1-*` receipt labels and a new output directory. Example:

```sh
python3 docs/pr-artifacts/perf-07-b/evidence/record_command.py \
  --root "$PERF07B_F1_ROOT" --out "$PERF07B_F1_EVIDENCE/commands" \
  --label f1-focused-01 -- \
  cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1
```

The deliberately modified control worktrees use their dedicated build/raw/receipt records, not a false claim that their tracked source is clean. Link each control to `FIX_TESTED`, save its exact two-line test-only diff, and keep its expected failure separate from ordinary PASS tests.

Any later source/test/build change creates a new `FIX_TESTED`; preserve and mark superseded receipts. Repeat affected acceptance and all 17 local QA commands after a source/test change. Do not mix results from different fixup revisions into one final pass.

## 10. Mandatory final verification

Run commands sharing a Cargo output directory or real service sequentially. Yield long-running commands and provide progress updates; do not block the interaction with long sleeps. Preserve every actual exit status and raw log. Zero selected tests, ignored-only execution, or compilation alone cannot satisfy a required execution.

### 10.1 Test inventories

Capture these before the patch and after `FIX_TESTED`; compare fully qualified name sets and ignore attributes, not just totals:

```sh
cargo +1.98.1 test -p quervant-core --lib -- --list
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list
```

Required added/removed sets are empty. Preserve 1,254 default lib registrations at this source, including the 20 B units; 16 physical integration registrations, including the two B filesystem tests; and three ignored-by-default real RustFS bodies, including B RF01. Preserve exact prefix `segment::tests::` with 83 names. The two storage collisions explain the broad execution count of 85. Feature-dependent broader inventories must be compared in the same feature regime; do not project a default count onto an unmeasured regime.

### 10.2 Focused and inherited regression runs

Execute these nine commands on `FIX_TESTED`:

```sh
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=8
cargo +1.85.0 test -p quervant-core --all-features --lib perf07b_ -- --nocapture --test-threads=8
cargo +1.98.1 test -p quervant-core --lib perf07a_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib segment::tests:: -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib segment::reader:: -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib c2_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib c3_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1
```

Each B unit filter selects 20, no ignored tests. Retain original R/Q/P row witnesses, with the Q04 clarification above. The full physical target selects 16, including I01's 40 searches/400 per-hit checks and I02's 32 successful page calls/320 per-hit checks plus stale-cursor rejection. The broad codec filter selects 85; all pass. Keep the explicit parallel executions; a failure is not permission to serialize every test. Add no stress repeats beyond these and the two fixed controls without a concrete new failure and applicable matrix rule.

### 10.3 Real RustFS acceptance

Use the existing production S3ObjectStore/RemoteIndex harness and exact CI-pinned image:

```text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Prefer available Podman; use Docker only if Podman is unavailable. Create one task-owned container, task-unique test bucket and existing unique test prefixes/workspaces. Bind `127.0.0.1:19007` to container port 9000. Check that port first; an unrelated listener is a service blocker, not permission to stop it or choose another port.

Use test credentials only: `RUSTFS_ACCESS_KEY=quervanttest`, `RUSTFS_SECRET_KEY=quervantsecret` for the container; set these process-scoped test variables for the test commands:

```text
QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007
QUERVANT_RUSTFS_REGION=us-east-1
QUERVANT_RUSTFS_BUCKET=<actual task-owned unique bucket>
QUERVANT_RUSTFS_ACCESS_KEY=quervanttest
QUERVANT_RUSTFS_SECRET_KEY=quervantsecret
```

Use this exact launch shape after choosing Podman or Docker under D08. The variable values below are task-owned names; the bucket needs no separate CLI creation because all four retained test bodies call `create_bucket_if_absent()` and use distinct remote prefixes/workspaces.

```sh
if command -v podman >/dev/null 2>&1; then
    PERF07B_F1_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
    PERF07B_F1_RUNTIME=docker
else
    printf '%s\n' 'BLOCKED: no prescribed container runtime'
    # Apply D09; do not execute the remaining service-only blocks.
fi
PERF07B_F1_SERVICE_ID="$(date -u +%s)-$$"
PERF07B_F1_CONTAINER="quervant-perf07b-f1-$PERF07B_F1_SERVICE_ID"
PERF07B_F1_BUCKET="quervant-perf07b-f1-$PERF07B_F1_SERVICE_ID"
PERF07B_F1_SERVICE_EVIDENCE="$(mktemp -d "$PERF07B_F1_EVIDENCE/rustfs-XXXXXXXX")"
```

Check the status of each command. If runtime selection was blocked, skip only dependent service work. Otherwise run this block; a port-bind or launch failure is D09:

```sh
(
    set -eu
    set -C
    python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 19007))
PY
    "$PERF07B_F1_RUNTIME" run --detach \
      --name "$PERF07B_F1_CONTAINER" \
      --publish 127.0.0.1:19007:9000 \
      --env RUSTFS_ACCESS_KEY=quervanttest \
      --env RUSTFS_SECRET_KEY=quervantsecret \
      rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c \
      > "$PERF07B_F1_SERVICE_EVIDENCE/container.id" \
      2> "$PERF07B_F1_SERVICE_EVIDENCE/launch.stderr"
    "$PERF07B_F1_RUNTIME" inspect "$PERF07B_F1_CONTAINER" \
      > "$PERF07B_F1_SERVICE_EVIDENCE/container-inspect.json"
)
```

The image uses its normal entrypoint, with no added application command or mounted data volume. Probe `http://127.0.0.1:19007/health` using `curl --fail --silent --show-error --max-time 2`, at most 30 probes with two-second intervals. Record each attempt and exit; the first successful probe ends the loop. Yield the command while waiting so progress reporting remains possible. Record the image ID/digest, runtime/version, owned container name, port, actual bucket, health and workspace identities. Missing runtime/image/service or failed setup is scoped DEFER AND CONTINUE; never substitute a fake.

For both test commands below, pass the five stated `QUERVANT_RUSTFS_*` variables through an `env` prefix to the existing recorder; use `QUERVANT_RUSTFS_BUCKET="$PERF07B_F1_BUCKET"`. Use labels `f1-rustfs-pr15g-b` and `f1-rustfs-perf06-b1`. Keep those variables scoped to the real-service commands rather than exporting them into unrelated QA. Preserve runtime setup/health output separately from the clean-source test receipts.

Execute the two existing whole targets serially:

```sh
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
```

The first must run all three named bodies, including the changed B RF01, with zero failed/ignored in that invocation. The second must run the retained B1 body. Record RF01's 28/14/242 witness and actual provider-before/after equality. Complete remote materialization is unchanged; no inference about positional network bytes or speed follows from provider counts. After capture, remove only the task-owned container. Drop test owners before task-workspace cleanup; preserve unrelated local or remote data.

### 10.4 Full local QA — 17 commands

The original B plan §12.3.7/D14 requires this complete matrix after test changes; `AGENTS.md` independently requires final local validation. This is not a documentation-only waiver. Run once on the final `FIX_TESTED` unless a new source correction requires revalidation.

| ID | Exact command | Required result |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit 0, no delta. |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit 0, no delta. |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit 0, no warning suppression. |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Same. |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Same on MSRV. |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Same on MSRV. |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | Actual passed/failed/ignored counts by target. |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same; ignored services do not count as real execution. |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same on MSRV. |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same on MSRV. |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | At least 85% applicable production Rust lines. |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Separately measured at least 85%. |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit 0. |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit 0. |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Compile only; no acquisition. |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | Existing synthetic adapter contract passes. |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | Existing script suite passes; preserve actual summary. |

Coverage remains workspace-wide across applicable production crates, with the existing scope/exclusions and no new exclusions. Record Lines, Missed Lines, covered=total−missed, and percentage for both regimes. Old 93.84%/93.46% values are historical; report the actual new measurements. A coverage percentage does not replace the corrected semantic assertions or real-service acceptance.

### 10.5 Failure classification

For any failed command, preserve the first relevant raw output and classify: introduced regression, fixup implementation defect, deterministic pre-existing failure, nondeterministic/flaky failure, or environment/harness failure. A pre-existing classification needs the same failure reproduced on `FIX_BASE` in an isolated checkout; one bounded reproduction of the exact failing command is allowed. A flaky classification needs evidence of nondeterminism. Do not call something unrelated merely because it lies outside the edited files. Do not rerun repeatedly until green or change test/coverage/ignore/feature settings to hide a failure.

## 11. Evidence, documentation, and final source identity

Create the §3.2 report with: scope; actual identities; the eight-item worksheet; F1–F4/invariant mapping; source audit; baseline versus final evidence; all command statuses and actual counts; two control injections/results; real-service topology/body evidence; both coverage reports; rule/failure ledger; residual risks; CI status; delivery status.

Before closing local acceptance, include a final adversarial self-review. Address these concrete counterexamples: a worker blocked on the held mutex; a zero callback count caused by an unused witness; a repeated D0 query incorrectly suppressing the key error; a failed/incomplete positional traversal publishing a fact; a Full probe accidentally sharing a query owner; and two equally wrong singleton/absent responses passing repeat equality. Link each to the actual rejecting/positive evidence and F1-I1–F1-I7. For any remaining plausible violation, record its severity and the §13 rule/residual disposition. Do not add new source or silently accept a new correctness risk during self-review.

Retain authentic failed attempts that informed diagnosis. Preserve raw logs losslessly, using Base64 if needed to avoid committed whitespace errors. Record decoded lengths and SHA-256. Do not edit log contents, reconstruct missing receipts, or treat a truncated excerpt as a complete log. A new manifest covers only the new fixup evidence and does not hash itself. The original B manifest/report remain byte-identical.

Append one dated roadmap subsection linking the new report. Use **IMPLEMENTED — acceptance pending** while any required acceptance is open, or **IMPLEMENTED — local acceptance passed; hosted CI pending** when local acceptance passes before publication. Independent review/merge remains open. Do not mark the series DONE or advance to C. The later terminal receipt and PR-body status may record eventual hosted CI without creating another documentation-commit/CI loop.

Copy this plan verbatim to its declared repository path. Commit new docs/evidence as `H_FIX` after `FIX_TESTED`; record the actual full IDs. Require:

1. `FIX_TESTED..H_FIX` contains only the new documentation/evidence allowlist and the appended roadmap subsection.
2. Every source/test/build/toolchain/workflow/benchmark blob at `H_FIX` equals `FIX_TESTED`.
3. The complete four-file Rust delta from `FIX_BASE` still equals Appendix A. All other source paths equal `FIX_BASE`.
4. Historical evidence and original reports/manifests remain unchanged.
5. All committed ranges and current worktree/index pass whitespace checks.

Preserve results of:

```sh
git diff --check "$PERF07B_F1_BASE".."$PERF07B_F1_TESTED"
git diff --check "$PERF07B_F1_BASE".."$PERF07B_F1_HEAD"
git diff --check "$PERF07B_F1_TESTED".."$PERF07B_F1_HEAD"
git diff --check "$PERF07B_F1_MAIN".."$PERF07B_F1_HEAD"
git diff --check
git diff --cached --check
```

Set `PERF07B_F1_HEAD` to actual `H_FIX` after its commit. Empty worktree output does not prove the committed ranges clean. Compare the candidate Rust delta with Appendix A using the exact full-index/zero-context diff options and the four paths, and separately verify the complete changed-file allowlist so an unexpected fifth file cannot be hidden by path filtering.

```sh
(
    set -eu
    set -C
    git diff --full-index --no-color --no-ext-diff --unified=0 \
      "$PERF07B_F1_BASE" "$PERF07B_F1_HEAD" -- \
      crates/quervant-core/src/search/unified.rs \
      crates/quervant-core/src/segment/postings.rs \
      crates/quervant-core/src/segment/reader.rs \
      crates/quervant-core/tests/pr15g_b_rustfs.rs \
      > "$PERF07B_F1_EVIDENCE/final-$PERF07B_F1_HEAD-source.patch"
    cmp "$PERF07B_F1_EVIDENCE/perf07b-f1.patch" \
      "$PERF07B_F1_EVIDENCE/final-$PERF07B_F1_HEAD-source.patch"
    git diff --name-status "$PERF07B_F1_BASE" "$PERF07B_F1_HEAD"
)
```

On a verified resume, compare a pre-existing final-source artifact to freshly captured output in a new exclusive file; never overwrite the old artifact. Its name includes `H_FIX` so a new final revision cannot reuse the prior revision's evidence accidentally.

## 12. Delivery and hosted CI

### 12.1 Existing PR update

Re-read the remote branch, `main`, and PR #136 immediately before any external write. Require the recorded prior head, unchanged target/base, open/unmerged status, and a fast-forward update to `H_FIX`. A concurrent independent change stops the affected push/body replacement. Preserve draft/readiness state.

Push normally to the existing branch. From a normal branch checkout use `git push origin dev/perf-07-b`; from the authorized detached worktree use `git push origin HEAD:refs/heads/dev/perf-07-b`. Never force push. Verify local `H_FIX`, `git ls-remote --heads origin dev/perf-07-b`, and PR `headRefOid` agree after the push.

Prepare the exact PR body in a UTF-8 file and update with `gh pr edit 136 --repo yduchesne/quervant --body-file <actual-file>` or an equivalent structured connector argument. Preserve existing historical content; append the concrete fixup section below with actual values. Compare the latest remote body to the body read before preparing the update; if another actor changed it, stop that replacement rather than overwriting their content. No comment/review submission or reviewer notification is part of this plan.

### 12.2 Suggested PR-body addition

Use this content, replacing factual fields with actual measured values and states:

```markdown
## PERF-07-B-F1 review corrections

The review found that R12 could hang while reporting a blocking-lock regression,
Q04 did not assert its callback/publication boundaries, and RF01 omitted literal
checks for its singleton and absent cases. This fixup releases the R12 lock before
joining, verifies the complete Q04 observation matrix with healthy callback
controls and an independent Full-reader corruption probe, and completes RF01's
literal projection and snapshot-metadata checks. Three stale API comments are
also corrected.

Source: FIX_BASE <actual>; FIX_TESTED <actual>; delivered head <actual>.
Validation: two bounded R12 rejecting controls <results>; focused/default/MSRV
regressions <results>; real FsDirectory and RustFS bodies <results>; workspace
coverage <actual default/all-feature percentages>; hosted run <actual ID/status>.
Disposition: <actual fixup acceptance state>; independent re-review and merge pending.

Plan: docs/pr-artifacts/perf-07-b/PERF07B_F1_DETAILED_FIXUP_PLAN.md
Report: docs/pr-artifacts/perf-07-b/PERF07B_F1_EXECUTION_REPORT.md
```

Do not fill unavailable results with projected success. The production cache/decoder behavior and PERF-07-I timing ownership remain as documented in the existing PR body.

### 12.3 Observe the matching run once; do not trigger duplicate suites

The existing workflow runs on `pull_request` and on pushes to `main`, not pushes to the feature branch. The normal PR update triggers its ordinary CI. Do not edit the workflow, dispatch another run, or add a feature-branch push trigger.

Discover the actual new run using event `pull_request`, head SHA `H_FIX`, and workflow `.github/workflows/ci.yml`; for example:

```sh
gh api --method GET repos/yduchesne/quervant/actions/runs \
  -f event=pull_request -f head_sha="$PERF07B_F1_HEAD" -f per_page=100
```

Require matching new-source outcomes for `rust`, `msrv`, `python-benchmark-framework`, `benchmark-adapter-contract`, and `rustfs`. Record run/attempt, event, head/base, job IDs and conclusions, and actual checkout revision. Distinguish GitHub's synthetic PR merge checkout from the branch head; verify its parents/tree rather than assuming identity.

Use at most 20 observations, 30 seconds apart, through yielding waits. Retrieve the RustFS job log and require the named `perf07b_rf01_real_rustfs_lexical_cold_and_warm ... ok` line and a non-skipped successful target summary. A green job with unavailable body evidence leaves that item unverified. Pending/unavailable after the bound is DEFER AND CONTINUE; failed/cancelled is not success and does not authorize an automatic rerun.

After `H_FIX` and current CI state are known, create the terminal receipt **outside tracked source**, so it can name final identities and live results without another self-referential commit. Update only the factual fixup status in the existing PR body if needed, subject to the same concurrent-edit check.

## 13. Preauthorized decisions and exception handling

Apply the most restrictive applicable rule. AUTO-RESOLVE authorizes only the action stated here. DEFER AND CONTINUE preserves independent progress while leaving the affected item open. **Any condition not covered here is HARD STOP for affected work; do not improvise.**

| ID | Observable trigger | Category | Authorized action | Prohibited action | Evidence | Affected work / owner |
| --- | --- | --- | --- | --- | --- | --- |
| D01 | Fresh remote/source/PR identities match §1 and checkout is clean | AUTO-RESOLVE | Execute §§4–12 continuously. | Routine reconfirmation at successful stages. | Source/PR read-back. | All; no escalation. |
| D02 | Resuming this same task; task-owned `FIX_TESTED`/`H_FIX` and canonical source delta are verified | AUTO-RESOLVE | Resume first incomplete step; reuse only authentic same-revision receipts with unchanged commands/raw bytes. For an interrupted control with no conclusive runtime result, verify its process stopped, preserve the unaccepted attempt, then use a new §5.1 attempt directory. D12 still forbids retrying an actual wrong result. | Reapply a duplicate patch, overwrite receipts, adopt earlier-source acceptance. | Resume identities and receipt validation. | Incomplete steps; no escalation. |
| D03 | Original checkout has unrelated edits or untracked inputs | AUTO-RESOLVE isolation | Preserve it; create a separate detached worktree at verified `FIX_BASE`, then execute there and use normal HEAD-to-existing-branch push. | Stash/reset/clean foreign work; stage unrelated files. | Original status, new worktree identity. | Source preparation; owner only if isolation unavailable. |
| D04 | Remote head/main, required source anchors, PR target/state differ from §1 outside verified task-owned resume | HARD STOP affected source/write | Record actual differences; request reconciliation/amendment. Safe read-only investigation may continue. | Rebase/merge/cherry-pick, assume equivalence, recreate PR. | Exact refs/diffs/PR state. | Source/delivery; maintainer/plan author. |
| D05 | Patch extraction/application or canonical diff comparison fails | HARD STOP, except D06 | Preserve input/error and inspect the mismatch. | Fuzzy application, broadened edit region, oracle changes. | Supplied/applied patch bytes and source. | Implementation; plan author. |
| D06 | Mismatch is proven to be this task's incomplete/transcribed application; baseline still exact and no foreign edits | AUTO-RESOLVE once | Restore only those task-owned uncommitted files to `FIX_BASE`; apply the exact canonical patch once; verify equality. | Restore foreign files, alter patch, repeat trial fixes. | Before diff, diagnosis, reapplied equality. | Implementation; otherwise D05. |
| D07 | Prescribed tool/component unavailable | DEFER AND CONTINUE after normal setup attempt | Install exact tool/component normally; continue independent work if still blocked. | Change dependency/toolchain pins, weaken QA, fabricate execution. | Version/setup result and blocked commands. | Dependent checks; environment owner. |
| D08 | Podman unavailable but Docker available | AUTO-RESOLVE | Use Docker with the identical pinned image/topology. | Substitute service/image/port. | Runtime/topology record. | Real service; no escalation. |
| D09 | Port 19007 occupied by unrelated service; no runtime; image/health/setup fails | DEFER AND CONTINUE | Preserve failure; leave real gate open; continue units/QA/docs. Clean only own container. | Stop shared service, fake RustFS, unlimited retries, select another port. | Port/launch/health/body evidence. | Real service; environment owner. |
| D10 | Fixed code produces a different oracle/count/error/route or compile/lint error | HARD STOP affected correction unless exact D06 applies | Preserve raw output and exact source; diagnose against this plan. | Change fixture, caps, expected values, route, ignore state, production code, or warning policy. | Actual versus required, first failure. | Dependent acceptance; plan author. |
| D11 | Disposable R12 control produces exact exit101/one failure/case Timeout diagnostic | AUTO-RESOLVE | Record expected rejection and runner exit0, restore/remove only own clean control worktree, continue. | Count the mutant as ordinary passing Rust test or deliver it. | Injection diff, build, raw log, receipt. | F1 acceptance; no escalation. |
| D12 | Control exits0, times out, fails another assertion, selects zero, or fails to compile | HARD STOP F1 closure | Preserve all output, restore only own disposable injection, report. | Treat 124/137 as accepted, increase timeouts, retry-to-green. | Exact return codes/diagnostic. | F1; plan author. |
| D13 | A QA failure may be pre-existing | AUTO-RESOLVE one diagnostic reproduction | Run the exact failing command once on isolated `FIX_BASE`; classify with evidence, leave final failure explicit. | Blanket unrelated/flaky label or automatic waiver. | Same-command baseline/final logs. | Failed check; maintainer for any exception. |
| D14 | Code/test changes after `FIX_TESTED` | AUTO-RESOLVE revalidation | Create new immutable `FIX_TESTED`; supersede old receipts; repeat affected acceptance and all 17 QA, including both coverages and changed RF01 real execution. | Mix revisions or retain final-pass status. | New source and command linkage. | Final verification; no escalation. |
| D15 | Broad codec filter reports 85 while exact prefix is unchanged 83 | AUTO-RESOLVE | Require all 85 pass; record two named substring collisions. | Rename tests, report 83 as selected, alter the filter to conceal the difference. | Listings and actual run. | Inventory/regression; no escalation. |
| D16 | Coverage below 85 or required test fails | HARD STOP affected acceptance | Classify per §10.5; apply only an exact available repair rule. Continue independent evidence. | Lower threshold, exclude code, omit suite, claim acceptance. | Actual coverage/failure. | Acceptance; plan author/maintainer. |
| D17 | New-head CI pending or unavailable after bounded observations | DEFER AND CONTINUE | Deliver accurate CI_PENDING/NOT_VERIFIED status and available evidence. | Infinite polling, treating pending as pass, duplicate dispatch. | Matching run/head/job states and observation count. | Hosted acceptance; maintainer can later observe. |
| D18 | RustFS job green but named-body log unavailable | DEFER AND CONTINUE | Record job success and the separate unverified real-body evidence. | Infer body execution from job color alone. | Retrieval result and job metadata. | Hosted real-body evidence; maintainer. |
| D19 | Matching CI fails or is cancelled | DEFER AND CONTINUE independent work; stop acceptance closure | Preserve logs/status. D06 alone permits correction of a proven task-owned patch-application error; after any tested-source correction perform D14 revalidation. Every other new CI defect needs a plan amendment. | Rerun/dispatch blindly, change CI, adopt another head's green run. | Actual event/head/checkout/failure. | Hosted acceptance; plan author if new defect. |
| D20 | Remote branch/body changes independently before push/body update | HARD STOP affected external write | Re-read and record competing changes; preserve local tested work. | Force push, stale body replacement, unreviewed rebase. | Prior/current refs/body. | Delivery; maintainer. |
| D21 | Transient push/body-update transport failure | DEFER AND CONTINUE with one identical safe retry | Re-read state first. If intended change already landed, record success; otherwise retry once only if no competing change. | Duplicate PR, repeated writes, guessed success, access-control workaround. | Error, read-back, retry outcome. | Delivery; account/environment owner if unresolved. |
| D22 | New prose or raw-evidence whitespace fails | AUTO-RESOLVE within new artifacts | Correct new prose whitespace; preserve raw bytes using Base64 and decoded hashes. | Rewrite old evidence or alter raw contents. | Before/after new files and hash equality. | Documentation; otherwise plan author. |
| D23 | New permanent test, production change, benchmark, merge, C–I work, or policy waiver appears necessary | HARD STOP that expansion | Report the smallest required decision; continue independent prescribed work. | Implement the expansion or approve its own exception. | Source/requirement conflict. | Scope; maintainer/plan author. |
| D24 | Any condition not explicitly covered, including contradictory instructions/oracles | HARD STOP affected work | Record exact observation, impacted invariant, completed independent work, and requested amendment. | Invent a workaround, architecture, new expected result, or acceptance exception. | Reproduction/source/logs. | Relevant scope; plan author. |

## 14. Acceptance, dispositions, and terminal handoff

### 14.1 Separate required acceptance items

| Item | Closure requirement |
| --- | --- |
| Implementation | Exact four-file canonical patch, correct comments, no unauthorized source changes. |
| F1 correctness | Normal R12 plus both independently compiled/executed bounded rejecting controls. |
| F2 correctness | Complete fixed matrix, two healthy callback witnesses, independent Full probe, correct 22-search accounting. |
| F3 correctness | Actual changed RF01 against the pinned real service, complete literal oracles and unchanged 28/14/242 repeats. |
| Regression / local QA | Required inventories, nine focused runs, both real-service targets and 17 QA commands on final `FIX_TESTED`, coverage >=85%. |
| Evidence / source freeze | New authentic receipts/manifest/report, original history intact, source equal across `FIX_TESTED..H_FIX`. |
| Hosted CI | Five passing matching jobs, actual checkout provenance, retrieved RF01 execution. |
| Delivery | Existing branch/PR head equals `H_FIX`, body read-back matches intended update, readiness preserved. |
| Independent review / merge | Maintainer-owned; always left open by the implementation agent. |

Use one honest terminal disposition:

- `PERF07_B_F1_ACCEPTANCE_PASS_REVIEW_PENDING`: implementation, correctness, local QA/evidence, and hosted CI all pass; independent re-review remains open.
- `PERF07_B_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: all required local acceptance and evidence pass; matching hosted evidence remains pending/unverified.
- `PERF07_B_F1_IMPLEMENTED_ACCEPTANCE_BLOCKED`: patch is implemented, but a required local/service/CI acceptance item failed or remains blocked. Enumerate each item and cause.
- `PERF07_B_F1_STOPPED`: source/semantic/scope mismatch prevented completion. State exactly which independent tasks finished and where dependent work stopped.

Report `DELIVERY_STATUS=DELIVERED`, `LOCAL_ONLY`, or `NOT_ATTEMPTED` separately. A delivery failure is not a fabricated test failure, and a green test is not a delivery receipt.

The terminal receipt must contain actual repository/branch/PR; `MAIN_BASE`, `FIX_BASE`, `FIX_TESTED`, `H_FIX` and trees; canonical source-diff identity; F1–F4 statuses; both control outcomes; Q04 observations/probe/calls; real FsDirectory/RustFS results/topology; per-command PASS/FAIL/BLOCKED/NOT APPLICABLE; actual coverage; manifest/source freeze; CI event/head/checkout/run/jobs/body evidence; applied decision rules; unresolved failures; preserved foreign files; actual delivery/read-back; residual limits; independent review and merge open.

Check disk use at completion. Below 60%, record that cleanup was unnecessary. At or above 60%, follow the repository's existing cleanup instruction only where its effects are known to be task-owned; if the helper is unavailable or its operation would remove unrelated data, stop that cleanup and report the limitation. Never delete unrelated services/files to satisfy a cosmetic completion requirement.

### 14.2 Reviewer checklist

- [ ] Complete Rust diff equals Appendix A; only four source paths changed.
- [ ] Both R12 joins occur after `hold_lock` returned; worker panic and timeout paths preserve failure.
- [ ] Both separate blocking controls reject with the intended bounded failure and are absent from delivered source.
- [ ] Q04 positive controls show callbacks=30 and the expected route; all 15 primary attempts assert callbacks=0.
- [ ] Every complete Counts value matches the fixed matrix, including D0 forced F=1/I=0/A=0.
- [ ] Separate unmetered Full probe reaches the intended late fault and cannot prime query owners.
- [ ] RF01 singleton fields and both responses' metadata/aggregation are independently asserted.
- [ ] Test names, ignore attributes, query counts, typed errors, limits, R01, and unaffected tests remain intact.
- [ ] API comments describe ordinary versus certified validation correctly.
- [ ] Actual final local, real-service and hosted evidence is linked to the delivered source.
- [ ] Historical reports/manifests are preserved and current status is recorded in new artifacts.
- [ ] No speed claim, production redesign, C–I work, merge, or self-approved independent review.

## 15. Residual limits and next-stage context

The two blocking controls prove cleanup for a worker waiting on this mutex; they do not prove termination of an arbitrarily defective worker. The outer timeout bounds such a diagnostic run and classifies it as failed, not accepted. Normal production cache contention still uses conservative nonblocking fallback.

The tests prove the specified callback/publication and real-response boundaries for these fixtures; they do not establish general throughput, cache-hit rates, memory RSS, optimal FIFO size, or cross-engine speed. The real RustFS test establishes its actual harness path, not every provider failure mode; inherited remote fault/conformance tests remain in hosted CI. These limits are accepted scope boundaries, with timing owned by PERF-07-I.

| Residual limit | Severity for this fixup | Disposition / owner |
| --- | --- | --- |
| An arbitrarily defective worker could still fail to terminate after unlock. | Medium diagnostic risk; no new production behavior. | Accepted bounded test limitation: the disposable runner terminates and rejects at its outer bound. Any observed occurrence stops F1 under D12. |
| Fixed Q04/RF01 fixtures cannot prove all possible corruptions or responses. | Low residual test-coverage limit after prescribed cases and inherited suites pass. | Accepted scope; retain full inherited regression. Any concrete contradictory case invokes D24. |
| Real-service or new-head CI execution may be unavailable. | High acceptance consequence, not an accepted missing proof. | Deferred to environment/maintainer only; required gate stays BLOCKED/NOT VERIFIED. |
| Timing, broad cache effectiveness and process-memory behavior are unmeasured. | No correctness claim depends on them; performance remains unqualified. | Deferred to PERF-07-I; no speedup claim in this fixup. |

After fixup acceptance, independent review and actual merge remain necessary. PERF-07-C is the next roadmap priority after B; this plan does not authorize its implementation. No new runtime architecture is proposed by this fixup.

## 16. Plan-author validation and source references

The plan author applied the exact Appendix A bytes to a disposable checkout of `FIX_BASE`, leaving the implementation branch and PR unchanged. These are authoring checks of the prescribed candidate, not substitutes for the coding agent's final `FIX_TESTED` acceptance receipts.

| Authoring check | Observed result |
| --- | --- |
| Rust 1.98.1 formatting and canonical source scope | The candidate was formatted; its complete four-file, full-index, zero-context diff has the §1 patch SHA-256. |
| `cargo +1.98.1 test --locked -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1` (task-owned target directory) | **20 passed, zero failed/ignored.** The complete Q04 matrix matched §6, including both healthy callbacks=30, all 15 primary callbacks=0, independent Full probe V=B=147, and 15+7=22 search accounting. |
| `cargo +1.98.1 clippy --locked -p quervant-core --all-targets --all-features -- -D warnings` (task-owned target directory) | **Passed.** This compiled the modified RF01 assertions; it did not execute the ignored real-service body. |
| Appendix B/C Empty blocking control, separately compiled candidate copy | **Expected rejection observed:** exactly one selected/failed test, binary exit 101, exact case-1 Timeout diagnostic, runner exit 0; no outer-timeout termination. |
| Appendix B/C Ready blocking control, separate clean candidate copy | **Expected rejection observed:** exactly one selected/failed test, binary exit 101, exact case-2 Timeout diagnostic, runner exit 0; no outer-timeout termination. |
| Independent plan audits | F1/F4, Q04 oracle/instrumentation, and RF01/QA/CI/evidence audits agreed on the prescribed source changes. Execution-order, resume-evidence, and counter-wording corrections are included here. |

For audit traceability, authoring raw-log SHA-256 values were: unit run `2d34fc3ac2365f44ff8976ccb94be727fdd01513595e82e8dcfb694443cae045`; Clippy `bcfb55c1335929ead745881e2c7e4e0889a4e7f20d965922721bf4d6162b0753`; Empty control `693d48b5de0c49c30f9173b8a46cb449b8f0f48d91663945c93d5b43c248a47b`; Ready control `09ac41c7ffcf27c429439051354764e72cc8b594a41f928e8dd4eae142f7accc`. The coding agent does not need those scratch logs to execute this self-contained plan and must produce its own authentic final receipts.

The author did **not** run the entire final 17-command QA matrix, new coverage, the changed RF01 against a live service, or new-head hosted CI. Those remain explicit execution requirements. No source commit, branch push, PR edit, merge, or performance acquisition was performed while authoring this plan.

The authoring source is the immutable PR head in §1. Relevant references:

- [Authoring guide](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
- [Original B execution contract](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/docs/pr-artifacts/perf-07-b/PERF07B_DETAILED_IMPLEMENTATION_PLAN.md).
- [R12 original cases](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/crates/quervant-core/src/segment/reader.rs#L8727).
- [Q04 original implementation](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/crates/quervant-core/src/search/unified.rs#L19819).
- [Completed-callback witness](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/crates/quervant-core/src/search/execute.rs#L2552).
- [RF01 original singleton/absent cases](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/crates/quervant-core/tests/pr15g_b_rustfs.rs#L646).
- [CI workflow and pinned image/toolchains](https://github.com/yduchesne/quervant/blob/5a2b79219e441bf7eadb2362601befcc0ea3956b/.github/workflows/ci.yml).

The following appendices are normative supplied implementation material. Do not replace them with a different design.

## Appendix A — Exact four-file source patch

Apply only with the §4 extraction and source checks. The full-index blob identities bind this patch to the reviewed source; the SHA-256 in §1 binds the supplied bytes.

<!-- PERF07B_F1_PATCH_BEGIN -->
```diff
diff --git a/crates/quervant-core/src/search/unified.rs b/crates/quervant-core/src/search/unified.rs
index 8aea459f7d0f0410fc53693092c64708acf1a3f2..d308b98e532199d2155bfd56b1bea38575c29f17 100644
--- a/crates/quervant-core/src/search/unified.rs
+++ b/crates/quervant-core/src/search/unified.rs
@@ -19819,2 +19819 @@ mod c2_tests {
-    /// Open the pristine single-segment corpus and return the real
-    /// `grp/common` postings extent.
+    /// Verify the pristine corpus without sharing the query owner's proof cache.
@@ -19826,0 +19826,15 @@ mod c2_tests {
+        assert_eq!(
+            reader.doc_count(),
+            32,
+            "Q04 pristine physical document count"
+        );
+        assert_eq!(
+            reader
+                .doc_keys()
+                .expect("pristine keys")
+                .iter()
+                .map(|key| key.as_str().to_owned())
+                .collect::<Vec<_>>(),
+            (0..32).map(bounded_key).collect::<Vec<_>>(),
+            "Q04 pristine physical key order"
+        );
@@ -19827,0 +19842,7 @@ mod c2_tests {
+        assert!(
+            reader
+                .field_norms()
+                .and_then(|norms| norms.field(field))
+                .is_some(),
+            "Q04 persisted grp norms keep statistics from priming postings"
+        );
@@ -19832,2 +19853 @@ mod c2_tests {
-            .expect("grp/common")
-            .clone();
+            .expect("grp/common");
@@ -19842 +19862 @@ mod c2_tests {
-        let original_len = body.len();
+        let before = body.clone();
@@ -19851 +19871,111 @@ mod c2_tests {
-        assert_eq!(body.len(), original_len, "payload length unchanged");
+        assert_eq!(body.len(), before.len(), "payload length unchanged");
+        assert_eq!(
+            body.iter()
+                .zip(&before)
+                .filter(|(after, before)| after != before)
+                .count(),
+            1,
+            "Q04 exactly one positional byte changed"
+        );
+    }
+
+    fn q04_postings_counts(
+        positions: u64,
+        hits: u64,
+        finishes: u64,
+        inserts: u64,
+        admissions: u64,
+    ) -> perf07b_observation::Counts {
+        perf07b_observation::Counts {
+            position_varints: positions,
+            position_bytes: positions,
+            cache_hits: hits,
+            fully_validated_finishes: finishes,
+            inserted_keys: inserts,
+            cache_admissions: admissions,
+            cache_refusals: 0,
+            cache_evictions: 0,
+        }
+    }
+
+    fn q04_assert_query_witness(
+        expected: perf07b_observation::Counts,
+        entered: bool,
+        expected_callbacks: usize,
+        label: &str,
+    ) {
+        let postings = perf07b_observation::counts();
+        let strict = c2_observation::strict_routes();
+        let legacy = c2_observation::legacy_routes();
+        let evaluators = physical::strict_evaluator_calls();
+        let callbacks = physical::callbacks();
+        assert_eq!(postings, expected, "{label}: exact postings observations");
+        assert_eq!(strict, usize::from(entered), "{label}: strict route");
+        assert_eq!(legacy, 0, "{label}: no legacy route");
+        assert_eq!(
+            evaluators,
+            usize::from(entered),
+            "{label}: the callback-observed evaluator is selected"
+        );
+        assert_eq!(
+            callbacks, expected_callbacks,
+            "{label}: completed candidate callbacks"
+        );
+        eprintln!(
+            "PERF07B F2 Q04 {label} strict={strict} evaluators={evaluators} \
+             callbacks={callbacks} observations={postings:?}"
+        );
+    }
+
+    /// Independent Full cursor: 29 good records, then the prescribed late fault.
+    fn q04_assert_full_position_fault(pristine: &[u8], offset: u64, length: u64) {
+        let mut copied = CopiedSegment::parse(pristine);
+        q04_corrupt_position_length(&mut copied, offset, length);
+        let reader = crate::segment::SegmentReader::open(
+            copied.rebuild(),
+            crate::segment::SegmentLimits::default(),
+        )
+        .expect("Q04 unmetered full probe opens the rechecksummed container");
+        let field = reader.schema().field_id("grp").expect("grp field");
+        let entry = reader
+            .dictionary()
+            .expect("dictionary")
+            .lookup(field, "common")
+            .expect("grp/common");
+        assert_eq!(
+            (entry.postings_offset, entry.postings_length, entry.doc_freq),
+            (offset, length, 30),
+            "Q04 full probe preserves the term extent and count"
+        );
+        perf07b_observation::reset();
+        let mut cursor = reader.postings_for_entry(entry).expect("full probe cursor");
+        for expected_doc in 0..29u64 {
+            let posting = cursor
+                .next()
+                .expect("Q04 probe prefix is valid")
+                .expect("Q04 probe prefix record");
+            assert_eq!(
+                posting.doc_id, expected_doc,
+                "Q04 full probe literal prefix"
+            );
+            assert_eq!(posting.freq, 1, "Q04 full probe frequency");
+            assert_eq!(posting.occurrences.len(), 1, "Q04 full probe full detail");
+        }
+        match cursor
+            .next()
+            .expect_err("Q04 doc 29 has zero position length")
+        {
+            SegmentError::Corrupt { context, detail } => {
+                assert_eq!(context, "postings");
+                assert_eq!(detail, "zero position length");
+            }
+            other => panic!("Q04 full probe expected the positional fault, got {other:?}"),
+        }
+        let observed = perf07b_observation::counts();
+        assert_eq!(observed, q04_postings_counts(147, 0, 0, 0, 0));
+        eprintln!(
+            "PERF07B F2 Q04 independent_full_probe accepted=29 fault_doc=29 \
+             observations={observed:?}"
+        );
+        // The cursor is dropped here immediately after the error. This owner was
+        // created by unmetered SegmentReader::open and never enters a snapshot.
@@ -19893 +20023 @@ mod c2_tests {
-    // Q04 — positional corruption and error precedence are unchanged by reuse.
+    // Q04 — positional corruption, cache transitions and callback boundaries.
@@ -19900 +20030,14 @@ mod c2_tests {
-        let pristine = fixture.snapshot.segments()[0].bytes().to_vec();
+        let pristine = {
+            let guard = fixture
+                .snapshot
+                .open_segment_reader(0)
+                .expect("pristine guard");
+            let reader = guard.reader();
+            let live = fixture
+                .snapshot
+                .effective_live_docs(0, reader)
+                .expect("pristine effective-live mask");
+            assert_eq!(live.len(), 32, "Q04 effective-live mask length");
+            assert!(live.iter().all(|flag| *flag), "Q04 all 32 docs are live");
+            reader.bytes().to_vec()
+        };
@@ -19903,0 +20047 @@ mod c2_tests {
+        q04_assert_full_position_fault(&pristine, offset, length);
@@ -19905 +20049 @@ mod c2_tests {
-        let mut searches = 0usize;
+        let mut primaries = 0usize;
@@ -19908 +20052 @@ mod c2_tests {
-        // Healthy control before the matrix.
+        // Positive callback witness: the same normal route completes 30 callbacks.
@@ -19910,0 +20055,2 @@ mod c2_tests {
+        reset_witnesses();
+        perf07b_observation::reset();
@@ -19911,0 +20058,6 @@ mod c2_tests {
+        q04_assert_query_witness(
+            q04_postings_counts(150, 0, 1, 1, 1),
+            true,
+            30,
+            "healthy/first",
+        );
@@ -19913 +20065,9 @@ mod c2_tests {
-        searches += 1;
+        assert_eq!(
+            keys(&healthy_control),
+            vec![bounded_key(0), bounded_key(1), bounded_key(2)]
+        );
+        assert!(
+            healthy_control.next_cursor.is_some(),
+            "healthy control has next page"
+        );
+        controls += 1;
@@ -19921 +20081,2 @@ mod c2_tests {
-            reads: [u64; 3],
+            counts: [perf07b_observation::Counts; 3],
+            entered: bool,
@@ -19931 +20092,2 @@ mod c2_tests {
-                reads: [147, 147, 147],
+                counts: [q04_postings_counts(147, 0, 0, 0, 0); 3],
+                entered: true,
@@ -19939 +20101,2 @@ mod c2_tests {
-                reads: [147, 147, 147],
+                counts: [q04_postings_counts(147, 0, 0, 0, 0); 3],
+                entered: true,
@@ -19947 +20110,2 @@ mod c2_tests {
-                reads: [0, 0, 0],
+                counts: [q04_postings_counts(0, 0, 0, 0, 0); 3],
+                entered: false,
@@ -19955 +20119,6 @@ mod c2_tests {
-                reads: [150, 0, 150],
+                counts: [
+                    q04_postings_counts(150, 0, 1, 1, 1),
+                    q04_postings_counts(0, 1, 0, 0, 0),
+                    q04_postings_counts(150, 0, 1, 0, 0),
+                ],
+                entered: true,
@@ -19963 +20132,2 @@ mod c2_tests {
-                reads: [30, 30, 30],
+                counts: [q04_postings_counts(30, 0, 0, 0, 0); 3],
+                entered: true,
@@ -19985 +20155,2 @@ mod c2_tests {
-            let run = |force: bool| -> (SearchResult<UnifiedResponse>, u64) {
+            let run = |attempt: usize, force: bool, attempt_label: &str| {
+                reset_witnesses();
@@ -19986,0 +20158 @@ mod c2_tests {
+                let forcing = force.then(perf07b_observation::ForceValidationGuard::arm);
@@ -19991,15 +20163,3 @@ mod c2_tests {
-                    if force {
-                        let _guard = crate::segment::postings::perf07b_observation::ForceValidationGuard::arm(
-                        );
-                        UnifiedSearcher::new(&snapshot, &fixture.schema, &fixture.registry, limits)
-                            .with_topk_duplicate_config(TopKDuplicateConfig::default())
-                            .search(&request, &Budgets::new(), &NeverCancel)
-                    } else {
-                        UnifiedSearcher::new(&snapshot, &fixture.schema, &fixture.registry, limits)
-                            .with_topk_duplicate_config(TopKDuplicateConfig::default())
-                            .search(&request, &Budgets::new(), &NeverCancel)
-                    }
-                } else if force {
-                    let _guard =
-                        crate::segment::postings::perf07b_observation::ForceValidationGuard::arm();
-                    c2_f1_run_snapshot(&fixture, &snapshot, &request)
+                    UnifiedSearcher::new(&snapshot, &fixture.schema, &fixture.registry, limits)
+                        .with_topk_duplicate_config(TopKDuplicateConfig::default())
+                        .search(&request, &Budgets::new(), &NeverCancel)
@@ -20009 +20169,4 @@ mod c2_tests {
-                (result, perf07b_observation::counts().position_varints)
+                drop(forcing);
+                let label = format!("{}/{attempt_label}", row.label);
+                q04_assert_query_witness(row.counts[attempt], row.entered, 0, &label);
+                q04_expected_error(result, &row.expect, &label);
@@ -20012,26 +20175,8 @@ mod c2_tests {
-            let (first, first_reads) = run(false);
-            q04_expected_error(first, &row.expect, &format!("{}/first", row.label));
-            assert_eq!(
-                first_reads, row.reads[0],
-                "{}/first: positional reads",
-                row.label
-            );
-            searches += 1;
-
-            let (repeat, repeat_reads) = run(false);
-            q04_expected_error(repeat, &row.expect, &format!("{}/repeat", row.label));
-            assert_eq!(
-                repeat_reads, row.reads[1],
-                "{}/repeat: positional reads",
-                row.label
-            );
-            searches += 1;
-
-            let (forced, forced_reads) = run(true);
-            q04_expected_error(forced, &row.expect, &format!("{}/forced", row.label));
-            assert_eq!(
-                forced_reads, row.reads[2],
-                "{}/forced: positional reads",
-                row.label
-            );
-            searches += 1;
+            for (attempt, force, label) in [
+                (0, false, "first"),
+                (1, false, "repeat"),
+                (2, true, "forced"),
+            ] {
+                run(attempt, force, label);
+                primaries += 1;
+            }
@@ -20039 +20184 @@ mod c2_tests {
-            // Absent-group control on this mutated snapshot.
+            // Five existing absent-query controls, still on their mutated owners.
@@ -20040,0 +20186 @@ mod c2_tests {
+            reset_witnesses();
@@ -20042,0 +20189,6 @@ mod c2_tests {
+            assert_eq!(
+                perf07b_observation::counts(),
+                perf07b_observation::Counts::default(),
+                "{}/absent: no positional or proof-cache activity",
+                row.label
+            );
@@ -20052,2 +20204,2 @@ mod c2_tests {
-                        perf07b_observation::counts().position_varints == 0,
-                        "{}/absent: no postings access",
+                        absent.next_cursor.is_none(),
+                        "{}/absent: no cursor",
@@ -20061,2 +20213,3 @@ mod c2_tests {
-        // Healthy control after the matrix, on the same healthy snapshot so the
-        // complete cursor identity is comparable (distinct snapshots differ).
+        // The existing healthy repeat is also a positive certified-path witness.
+        reset_witnesses();
+        perf07b_observation::reset();
@@ -20063,0 +20217,6 @@ mod c2_tests {
+        q04_assert_query_witness(
+            q04_postings_counts(0, 1, 0, 0, 0),
+            true,
+            30,
+            "healthy/repeat",
+        );
@@ -20065 +20223,0 @@ mod c2_tests {
-        searches += 1;
@@ -20068,7 +20226,7 @@ mod c2_tests {
-        assert_eq!(
-            searches, 17,
-            "Q04 fifteen primaries plus two healthy controls"
-        );
-        assert_eq!(
-            controls, 6,
-            "Q04 five absent controls plus one healthy control"
+        assert_eq!(primaries, 15, "Q04 five rows times three primary searches");
+        assert_eq!(controls, 7, "Q04 five absent plus two healthy controls");
+        let searches = primaries + controls;
+        assert_eq!(searches, 22, "Q04 unchanged search count");
+        eprintln!(
+            "PERF07B F2 Q04 primaries={primaries} controls={controls} \
+             searches={searches} independent_full_probes=1"
@@ -20076 +20233,0 @@ mod c2_tests {
-        eprintln!("PERF07B Q04 primaries=15 controls={controls} searches=22");
@@ -20077,0 +20235 @@ mod c2_tests {
+
diff --git a/crates/quervant-core/src/segment/postings.rs b/crates/quervant-core/src/segment/postings.rs
index f4d3a72163fbf26c15d8edc865d957faa2d220d6..bd35c75a2e20821cb46a7070a9c0475f64457719 100644
--- a/crates/quervant-core/src/segment/postings.rs
+++ b/crates/quervant-core/src/segment/postings.rs
@@ -107,2 +107,3 @@ pub struct Posting {
-/// Produced by [`DocFreqPostingsReader`], which validates every positional field
-/// of the posting but never materializes the occurrence vector.
+/// Produced by [`DocFreqPostingsReader`] without materializing occurrences.
+/// Positional fields are validated by the ordinary traversal or by a retained
+/// completed validation of the same immutable extent in the same verified owner.
@@ -1523 +1524 @@ impl<'a> PostingsReader<'a> {
-    /// The single validated decoder shared by the full and doc/freq-only readers.
+    /// The single decoder shared by full and document/frequency readers.
@@ -1525,3 +1526,5 @@ impl<'a> PostingsReader<'a> {
-    /// `detail` only selects whether positional occurrences are materialized into a
-    /// vector; every positional field is parsed and validated in both modes, so a
-    /// malformed posting is rejected identically either way.
+    /// Full detail materializes occurrences; ordinary document/frequency detail
+    /// validates them without materialization. Certified document/frequency
+    /// detail reuses a completed owner-bound validation of the same immutable
+    /// extent, omitting positional decoding and its position-cursor checks.
+    /// Document/frequency validation and applicable limits remain unchanged.
@@ -1887 +1890 @@ impl DocFreqPostingsReader<'_> {
-    /// Return the next `(doc_id, freq)` pair, discarding positional occurrences.
+    /// Return the next `(doc_id, freq)` pair without materializing occurrences.
@@ -1889,2 +1892,4 @@ impl DocFreqPostingsReader<'_> {
-    /// All positional bytes are still parsed and validated before the record is
-    /// returned.
+    /// Ordinary traversal parses and validates all positional fields before
+    /// returning the record. An eligible owner-bound cursor may instead reuse a
+    /// completed validation of the same immutable extent and omit positional
+    /// payload reads. Document/frequency checks and applicable limits are unchanged.
diff --git a/crates/quervant-core/src/segment/reader.rs b/crates/quervant-core/src/segment/reader.rs
index abf4f520760c218de243058ea9583ea8b6183ff9..ebcc66595c26a2286cec332fb04dec2b71ca4f1a 100644
--- a/crates/quervant-core/src/segment/reader.rs
+++ b/crates/quervant-core/src/segment/reader.rs
@@ -8743,2 +8743 @@ mod perf07b_tests {
-            let mut finished = None;
-            state.postings_validation.hold_lock(|| {
+            let (handle, received) = state.postings_validation.hold_lock(|| {
@@ -8753,12 +8752,10 @@ mod perf07b_tests {
-                match received {
-                    Ok(value) => {
-                        handle.join().expect("worker");
-                        finished = Some(value);
-                    }
-                    Err(error) => {
-                        handle.join().expect("worker");
-                        panic!(
-                            "R12 case 1: worker did not finish while the lock was held: {error}"
-                        );
-                    }
-                }
+                (handle, received)
+            });
+            // The cache lock is released before joining or reporting a failure.
+            if let Err(payload) = handle.join() {
+                std::panic::resume_unwind(payload);
+            }
+            let (got, counts) = received.unwrap_or_else(|error| {
+                panic!(
+                    "PERF07B R12 case 1: worker did not finish while the cache lock was held: {error:?}"
+                )
@@ -8766 +8762,0 @@ mod perf07b_tests {
-            let (got, counts) = finished.expect("worker result");
@@ -8800,2 +8796 @@ mod perf07b_tests {
-            let mut finished = None;
-            state.postings_validation.hold_lock(|| {
+            let (handle, received) = state.postings_validation.hold_lock(|| {
@@ -8809,10 +8804,11 @@ mod perf07b_tests {
-                match rx.recv_timeout(Duration::from_secs(5)) {
-                    Ok(value) => {
-                        handle.join().expect("worker");
-                        finished = Some(value);
-                    }
-                    Err(error) => {
-                        handle.join().expect("worker");
-                        panic!("R12 case 2: worker did not finish: {error}");
-                    }
-                }
+                let received = rx.recv_timeout(Duration::from_secs(5));
+                (handle, received)
+            });
+            // The cache lock is released before joining or reporting a failure.
+            if let Err(payload) = handle.join() {
+                std::panic::resume_unwind(payload);
+            }
+            let (got, counts) = received.unwrap_or_else(|error| {
+                panic!(
+                    "PERF07B R12 case 2: worker did not finish while the cache lock was held: {error:?}"
+                )
@@ -8820 +8815,0 @@ mod perf07b_tests {
-            let (got, counts) = finished.expect("worker result");
diff --git a/crates/quervant-core/tests/pr15g_b_rustfs.rs b/crates/quervant-core/tests/pr15g_b_rustfs.rs
index 0aca8ccad19d9797a48d6572008d00b320cf6f29..409299fc000713c4f953d45669b4e9f885394cb5 100644
--- a/crates/quervant-core/tests/pr15g_b_rustfs.rs
+++ b/crates/quervant-core/tests/pr15g_b_rustfs.rs
@@ -663,0 +664,28 @@ fn perf07b_rf01_real_rustfs_lexical_cold_and_warm() {
+        assert_eq!(
+            singleton.generation,
+            snapshot.generation(),
+            "singleton: generation"
+        );
+        assert_eq!(
+            singleton.view_ordinal,
+            snapshot.view_ordinal(),
+            "singleton: view ordinal"
+        );
+        assert!(singleton.aggregation.is_none(), "singleton: no aggregation");
+        assert_eq!(
+            singleton.hits[0].fields,
+            vec![
+                (
+                    "title".to_owned(),
+                    FieldValues::Single(FieldValue::Text(
+                        "alpha alpha alpha alpha gamma gamma".to_owned()
+                    ))
+                ),
+                ("n".to_owned(), FieldValues::Single(FieldValue::I64(7))),
+                (
+                    "tag".to_owned(),
+                    FieldValues::Single(FieldValue::Keyword("t7".to_owned()))
+                ),
+            ],
+            "singleton: complete literal projection"
+        );
@@ -679,0 +708,11 @@ fn perf07b_rf01_real_rustfs_lexical_cold_and_warm() {
+        assert_eq!(
+            absent.generation,
+            snapshot.generation(),
+            "absent: generation"
+        );
+        assert_eq!(
+            absent.view_ordinal,
+            snapshot.view_ordinal(),
+            "absent: view ordinal"
+        );
+        assert!(absent.aggregation.is_none(), "absent: no aggregation");
```
<!-- PERF07B_F1_PATCH_END -->

## Appendix B — Disposable R12 blocking-control injector

Extract this helper verbatim. Invoke it only on the task-owned control worktrees in §5.1. It refuses the implementation checkout and prior injections.

<!-- PERF07B_F1_INJECT_BEGIN -->
```python
#!/usr/bin/env python3
"""Inject one test-only lock regression into a disposable source copy.

Never invoke against the implementation checkout. The parent plan owns source
copy/worktree creation and its exact source identity, compile command, and cleanup.
"""

import argparse
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repository", required=True, type=Path)
    parser.add_argument("--implementation-repository", required=True, type=Path)
    parser.add_argument("--case", required=True, type=int, choices=(1, 2))
    args = parser.parse_args()
    repository = args.repository.resolve(strict=True)
    implementation = args.implementation_repository.resolve(strict=True)
    if repository == implementation:
        raise SystemExit("REFUSED: control must use a disposable source copy")
    path = repository / "crates/quervant-core/src/segment/reader.rs"
    text = path.read_text()
    start_marker = "    fn perf07b_r12_contention_poison_and_unwind_release() {"
    end_marker = "    /// The four §8.3 tiny fixtures with their fixed byte guards."
    if text.count(start_marker) != 1 or text.count(end_marker) != 1:
        raise SystemExit("STOP: R12 source anchors are not unique")
    start = text.index(start_marker)
    end = text.index(end_marker, start)
    body = text[start:end]
    if "F1 SCRATCH CONTROL" in body:
        raise SystemExit("REFUSED: control source already contains an injected fault")
    case_marker = (
        "        // Case 1: Empty held while a worker converts and drains."
        if args.case == 1
        else "        // Case 2: Ready held while a worker drains."
    )
    next_marker = (
        "        // Case 2: Ready held while a worker drains."
        if args.case == 1
        else "        // Case 3: poison a ready cache."
    )
    if body.count(case_marker) != 1 or body.count(next_marker) != 1:
        raise SystemExit("STOP: R12 contention-case anchors are not unique")
    case_start = body.index(case_marker)
    case_end = body.index(next_marker, case_start)
    case = body[case_start:case_end]
    variable = "reader" if args.case == 1 else "worker_reader"
    anchor = f"                    let got = drain_doc_freq(&{variable});"
    if case.count(anchor) != 1:
        raise SystemExit("STOP: worker drain anchor is not unique")
    injection = (
        f"                    // F1 SCRATCH CONTROL {args.case}: intentional blocking lock.\n"
        f"                    {variable}.shared.postings_validation.hold_lock(|| ());\n"
    )
    replacement = case.replace(anchor, injection + anchor, 1)
    mutated_body = body[:case_start] + replacement + body[case_end:]
    path.write_text(text[:start] + mutated_body + text[end:])
    print(f"Injected only R12 case {args.case} test-only blocking control into {path}")


if __name__ == "__main__":
    main()
```
<!-- PERF07B_F1_INJECT_END -->

## Appendix C — Bounded compiled-control runner

Extract this helper verbatim. Compilation must already have succeeded. Wrapper success means the prescribed test failure was observed, not that the injected Rust test passed.

<!-- PERF07B_F1_RUN_BEGIN -->
```python
#!/usr/bin/env python3
"""Run an already-compiled disposable R12 control with an outer timeout."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess


TEST = "segment::reader::perf07b_tests::perf07b_r12_contention_poison_and_unwind_release"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--build-json", required=True, type=Path)
    parser.add_argument("--log", required=True, type=Path)
    parser.add_argument("--case", required=True, type=int, choices=(1, 2))
    args = parser.parse_args()
    timeout = shutil.which("timeout")
    if timeout is None:
        raise SystemExit("BLOCKED: external timeout executable is unavailable")
    executables = set()
    for line in args.build_json.read_text().splitlines():
        item = json.loads(line)
        if (
            item.get("reason") == "compiler-artifact"
            and item.get("target", {}).get("name") == "quervant_core"
            and item.get("target", {}).get("kind") == ["lib"]
            and item.get("profile", {}).get("test") is True
            and item.get("executable")
        ):
            executables.add(item["executable"])
    if len(executables) != 1:
        raise SystemExit(f"STOP: expected exactly one lib-test binary; got {executables}")
    executable = executables.pop()
    argv = [
        timeout,
        "--signal=TERM",
        "--kill-after=5s",
        "30s",
        executable,
        TEST,
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ]
    with args.log.open("xb") as output:
        outcome = subprocess.run(argv, stdout=output, stderr=subprocess.STDOUT, check=False)
    raw = args.log.read_text(errors="replace")
    marker = (
        f"PERF07B R12 case {args.case}: worker did not finish while "
        "the cache lock was held: Timeout"
    )
    receipt = {
        "case": args.case,
        "argv": argv,
        "returncode": outcome.returncode,
        "exact_timeout_failure_present": marker in raw,
        "one_test_selected": "running 1 test" in raw,
        "one_expected_failure": "test result: FAILED. 0 passed; 1 failed;" in raw,
    }
    print(json.dumps(receipt, indent=2))
    if outcome.returncode != 101 or not all(
        receipt[key]
        for key in (
            "exact_timeout_failure_present",
            "one_test_selected",
            "one_expected_failure",
        )
    ):
        raise SystemExit("STOP: expected bounded R12 assertion failure was not observed")


if __name__ == "__main__":
    main()
```
<!-- PERF07B_F1_RUN_END -->
