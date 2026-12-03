# PERF-07-G — Reviewer-fix local verification and closeout

**Execution contract for the coding agent. Design is fixed; implementation corrections are already supplied.**

Authoring date: 2026-12-03. Repository: `yduchesne/quervant`. Branch: `dev/perf-07-g`. Existing PR: [#142](https://github.com/yduchesne/quervant/pull/142).

This continuation follows [the authoring guide](../../DETAILED_PR_PLAN_AUTHORING_GUIDE.md), [AGENTS.md](../../../AGENTS.md), the applicable [testing policy](../../TESTING.md), and the approved [original G plan](plan.md). It supplies the task-specific decisions required by the guide. The coding agent must not invent design decisions.

The reviewer has implemented R01–R07. Your job is to verify the amended source locally, make only the narrow repairs explicitly authorized below, publish truthful evidence, and complete local closeout. Do not reimplement G, repeat the full source review, or turn these test corrections into another optimization.

## 0. Authorization, uninterrupted execution, and scheduling

**Continuous execution authorization:** Execute this approved plan through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, a completed inventory row, a passing focused gate, a permitted AUTO-RESOLVE decision, a satisfied readiness predicate, a successful terminal gate, and an evidence/documentation checkpoint. Each successful checkpoint means **record and continue**. There is no approval pause between phases.

**Assume an unlimited task budget and no time limit.** Do not stop because of estimated effort, elapsed time, a long test body, token use, a self-imposed deadline, or the number of remaining gates. Do not omit mandatory work, ask for more budget, or relabel unfinished work as an external blocker. A real platform-enforced session boundary requires a durable progress record with exact source identity, completed and remaining rows, actual receipts, active command/session identity, and the next command; resume from it. It does not waive acceptance.

This governs your willingness and time to finish. Preserve Quervant resource limits, exact refusal boundaries, the five-second contention channel waits, command exit semantics, the 85% coverage floor, and actual infrastructure constraints.

Apply the decision matrix before stopping. An unlisted condition authorizes no improvisation: stop the affected work, preserve evidence, and continue only independent work whose safety and correctness do not depend on that condition. Ask the human reviewer/user for the smallest missing decision. A missing prescribed assertion or a mechanically repairable compiler diagnostic within the rules below is ordinary work, not a reason to hand the task back.

### Execution boundaries

1. Pull the published branch before starting. Preserve unrelated user work.
2. Complete source inventory, formatting preparation, focused acceptance, and focused lint checks before terminal QA.
3. Run the applicable terminal Rust matrix once on a ready, immutable candidate. Repeat a gate only for a concrete failure or invalidating change identified here.
4. Successful focused G/B/F/filesystem receipts on that same immutable candidate remain acceptance evidence; do not rerun them simply to change their labels.
5. Documentation, manifest-index, receipt-link, or status corrections alone require source-equivalence and artifact checks. They do not restart code, coverage, benchmark-build, script, or service verification.
6. Do not run local RustFS/S3, `--ignored`, performance, or F T04–T06 campaigns. Do not start a container.
7. Do not poll or wait for hosted CI, change workflows or branch protection, merge, or release. A normal push may trigger existing CI; leave its result unobserved.
8. Commit and push authorized corrections/evidence to the existing branch without force-push. Update the existing PR description; do not open another PR or send review comments/messages to other people.

## 1. Immutable inputs and current repository facts

### 1.1 Identities

| Name | Exact identity | Meaning |
|---|---|---|
| `BASE_G` | `3f0fa2d6d330e2091c64d7463a9fc2251281e8aa` | Fresh main inspected; merged PERF-07-F predecessor |
| `HISTORICAL_TESTED_G` | `a5a58deadc03b09e9965b6627bbcc389101b85cd` | Original 24-gate passing command campaign; missing assertions were subsequently found |
| Historical tested tree | `287e5f20d99a75aaf1c732a93361cab7f0f1f64b` | Tree belonging to those historical receipts |
| `REVIEWED_G` | `fe08dd0548d2323670360aeb1f03802858a49a29` | Published head reviewed before this amendment |
| `FIX_SOURCE` | `3160f9954e7445d22336cf8cfc5cd43800ffc573` | Reviewer-supplied test changes; no new executable-verification claim |
| Fix source tree | `f6a153f6d52e1a2ccc3c3641356c3475f6d68fb8` | Exact tree containing the three amended Rust test files |
| `START_G_FIX` | Resolve fetched `origin/dev/perf-07-g` | Published documentation/plan descendant of FIX_SOURCE |
| `CANDIDATE_G_FIX` | Resolve after any permitted format/compile repair is committed | Immutable input for focused verification |
| `TESTED_G_FIX` | Same commit as the candidate whose readiness predicate passed | Immutable input for terminal acceptance |
| `FINAL_G_FIX` | Final evidence/documentation head | Must be mapped explicitly to TESTED_G_FIX |

Use full commits and full trees in receipts. FIX_SOURCE is **implemented, not tested**. Do not call it TESTED merely because the reviewer committed it.

### 1.2 Relevant repository facts

- The workspace contains `quervant-core`, `quervant-objectstore`, and `quervant-distributed`. Edition is 2024, MSRV is 1.85, and inspected CI explicitly selects 1.98.1 for its current Rust job. Use the pinned commands below.
- The new physical seek implementation is in `crates/quervant-core/src/segment/postings.rs`. This amendment does not change that file.
- Six G seek bodies are in `crates/quervant-core/src/segment/postings/perf07g_tests.rs`. C01/C02 are in `search/execute.rs::perf07g_tests`; Q01/I01 in `search/unified.rs::perf07g_tests`.
- `search/perf07g_support.rs` supplies the fixed sparse corpus and real writer fixtures. It is unchanged.
- Production code in execute.rs/unified.rs precedes the appended G `#[cfg(test)]` modules. Those prefixes remain byte-identical to REVIEWED_G.
- Reuse the existing B proof cache, `PostingsValidationSnapshot`, fault guards, and metadata accounting. No public inspection API or production hook is needed.
- Observations are thread-local. The contention worker owns its reader and keeps the borrowing cursor within that worker. Only owned results/counters cross channels.
- Reuse `docs/pr-artifacts/perf-07-g/run-local.sh` unchanged, invoked with Bash. Executable permission is unnecessary.

### 1.3 Evidence classification

| Work | Starting classification | Treatment |
|---|---|---|
| G production implementation | Implemented; historical acceptance exists | Preserve design; exercise current acceptance/regressions |
| R01–R06 amended tests | DONE, NOT VERIFIED | Format, compile, execute, lint; do not redesign |
| R07 artifact corrections | Implemented; reviewer static/hash/link checks performed | Independently verify artifacts and final provenance |
| Historical 24 terminal command results | Retained results at HISTORICAL_TESTED_G | Preserve identity; never relabel as amended-test results |
| Claimed old pre-terminal G focused/diagnostic runs | UNVERIFIED; receipts absent | Keep limitation, or add genuine original receipts if they exist |
| Current focused/terminal execution | NOT RUN by reviewer | Produce actual local receipts |
| Hosted CI | Unobserved | Keep unobserved |

Cargo, rustc, and rustfmt were unavailable in the reviewer environment. The supplied source-scope record is static inspection, not formatting, compilation, runtime, or coverage evidence.

## 2. Completed fixes to preserve

See [reviewer-fixes.md](reviewer-fixes.md) and [correction-checklist.tsv](correction-checklist.tsv).

| ID | Supplied implementation | Required acceptance |
|---|---|---|
| R01 | C02 immediate complete same-owner recovery after each of six refusals; old final two-row recovery loop removed | Six recoveries; marker `arms=18 recovery=6` |
| R02 | S04 actual Unavailable snapshots plus same-owner sequential advance after capacity/table faults | Every prescribed refusal history tests new advance |
| R03 | S04 retains one cursor through two channel phases | Ordinary mode after lock release;129 then128 decoded rows |
| R04 | S04 full-pair/cache assertions; S06 healthy/poll/retry witnesses | Exact constants and observation boundaries |
| R05 | Explicit Q01/I01 mutation reasons; entire warm-G1 pair asserted | Real path and literal outcomes pass |
| R06 | `SeekAdmission` groups unchanged booleans; lint suppression removed | S03 passes; both toolchains/features lint clean |
| R07 | Correct manifest base/counts/history/coverage labels/current status | Reproducible artifacts and truthful closure |

All ten registered G bodies remain. Do not add a body just to print another completion marker.

## 3. Scope, protected inputs, and reuse

### 3.1 Permitted executable repair locations

Only these portions may change under section11:

1. `crates/quervant-core/src/segment/postings/perf07g_tests.rs`.
2. The appended G `#[cfg(test)] mod perf07g_tests` in `crates/quervant-core/src/search/execute.rs`.
3. The appended G `#[cfg(test)] mod perf07g_tests` in `crates/quervant-core/src/search/unified.rs`.

Preserve section4's literals. A compiler/test failure does not expand this allowlist.

### 3.2 Permitted documentation/evidence

Update only G status paragraphs in `docs/ARCHITECTURE.md`, `docs/TESTING.md`, and `docs/PERF_OPTIMIZATION_ROADMAP.md` after acceptance. Preserve unrelated prose, including unrelated existing formatting/conflict-marker-like text.

Within `docs/pr-artifacts/perf-07-g/`, update README, correction-checklist, reviewer-fixes, and current status/amendment portions of the implementation record and decisions. Add:

- `review-fix-verification.md`: actual final report.
- `review-fix-commands.tsv`: new commands and explicit reused-gate rows.
- `review-fix-decisions.md`: only decisions actually exercised.
- `evidence/review-fix-<TESTED_SHORT>.tar.gz` and `review-fix-<TESTED_SHORT>-members.sha256`.
- `evidence/tool-versions-review-fix-<TESTED_SHORT>.txt` and refreshed outer `SHA256SUMS`.
- A small source-qualified final-delta receipt under `evidence/` if needed outside the campaign archive.

Substitute the actual first 12 hexadecimal characters of TESTED_G_FIX in these fixed filename patterns. Do not replace the historical archive.

### 3.3 Protected inputs

Preserve production source/APIs, `segment/postings.rs`, G fixture encoding/support, cache policy/code, writers, codecs, manifests, Directory/ObjectStore, query routing, and budgets. Preserve Cargo manifests/lockfile, features, dependencies, CI, benchmark code/scripts/examples, original `plan.md`, this verification contract, and receipt-runner behavior.

No `unsafe`, dependency, public API, new cache/decoder, mock search algorithm, ignored/skipped test, assertion downgrade, lint suppression, or lower coverage threshold. No query-level seek/count shortcut. PERF-07-H owns query integration; PERF-07-I owns timing.

### 3.4 Ownership and visibility

Immutable owner, physical postings, and effective live mask remain distinct. Refusal recovery reuses the same owner and prepared mask; request budget/meter are fresh. Contention retains one cursor and owning worker reader across both phases. I01 retains actual G1 while reopening G2 and comparing persisted originals. A rebuilt fixture cannot replace same-owner recovery; a new cursor cannot replace post-contention continuation.

## 4. Fixed correctness contract and oracles

These constants derive from the approved inputs. Never compute expected output from the candidate implementation to make assertions pass.

### 4.1 R01 — six immediate C02 recoveries

The sparse fixture has 771 physical documents, 257 physical postings, 513 frequencies, and seven literal deletions. Every refusal is followed immediately by `assert_same_owner_recovery` with the same reader/live slice. `run_arm` supplies fresh generous limits/accounting and zero-consumed meters.

| Failure class | All-live refusal | Masked refusal |
|---|---|---|
| Scanned | `ResourceLimit { limit:512, requested:513 }` | Same, despite the dead final posting |
| Total work | `{ limit:1540, requested:1541 }` | `{ limit:1533, requested:1534 }` |
| Candidate bytes | `{ limit:4111, requested:4112 }` | `{ limit:4031, requested:4032 }` |

Preserve exact-at cases, typed errors, reached physical row, pending ledger, no partial count, and post-Drop balance assertions. Masked byte refusal is at physical row 255; scanned refusal at row 257.

| Recovery mask | Count | Work | Scanned | Max live prefix | Complete blocks |
|---|---:|---:|---:|---:|---|
| All-live | 257 | 1541 | 513 | 128 | `[(128,128),(128,128),(1,1)]` |
| Masked | 252 | 1534 | 513 | 126 | `[(128,126),(128,126),(1,0)]` |

Each recovery retains all omission/route assertions, zero G seeking, exact ledger release, and actual zero budget balances. Marker: `PERF07G C02 arms=18 recovery=6`. The 18 executions are six exact successes, six refusals, six recoveries. A marker alone does not establish their presence.

**Adversary:** two end-of-test recoveries do not establish the prescribed after-each-failure schedule. Inventory must verify the helper immediately follows each refusal in all three two-mask loops.

### 4.2 R02 — genuine Unavailable owners use ordinary advance

Preserve real ordinary warmup through authoritative EOF and its actual refusal:

| History | Required proof |
|---|---|
| Access capacity0 | Real refusal, sticky Unavailable, zero retained table charge |
| Access capacity C−1 | Same, with C measured through existing table/account |
| TableAllocate fault | Existing real fault guard; reservation released; sticky Unavailable |
| TableFinalize fault | Existing real finalization fault; reservation released; sticky Unavailable |
| Exact C if existing policy genuinely refuses | Actual Unavailable, one refusal, zero table charge, ordinary advance; separate generous positive owner |

Do not force conditional exact-C refusal with an allocator/production hook. When64 is admitted, record Ready as observed and refusal as implemented but not taken. A legitimate refusal is preauthorized, not a stopping condition.

A fresh same-owner cursor freezes as `DocFreq`. Inspect `PostingsValidationSnapshot::Unavailable` through its existing private validation binding before and after advance.

| Measured operation | Exact result |
|---|---|
| `advance_with(769, never_cancel)` | `Some((769,2))` |
| Pairs/doc reads/frequency reads/polls | 257/257/257/257 |
| Seek probes/jumps/skipped rows | 0/0/0 |
| Ordinary position varints and bytes | Both positive |
| Document-only varints/full occurrence allocation/clone observations | Zero |
| Observed frequency sum/actual-skip flag | 513/false |
| Measured B hits/finishes/insertions/admissions/refusals/evictions | All zero |

Measurement starts after conversion and excludes actual warmup/refusal. Preserve separate sticky/no-allocation-retry checks.

Isolated access accounts retain literal zero. Fault-injected cached owners already own candidate metadata: compare against the pre-fault owner charge, require **zero additional proof-table charge**, and require final `budget.used()==0` after all owner handles drop. Do not assert zero total while the owner is alive.

**Adversaries:** next-only tests do not exercise advance; FIFO=None does not distinguish Empty from Unavailable.

### 4.3 R03 — retain one contended cursor across release

Reuse the supplied three channels and owner lock helper. Worker owns reader/cursor, sends phase1, awaits resume, then sends phase2. Parent asserts only after lock release, signaling, and join/cleanup.

| State | Target | Pair | Cumulative docs_read | Additional pairs/doc/freq/polls | Probes/jumps/skips |
|---|---:|---|---:|---|---|
| Parent holds Ready-cache lock; worker conversion misses nonblocking | 385 | (385,3) | 129 | 129/129/129/129 | 0/0/0 |
| Lock released; same cursor resumes | 769 | (769,2) | 257 | 128/128/128/128 | 0/0/0 |

Both phases stay ordinary DocFreq, validate positions, avoid occurrence materialization, and record zero B cache activity. Measure separately after conversion and before each advance.

Preserve `recv_timeout(Duration::from_secs(5))`. On phase1 timeout, exit the lock-holding closure, release lock, send/drop resume sender, then collect/join/report. No assertion while locked; no sleeps; no cursor transfer between threads.

**Adversary:** dropping/opening a fresh cursor after release fails the same-cursor contract. Consuming the last posting before release leaves no useful suffix. The fixed385→769 schedule exposes illegal late upgrade: it would skip127 unread rows instead of decoding128.

### 4.4 R04 — full pairs and cancellation boundaries

S04 uses full pairs: the sparse extent ends at `(769,2)`; the intentionally shifted different extent at `(770,2)`. Keep that distinction.

After genuine FIFO eviction, the captured certified cursor returns the full pair with two probes, one jump, one pair, and zero measured B cache/publication work. No seek-time recertification.

Before cancellation, S06 establishes independent fresh healthy baselines:

| Target | Result | Pairs/doc/freq reads | Polls | Probes | Jumps | Skipped | First finishes |
|---|---|---:|---:|---:|---:|---:|---:|
| 769 | Some((769,2)) | 1 | 1 | 2 | 1 | 256 | 0 |
| 770 | None | 1 | 2 | 2 | 1 | 256 | 1 |
| 767 | Some((769,2)) | 129 | 129 | 2 | 1 | 128 | 0 |

Each uses a fresh certified cursor on a genuinely warmed owner; position/document-only/materialization/B-cache work is zero. A resumed cancelled cursor is not a healthy baseline.

Keep all nine original cancellation arms and unwind arm:

| First operation | Failure witness | Same-cursor retry |
|---|---|---|
| target767/cancel2 | Cancelled;polls2;one pair;current(385,3);docs_read129;probes2;skip128 | (769,2);128 pairs/polls;zero new probes/jumps/skips |
| target767/cancel129 | Cancelled;polls129;128 pairs;current(766,1);docs_read256;probes2/jump1;skip128 | (769,2);one pair/poll;zero new probes/jumps/skips |
| target767/cancel130 | Cancellation never fires;129 pairs/polls;(769,2) | Existing successful result |

Preserve before-first-poll, cached-current, EOF cancellation/resume, no-resurrection, and read-body panic schedules. No cancellation semantic change or added decoder poll.

### 4.5 R05 — public and filesystem boundaries

`commit_g2(index, reason)` remains the real writer/retention helper. Q01 supplies `perf07g-q01`; I01 supplies `perf07g-i01`. No production API change.

Q01 uses MemoryDirectory, real writes/deletes/commits/reopens, actual effective-live preparation, scoped materialized references and restored bounded route. Require standalone257/252, filtered128/126, complete response/generation/view assertions, and zero G seeking for public count requests.

I01 preserves real FsDirectory G1 write/close/reopen, genuine cold EOF certification, warm seeks, actual disk bytes/descriptors, deletion-only G2, close/reopen, exact mask, physical seek to the dead final document, complete held-G1 response equality, held-reader continuation, handle drops and exact root removal.

Warm G1 seek now asserts `Some((769,2))`, two probes/one jump/256 skipped/one pair, then EOF. Gap seek retains129 rows after skip128. Require a passing body and this marker:

```text
PERF07G_I01_PASS physical=771 g1_live=771 g2_live=764 term=257,252 range=128,126 held=257,128 seek_last_rows=1 seek_gap_rows=129 root_removed=true
```

A marker without actual absence is insufficient. Do not replace FsDirectory with MemoryDirectory or use F's filesystem pass as G acceptance.

### 4.6 R06 — helper shape and oracle

`SeekAdmission { expected_jump, probe_eligible }` contains the original two booleans. The seven-argument helper destructures it and retains every original literal and assertion. No lint suppression. S03 remains 576 rows; probe eligibility and actual forward jump must stay independent.

### 4.7 Cross-component/failure impact

| Component | Required preservation | Check |
|---|---|---|
| G seek decoder/API | Production bytes unchanged | S01–S06/source proof |
| B proof cache/account | Real histories; no policy edit | S04/B20 |
| F count/accounting | Production unchanged; stronger recovery | C01/C02/F12 |
| Public CountOnly/retention | Existing real paths | Q01 |
| FsDirectory/immutable G1/effective G2 | Real existing lifecycle/full pair | G I01 and F I01 |
| Full/DocId siblings/families | Semantics unchanged | S03/B/F |
| ObjectStore/RustFS/S3 | No implementation/integration change | No new local service campaign |
| Format/writer/manifest/commit protocols | No input change | Protected scope |
| Timing/cross-engine performance | No claim | Not applicable |

Expected resource refusals are asserted outcomes, not BLOCKED tests. S04 poison/S06 unwind panics are expected only where caught and asserted. Uncaught panic, wrong typed error, timeout, leaked budget, wrong cache state, or missing cleanup is a failure.

## 5. Preflight and safe branch preparation

Use the existing checkout if clean. Otherwise preserve user work and create an isolated worktree from the fetched branch. Do not stash, reset, clean, or delete unrelated work.

Set the source identities and retain actual preflight output:

```sh
BASE_G=3f0fa2d6d330e2091c64d7463a9fc2251281e8aa
HISTORICAL_TESTED_G=a5a58deadc03b09e9965b6627bbcc389101b85cd
REVIEWED_G=fe08dd0548d2323670360aeb1f03802858a49a29
FIX_SOURCE=3160f9954e7445d22336cf8cfc5cd43800ffc573
git fetch origin main dev/perf-07-g
git status --porcelain=v1 --untracked-files=all
git rev-parse origin/main origin/dev/perf-07-g
git merge-base --is-ancestor "$FIX_SOURCE" origin/dev/perf-07-g
```

On the target branch, if local HEAD is an ancestor of fetched remote and the checkout is clean, fast-forward with `git merge --ff-only origin/dev/perf-07-g`. If equal, continue. For isolation use a unique worktree/local branch; later push `HEAD:dev/perf-07-g` normally.

Set `START_G_FIX="$(git rev-parse HEAD)"` after refresh and record its tree. Inspect the complete FIX_SOURCE→START_G_FIX path list: at this handoff it must be documentation/evidence only. Unexpected later executable changes invoke D03, not silent absorption.

Do not rebase onto newer main simply because main advanced. Record fresh main; preserve this PR lineage. A conflicting prerequisite/base needs D03/D18.

### 5.1 Production protection check

Before repairs and after each permitted executable repair:

1. Verify REVIEWED_G→candidate changes only the three allowed Rust test locations and permitted documentation.
2. Compare `segment/postings.rs` and all other production blobs with REVIEWED_G.
3. In execute.rs/unified.rs, compare bytes before the exact marker `#[cfg(test)]\nmod perf07g_tests {` with REVIEWED_G; they must be identical.
4. Confirm every executable hunk in those two files is within the appended G module.
5. Preserve original plan, runner contents, fixture support, Cargo inputs, scripts/examples/benchmark code, and CI.

Use Git blobs and a short Python byte comparison, not commit-message claims. Entire execute.rs/unified.rs hashes change because their tests change; compare the production prefix explicitly.

### 5.2 Tools and external evidence

Confirm Rust1.98.1 and1.85.0, rustfmt/Clippy for both, llvm-tools-preview for1.98.1, cargo-llvm-cov0.9.1, Git, Bash, Python3, tar, sha256sum, and a writable local filesystem. Capture actual versions before focused/terminal work. The historical host was Linux/WSL2 with Bash5.2.21/Python3.12.3. Different non-Rust versions are not automatically blocked but can invalidate QA17 reuse.

D04 permits normal user-local setup if a named prerequisite is absent:

```sh
rustup toolchain install 1.98.1 --component rustfmt --component clippy --component llvm-tools-preview
rustup toolchain install 1.85.0 --component rustfmt --component clippy
cargo +1.98.1 install cargo-llvm-cov --version 0.9.1 --locked
```

Do not reinstall working tools, alter project dependencies, silently substitute toolchains, or use privileged/destructive setup.

Create a task-owned absolute evidence root outside Git:

```sh
G_FIX_EVIDENCE_ROOT="$(mktemp -d /tmp/perf07g-review-fix.XXXXXX)"
G_RUN="$(pwd)/docs/pr-artifacts/perf-07-g/run-local.sh"
```

Retain preflight/source inventory/tool versions in that external root. All campaign drafts, readiness and progress records remain outside the source tree until terminal work ends. The existing runner records exact argv/cwd/time/source/status.

Record relevant environment settings, never a complete environment dump. The runner requires `QUERVANT_PR15I_D3C_STRATEGY` and `QUERVANT_PR15I_D3C_PREFILTER_PROFILE` absent. Unset those two task-experiment overrides locally if present and record that action. Record whether RUSTFLAGS, CARGO_ENCODED_RUSTFLAGS, RUSTDOCFLAGS, RUSTUP_TOOLCHAIN, and CARGO_TARGET_DIR are set. Unexpected compilation overrides invoke D18; do not call a custom build canonical.

## 6. Inventory, formatting preparation, and focused verification

### 6.1 Mandatory implementation inventory

Before terminal QA, inspect actual code against R01–R07 and every section4 row. Check:

- Three C02 refusal/recovery call sites, each in a two-mask loop.
- Four unconditional refusal-seek histories and the conditional exact-C behavior.
- Same worker cursor retained across the two contention phases.
- Three independent healthy baselines before refusal arms.
- Exact cancellation/retry work, full pairs, and cache observations.
- Distinct Q01/I01 reasons and full warm-G1 pair.
- Removed lint allowance and unchanged S03 oracle.
- Ten registered G bodies and unchanged S01/S02/S05/C01 contracts.
- Real fixture/counter/owner reuse and exact cleanup.
- Preserved historical archive and corrected member paths/status claims.

Record implementation presence separately from execution. If an assertion/call was mechanically lost, D07 permits restoring exactly section4 within allowed tests. A different behavior/oracle/fixture or production change requires D18/D23.

### 6.2 Formatting before expensive gates

The reviewer could not run rustfmt. From a clean owned checkout, run `cargo +1.98.1 fmt --all` as preparation; inspect its complete diff and retain formatting only in the allowed test locations. If it touches unrelated files, restore only the formatter-produced changes from the recorded clean pre-format version; do not touch user work. This is D05, not an approval checkpoint.

Commit legitimate formatting/mechanical repairs before the source-qualified runner. If no repair is needed, use the fetched candidate directly. Set:

```sh
CANDIDATE_G_FIX="$(git rev-parse HEAD)"
git rev-parse HEAD 'HEAD^{tree}'
git status --porcelain=v1 --untracked-files=all
export PERF07G_EXPECTED_HEAD="$CANDIDATE_G_FIX"
export PERF07G_EVIDENCE="$G_FIX_EVIDENCE_ROOT/focused-001"
```

The source must be clean. Never attribute tests on dirty files to the prior commit. Use fresh phase/label names after any failed attempt; do not overwrite receipts.

### 6.3 Focused runtime gates

Run each table command after `bash "$G_RUN" <LABEL>`. With `--exact` use the full module-qualified name. An individual body must report exactly 1 passed and 0 failed; zero tests is a failed selector.

| Gate | Exact command after runner and label | Expected |
|---|---|---|
| F-LIST | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --list` | Exactly10 tests, no benchmark |
| F-S03 | `cargo +1.98.1 test -p quervant-core --all-features --lib segment::postings::perf07g_tests::perf07g_s03_family_geometry_and_sibling_fallbacks -- --exact --nocapture --test-threads=1` | 1 pass;rows576 |
| F-S04 | `cargo +1.98.1 test -p quervant-core --all-features --lib segment::postings::perf07g_tests::perf07g_s04_real_proof_histories_and_identity -- --exact --nocapture --test-threads=1` | 1 pass;all amended histories;histories18 |
| F-S06 | `cargo +1.98.1 test -p quervant-core --all-features --lib segment::postings::perf07g_tests::perf07g_s06_cancellation_unwind_and_resume -- --exact --nocapture --test-threads=1` | 1 pass;baselines and arms9/unwind1 |
| F-C02 | `cargo +1.98.1 test -p quervant-core --all-features --lib search::execute::perf07g_tests::perf07g_c02_count_limits_and_same_owner_recovery -- --exact --nocapture --test-threads=1` | 1 pass;arms18/recovery6 |
| F-Q01 | `cargo +1.98.1 test -p quervant-core --all-features --lib search::unified::perf07g_tests::perf07g_q01_filtered_count_fallback -- --exact --nocapture --test-threads=1` | 1 pass;term257,252/range128,126/reference equal |
| F-I01 | `cargo +1.98.1 test -p quervant-core --all-features --lib search::unified::perf07g_tests::perf07g_i01_real_fs_seek_and_visibility_lifecycle -- --exact --nocapture --test-threads=1` | 1 pass;complete G filesystem marker/root removal |
| F-G-SERIAL | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=1` | 10 passes,0 failures |
| F-G-PARALLEL | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=8` | 10 passes,0 failures |
| F-B | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07b_ -- --nocapture --test-threads=8` | 20 passes |
| F-F | `cargo +1.98.1 test -p quervant-core --all-features --lib perf07f_ -- --nocapture --test-threads=8` | 12 passes |
| F-FS | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle -- --exact --nocapture --test-threads=1` | 1 pass;F marker48/1260/32/4/1 and root removal |

Run sequentially. Eight test-harness threads does not authorize concurrent independent Cargo processes sharing the target tree.

The F marker must contain these exact values; retain additional existing fields:

```text
PERF07F_I01_PASS successes=48 hit_checks=1260 token_checks=32 capability_errors=4 stale_errors=1
```

G I01 is a lib test, not an invented integration target. F-FS remains the existing real-filesystem integration target.

### 6.4 Focused toolchain/lint readiness

After amended bodies pass, run all four commands through the same runner:

```sh
bash "$G_RUN" F-LINT-98-D cargo +1.98.1 clippy -p quervant-core --all-targets -- -D warnings
bash "$G_RUN" F-LINT-98-A cargo +1.98.1 clippy -p quervant-core --all-targets --all-features -- -D warnings
bash "$G_RUN" F-LINT-85-D cargo +1.85.0 clippy -p quervant-core --all-targets -- -D warnings
bash "$G_RUN" F-LINT-85-A cargo +1.85.0 clippy -p quervant-core --all-targets --all-features -- -D warnings
```

Catch mechanical compiler/lint repairs before terminal workspace QA. One toolchain's pass does not cover the other.

For an allowed repair, commit it, update candidate/runner identity, preserve failed receipts, and rerun the affected individual body/configuration plus G serial/parallel. Before readiness, every focused receipt must cover the final candidate or have allowed explicit input equivalence. Prefer rerunning these small focused gates over inventing equivalence for executable changes.

## 7. READY_G_FIX — terminal admission predicate

Write `READY_G_FIX.md` in external evidence before the first terminal command. Give one boolean and an actual source/receipt reference for each:

1. R01–R07 and every mandatory assertion/recovery/fixture/cleanup/literal are implemented.
2. Scope checks establish production/protected-input preservation.
3. F-LIST has exactly 10 G bodies.
4. Six amended individual focused bodies passed exact expected results.
5. G serial/eight-thread runs passed all 10 on the final candidate.
6. B20/F12/existing F filesystem passed; G I01 passed with actual root removal.
7. All four focused core lint configurations passed.
8. Every focused failure is retained/classified/repaired within authority; none unresolved.
9. Formatting and repairs are committed; source clean; full candidate SHA/tree fixed.
10. Tools, coverage components, local filesystem, disk and external evidence are ready.
11. Current tool/environment manifest precedes terminal QA; QA17 reuse/run decision explicit.
12. Checklist separates implementation/focused/terminal/disposition; every PASS cites a real receipt.

If any condition is false, continue specified implementation or focused diagnosis. Do not start terminal QA to show progress. A real isolated external blocker permits independent work but never false readiness for a dependent group.

When all are true, set `TESTED_G_FIX="$CANDIDATE_G_FIX"` and proceed without asking permission. Existing focused receipts supply their named acceptance on that same immutable source; do not duplicate them under terminal labels.

## 8. Terminal local QA

Set `PERF07G_EXPECTED_HEAD` to full TESTED_G_FIX and `PERF07G_EVIDENCE` to a new external `terminal-001` directory. Keep source clean; progress stays outside Git.

Changed Rust tests alter compilation/execution inputs. Run applicable Rust QA after readiness. This is the final campaign, not a sweep after each small edit.

Run each command after `bash "$G_RUN" <LABEL>`:

| Gate | Command | Acceptance |
|---|---|---|
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0 |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Exit0 |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0;no suppression |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0 |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Exit0 |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Exit0 |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | Zero failures;actual per-binary/aggregate counts |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Zero failures;actual counts |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Zero failures;actual counts |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Zero failures;actual counts |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Zero test failures;workspace Lines≥85% |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Zero test failures;workspace Lines≥85% |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0 |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0 |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Exit0;compilation only,no timing claim |
| QA17 | D13 reuse, otherwise `env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh` | Qualified reuse or actual108/0 and fixture diagnostics |
| DOC-BASE | `git diff --check 3f0fa2d6d330e2091c64d7463a9fc2251281e8aa <full TESTED_G_FIX>` | Clean full G delta |
| DOC-FIX | `git diff --check fe08dd0548d2323670360aeb1f03802858a49a29 <full TESTED_G_FIX>` | Clean amendment |
| DISK | `df -P .` | Actual usage;D17 if threshold reached |

Replace angle-bracket SHA placeholders with the actual SHA as one argument. Do not execute placeholders literally.

Historical workspace counts were 2883/2928/2883/2928. Assertions inside existing tests should not change body counts. Record actual results; explain any discrepancy from real inventories rather than overwriting totals. Zero failures remains mandatory.

Measure **Lines**, not Regions/Functions. No reduced crate scope, added exclusion, per-file substitute, lower threshold or changed feature regime. Inspect coverage of any behavior affected by allowed repairs; an aggregate percentage never substitutes for invariant acceptance.

### 8.1 QA17 deterministic reuse

QA17 includes a nested real Cargo example. Reuse historical PASS only if every predicate is explicitly demonstrated:

1. Scripts, relevant examples including `pr07_report_metadata`/`pr07_profile`, manifests/lockfile and all production Rust inputs are byte-identical to HISTORICAL_TESTED_G.
2. Rust changes are only the three allowed G test locations under cfg(test); the actual nested example does not compile them.
3. Command remains `env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh`.
4. Actual host/topology, Bash/Python/Rust versions, relevant environment and perf/heaptrack availability match the retained provenance sufficiently to establish the script inputs. Unknown equivalence is not true.
5. The cited raw historical receipt shows 108/0 and five fixture diagnostics. Keep its historical source attribution.

If all hold, record `REUSED_PASS` with old source/receipt and a new equivalence record; no fake execution directory. Otherwise run QA17 once on TESTED_G_FIX. This AUTO-RESOLVE branch requires no question.

### 8.2 Deliberate exclusions

No QA16 adapter campaign or F-specific QA18/QA19 probes. No local RustFS/S3/container/remote-proxy/--ignored/timing/cross-engine campaign. Ordinary workspace commands still run their applicable nonignored tests; do not add skip filters.

An unexpected requirement for a running remote service is a topology mismatch to classify under D18, not permission to start RustFS or remove a mandatory test.

## 9. Evidence, documentation, and final publication

### 9.1 Receipt requirements

The existing runner records eight files per executed gate: argv, cwd, start/end UTC, source-before/source-after, output, and status. Every executed PASS requires:

```text
source_before_exit=0
command_exit=0
tee_exit=0
source_after_exit=0
metadata_exit=0
```

A source-before refusal means the command did not run. Exit0 with failed logging or changed source is not accepted. If a tool returns an active session ID, retain/poll that same command; do not launch a duplicate or call it failed because it exceeded one tool call's wait window.

Each ledger row includes gate, verification class, actual argv, tool/feature regime, full source/tree, capture statuses, actual count/metric, receipt path and disposition. Use actual paths such as `review-fix-evidence/focused-001/F-C02/`; `C02` alone is not a receipt.

Retain failures under distinct phase/label names with their source identity. Never replace them with successful output or reconstruct missing old runs. A body exists, a command ran, and a command passed are separate facts.

### 9.2 Historical preservation and supplied amendments

Preserve these hashes:

| Historical object | SHA-256 |
|---|---|
| `terminal-a5a58de.tar.gz` | `014474021ca1a565828bb13987c3a0231cbf8a5344976462a2322a33a9918dcb` |
| `tool-versions.txt` | `7cc8800eff5f117c309ca18216b70f0f4a7178a6e05ed1bbd8a151f81df1e81f` |
| Corrected external `terminal-a5a58de-members.sha256` | `e5606c9c93629bf12e367aa83772f1687c9eba5cac838c971cfc61c216d00483` |

All 413 historical regular archive-member bytes remain unchanged. The corrected external manifest uses exact tar-relative names with `perf07g-evidence/`. Independently follow the supplied evidence README in a fresh task-owned extraction directory.

Keep these historical limitations explicit: absent focused/readiness receipts, old C02 recovery2 and S04 gaps, missing final-check receipts, and preserved READY_G coverage mislabeling. First-attempt Lines were 94.62/94.30, Regions 94.85/94.61. Accepted historical QA12 Regions is 94.60. Both historical QA17 ledger rows now correctly say 108/0. Never edit raw logs to remove discrepancies.

### 9.3 New archive and exact member manifest

Package only this task's nonsecret receipts, readiness/inventory, tool manifest, decisions, and summaries. Exclude targets/caches/credentials/environment dumps/unrelated artifacts and nested historical archives.

Use one relative top-level directory: `review-fix-evidence/`. Before extraction verify unique names, no absolute or `..` paths, only directories/regular files, and no links. Enumerate the **exact regular-file set with exact tar-relative names**, including that top-level directory.

Use standard `hashlib.sha256` or sha256sum, not custom cryptography. Hash actual bytes. Independently extract to a fresh task-owned directory and run `sha256sum -c` **inside that extraction root**, which contains the extracted `review-fix-evidence/` directory. Compare the actual regular-file set with the manifest. Reject missing/extra/duplicate/unsafe/mismatched members. Record the actual count; do not copy 413 from history.

For the independent verification, set `ABS_NEW_ARCHIVE` and `ABS_MEMBER_MANIFEST` to the actual absolute paths of the new archive and its external manifest, then run:

```sh
PERF07G_NEW_VERIFY_ROOT="$(mktemp -d /tmp/perf07g-review-fix-verify.XXXXXX)"
tar -xzf "$ABS_NEW_ARCHIVE" -C "$PERF07G_NEW_VERIFY_ROOT"
(cd "$PERF07G_NEW_VERIFY_ROOT" && sha256sum -c "$ABS_MEMBER_MANIFEST" --quiet)
```

Inspect each exit code. The checksum working directory is exactly the same directory passed to `tar -C`; do not use its parent or change into `review-fix-evidence/`. Perform the safe-member inspection before extraction and the exact-file-set comparison in addition to the hash check.

The outer SHA256SUMS covers new archive/member manifest/tool manifest and protected existing evidence entries. It must not checksum itself.

### 9.4 Closeout and final source mapping

Only after all mandatory focused, terminal, artifact and scope checks pass:

1. Fill correction-checklist with actual focused and terminal/equivalence receipts for R01–R07.
2. Write final verification report and command/decision ledgers. Preserve historical limits and all exercised decision IDs.
3. Update current G status to the verified local disposition; keep CI unobserved and no timing claim.
4. Import documentation/evidence in a separate documentation-only commit. Inspect the complete TESTED_G_FIX→final path/content delta: it must contain documentation/evidence only.
5. Run and retain actual final checks against the committed head:

```sh
git diff --name-status "$TESTED_G_FIX" HEAD
git diff --check "$BASE_G" HEAD
git diff --check "$TESTED_G_FIX" HEAD
git status --porcelain=v1 --untracked-files=all
```

6. Resolve every report link and cited archive-member path; verify both historical and new archive/checksum sets.
7. If publishing a final-check receipt creates one more documentation commit, record the head actually checked and check that last documentation delta too. Do not invent a self-referential commit identity or claim a receipt predates its source. An externally retained final receipt can accompany delivery with its exact final SHA.
8. Fetch the branch before pushing. Normal fast-forward push to `dev/perf-07-g` is authorized. Unexpected remote executable changes invoke D03; no force-push or invented merge resolution.
9. Confirm remote branch SHA equals delivered head using branch metadata or `git ls-remote`. This is not a CI query.
10. Update PR142's description with tested identity, actual results, historical limits and CI-unobserved disposition.

After code is verified, prose/hash-index/link/status edits follow D14: source-equivalence plus artifact/diff checks only. Never repeat the full campaign for Markdown whitespace.

## 10. Invalidation and rerun table

| Change/event | Required action | Do not repeat automatically |
|---|---|---|
| No changes; focused passes on same immutable candidate | Reuse named focused acceptance; proceed after READY | No duplicate G/B/F/Fs just for new labels |
| Allowed Rust formatting/import/type/helper/counter-scope repair | Commit/refreeze; affected focused bodies and G serial/parallel; restore readiness; affected Rust QA including both coverage regimes | No RustFS; QA17 only by dependency/equivalence |
| Rust repair during terminal QA | Preserve attempt; stop starting invalidated terminal gates; return to focused phase/new candidate | Do not finish obsolete campaign just to collect unusable receipts |
| Evidence index/Markdown/link/status only | Full path/content equivalence plus artifact/link/diff checks | No Rust/coverage/bench/script/service rerun |
| Gate fails, source unchanged | Retain/classify; apply D11/D12/D15; only specifically justified diagnostic/repaired gate | No run-until-green or reflex whole campaign |
| Runner refuses before command due to task-owned progress notes | Move/restore only owned notes to external evidence; restore clean source; new label | Do not call unexecuted command a test failure or rerun unrelated passes |
| Capture/logging failure after command | Repair only capture prerequisite; preserve incomplete receipt; rerun affected gate if result cannot be established | No fabricated status/stdout |
| Production/fixture/dependency/feature/CI/runner behavior change needed | Scoped HARD STOP for reviewer-designed amendment | No unilateral change or waiver |
| Metadata-only branch/PR-description update | Record identity/source equivalence | No code gate |

Repository policy requires the full **affected** Rust rerun after executable repairs, including workspace coverage. Schedule it after every known repair is finished. This never authorizes terminal verification with known missing assertions or lint defects.

## 11. Preauthorized decisions and exception matrix

The human reviewer/user is escalation owner for every DEFER/HARD STOP. AUTO-RESOLVE requires all stated preconditions plus a decision record, with no renewed permission. If rules overlap, preserve the stricter invariant.

| ID | Observable condition | Category | Exact authorized action | Prohibited action | Evidence/affected work |
|---|---|---|---|---|---|
| D00 | Prescribed checkpoint passes | AUTO-RESOLVE | Record and execute next step | Stop to ask whether to continue | Gate/ledger;all phases |
| D01 | Clean local equals/is ancestor of fetched branch | AUTO-RESOLVE | Continue or fast-forward | Force-push/rebase/arbitrary reset | Before/after SHA/ancestry |
| D02 | Checkout contains user changes | AUTO-RESOLVE | Preserve; create unique isolated worktree | Stash/clean/delete user work | Worktree/source record |
| D03 | Missing FIX_SOURCE ancestry or unexpected later executable delta | DEFER AND CONTINUE | Stop source-dependent execution/publish; preserve diff; continue independent artifact checks | Absorb/design new code or force update | Paths/SHAs;reviewer decision |
| D04 | Exact required user-local tool missing | AUTO-RESOLVE, then scoped external blocker if setup truly fails | Install exact named tool normally; retain result | Dependency change/privileged reset/silent version substitution | Setup receipt;dependent gates |
| D05 | Supplied test formatting differs | AUTO-RESOLVE | Apply rustfmt; preserve semantics; commit before focus; restore only formatter-produced unrelated diff from clean pre-format source | Modify unrelated work/weaken assertions | Formatting diff;focus/QA01–02 |
| D06 | Import/qualification/borrow/type-alias/lint diagnostic in allowed new tests | AUTO-RESOLVE | Mechanical correction preserving fields/literals/operations/order/ownership/assertions; retain admission grouping | Suppression/public API/trait/dependency/production change | Diagnostic+narrow diff;focused/affected Rust QA |
| D07 | Section4 assertion/call mechanically absent or mistranscribed | AUTO-RESOLVE | Restore exact fixed section4 contract; keep readiness false until pass | Invent oracle/lower bound/delete row/label effort BLOCKED | Inventory+focused result |
| D08 | Observation includes setup/conversion, or measured call uses wrong cancellation adapter | AUTO-RESOLVE | Reset/measure after prescribed real setup; pass same explicit PollCount into measured call | Move actual operation outside measurement/suppress work/add reads | Boundary diff;S04/S06 |
| D09 | Real exact-C policy admits 64 or legitimately refuses | AUTO-RESOLVE | Assert observed approved branch; preserve generous positive path and actual refusal witnesses | Invent allocator cause/force Ready/change policy/waive positive path | S04 branch receipt |
| D10 | Selector yields zero/wrong registered count | AUTO-RESOLVE only for exact invocation transcription | Compare --list with fixed names; correct typo; rerun fresh label | Ignore zero tests/rename or delete bodies/change expected inventory | Inventory/argv;focused gate |
| D11 | New G assertion fails literal/state/error/cleanup contract | AUTO-RESOLVE only if D06–D08 exactly apply; otherwise HARD STOP affected work | Retain failure; inspect named operation; authorized mechanical fix only, otherwise seek decision | Production fix/replacement fixture/relaxed expectation/fabricated output | Failure/classification;READY false |
| D12 | Suspected nondeterminism in unchanged test/harness | DEFER AND CONTINUE | Retain failure; at most one unchanged-source diagnostic repeat and one exact relevant baseline reproduction; continue independent work; unresolved nondeterminism stays open | Run until green/unsupported flaky label/waiver/unrelated infrastructure repair | All attempts/baseline source;dependent gate |
| D13 | QA17 equivalence fully proven or not proven | AUTO-RESOLVE | Reuse historical PASS only if all section8.1 predicates hold; otherwise execute once | Imply new execution/omit real nested example/request routine permission | Equivalence or new108/0 |
| D14 | Only docs/evidence/index/status changed, including whitespace confined to those files | AUTO-RESOLVE | Prove full input equivalence; artifact/link/diff checks | Restart Rust/coverage/service campaign | Full delta/artifact receipts |
| D15 | Runner/log path/capture prerequisite fails | AUTO-RESOLVE within existing runner contract | Correct owned external path/permissions/space; preserve runner; fresh label and affected rerun as needed | Rewrite runner/fabricate capture/erase failures | Actual statuses/repair |
| D16 | Contention timeout/disconnect | AUTO-RESOLVE only for fixed handshake mechanical order/ownership error; otherwise DEFER | Release+resume before join/assertion; same cursor and385→769 schedule; classify actual failure | Longer timeout/sleeps/retry loop/new cursor/lock-held join | S04 failure/source;no terminal admission |
| D17 | Disk reaches 60% | AUTO-RESOLVE for verified task-owned safe cleanup only | Record df; remove only reproducible owned outputs; rerun df; inspect repository cleanup scope before any use | Delete user data/history/other worktrees/containers;blind reset flags | Owned paths/before-after df |
| D18 | Repair requires production/fixture design/dependency/features/CI/persistence/remote topology/semantics | HARD STOP affected work | Preserve exact failure and smallest proposed change; continue safe independent docs | Design/implement broader architecture | Symbol/invariant;reviewer decision |
| D19 | Historical focused/diagnostic/final receipt absent | AUTO-RESOLVE | Link genuine original if found; otherwise UNVERIFIED; produce only new real receipts | Reconstruct history/relabel terminal as prior focus | Historical limit/new receipt |
| D20 | Command active/tool returns session ID | AUTO-RESOLVE | Observe same process/session; record progress | Treat tool wait as failure/start duplicate | Session/command identity |
| D21 | Hosted CI unobserved after local completion | AUTO-RESOLVE | Finish pending-CI report/authorized normal push | Poll/wait/claim CI pass/merge | Final report |
| D22 | Remaining work appears lengthy/costly or exceeds self-imposed deadline | AUTO-RESOLVE | Apply unlimited-task-budget/no-time-limit rule; continue | Scope reduction/arbitrary stop/new-budget request | Progress/remaining rows |
| D23 | Unlisted condition or material contract conflict | HARD STOP affected work; CONTINUE provably independent work | Record observation/invariant/tasks/exact missing decision; only provably independent safe work continues | Improvise/redefine matrix/silently choose architecture | Human reviewer decision |

Classify failures using the guide's five categories: introduced regression; feature/test implementation defect; deterministic pre-existing failure; nondeterministic failure; environment/harness failure. “Unrelated” is not a classification. A pre-existing claim needs an actual relevant baseline reproduction. An older, weaker G body's pass does not establish that a new assertion's failure is pre-existing.

No rule grants a waiver. A passing retry does not erase its failure. If resolution exceeds these exact rules, preserve the unresolved gate and ask only the scoped question required for dependent work.

## 12. Ordered execution and checkpoints

| Phase | Work | Outcome |
|---|---|---|
| P0 — Refresh/provenance | Fetch branch/main; preserve user work; verify ancestry/delta/history; capture tools | Record and continue;no executable baseline sweep |
| P1 — Inventory/preparation | Audit R01–R07;format;allowed mechanical repairs;commit clean candidate | Record implementation;no terminal QA |
| P2 — Focused verification | Section6 checks;bounded repairs;all attempts/receipts retained | Pass means continue;missing work keeps READY false |
| P3 — Ready/freeze | All 12 booleans;TESTED_G_FIX;tool/source records | Proceed directly to terminal QA |
| P4 — Terminal | Section8 sequentially;matrix for failures | Evidence phase only after required passes |
| P5 — Closeout | Package/verify;fill ledger/status;final source/diff/links;normal push/PR-description | Honest local disposition;CI unobserved |

Do not edit progress documents in Git during frozen-source commands. Do not end a turn at a successful transition because the next phase is substantial.

## 13. Final adversarial self-review and residual limits

Answer each with an actual source site and executed receipt, not a general assurance:

| Plausible false positive | Required discriminator |
|---|---|
| C02 recovers another fixture or only at the end | Same reader/live immediately after each refusal; six complete recoveries |
| Refused owner passes only old next-based behavior | Measured advance769 on actual Unavailable owner;257 rows/polls,zero G seek |
| FIFO=None mistaken for Unavailable | Private snapshot equality before/after |
| Metadata expected zero while cached owner still owns metadata | Pre-fault owner baseline;zero added table charge;final owner-drop zero |
| Contention replaces cursor or consumes suffix before release | One worker cursor;385 while locked/769 after signal;129 then128 rows |
| Retry mislabeled healthy baseline | Independent fresh769/770/767 before refusal arms |
| Correct IDs hide wrong frequencies | Full pairs, including warm real-Fs G1 |
| Lint pass obtained by suppression | No allow;named grouping;four lint configurations |
| Terminal logs claimed as earlier readiness | Actual focused paths and time/source-qualified READY |
| Manifest works only from undocumented cwd | Exact tar-relative names;documented fresh extraction reproduces |
| Old failures/metric errors disappear | Immutable raw history plus explicit amendments/actual Lines |
| Docs-only publication restarts code QA | Source-equivalence and artifact checks without code rerun |

Residual limits: deterministic schedules do not prove every interleaving; conditional exact-C refusal may not execute when allocation admits 64; no additional local remote-service compatibility or timing claim; hosted CI remains unobserved. These limits never permit dropping a mandatory deterministic row or the actual local filesystem lifecycle.

## 14. Completion criteria and report

Local completion requires:

- R01–R07 implementation/assertion inventory complete.
- Exact focused inventory, required runtime/lint gates, G/F real-Fs cleanup, and current-source regressions passed.
- READY_G_FIX with actual evidence recorded before terminal QA.
- Applicable QA01–QA15 passed; QA17 newly passed or qualifies for explicit historical reuse.
- Both whole-workspace coverage regimes meet 85%, with zero test failures and correctly transcribed Lines.
- No unresolved mandatory failure, unlisted decision, source mutation, or missing current receipt.
- New/historical artifact checks pass; historical limitations remain disclosed.
- Final source-equivalence/diff/link checks are real and correctly attributed.
- Existing branch pushed normally; PR description matches source/results; no CI/merge claim.

| Disposition | Condition |
|---|---|
| `PERF07_G_REVIEW_FIXES_IMPLEMENTED_VERIFICATION_PENDING` | Fixes exist;required verification not complete |
| `PERF07_G_REVIEW_FIX_VERIFICATION_INCOMPLETE` | Mandatory gate failed/externally blocked/unverified |
| `PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI` | All required local amendment acceptance/evidence complete;CI unobserved |

The final report must include:

1. Full BASE_G, REVIEWED_G, FIX_SOURCE, TESTED_G_FIX, final SHAs/trees and remote-head confirmation.
2. Actual changed files/reasons; every narrow repair with decision ID.
3. Implemented/focused/terminal disposition and real receipt references for all seven corrections.
4. Per-gate result, actual count/coverage, receipt or qualified reuse.
5. G/F real-filesystem topology/markers/cleanup.
6. New archive hash and member count; historical preservation and known missing receipts.
7. Final source equivalence, unresolved issues, CI unobserved.

Do not say “all done” with a pending mandatory local gate or missing current evidence. Once the defined local work is complete, do not wait for CI or ask routine permission to finish.

## 15. PR-description template

Populate from actual results while preserving original production scope:

```markdown
## Reviewer acceptance corrections

Review found missing per-refusal recovery and proof-history assertions in G.
Reviewer fixes: FIX_SOURCE <full SHA>.
This follow-up verifies them on TESTED_G_FIX <full SHA/tree>.

- C02: six immediate same-owner recoveries,18 executions.
- S04: actual Unavailable advances and same contended cursor before/after release.
- S06: independent healthy baselines and exact cancellation/retry polls.
- Q01/I01: existing real lifecycle paths and full-pair assertions.
- Lint suppression removed; historical inaccuracies explicitly amended.

Local verification: <actual focused/lint/QA/Lines results and receipt paths>.
Real filesystem: <actual G/F markers and cleanup>.
Historical QA17 reuse, if any: <source/receipt and equivalence record>.
Historical missing focused receipts remain unverified.

Final evidence head <SHA> differs from TESTED_G_FIX only in <actual paths>.
Status: <honest disposition>. Hosted CI unobserved; no merge/timing claim.
```

S01 is **16 targets × 3 families = 48 total cases**. Do not restore “48 per family.”

## 16. Final instruction to the coding agent

The reviewer has made the fixes. Verify this exact design, perform only preauthorized narrow repairs, complete readiness before terminal QA, retain accurate evidence, and publish local closeout. Assume unlimited task budget and no time limit. Continue automatically through successful checkpoints. Stop only affected work for a genuinely unresolved matrix decision. Do not invent design, weaken acceptance, or hand back routine unfinished work.
