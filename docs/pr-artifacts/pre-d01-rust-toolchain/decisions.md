# Pre-D01 — decision log

Rule IDs refer to §12 of the approved plan
([DETAILED_PLAN.md](DETAILED_PLAN.md)).

## D-PRE-D01-01 — RESOLVED (D18 → maintainer authorization, option 1): Clippy lint set changes when `rust-version` is removed

**Trigger.** After the prescribed manifest edit (§6.1: delete every first-party
`rust-version`), the mandatory gate fails on the frozen candidate:

```text
cargo clippy --locked --workspace --all-targets -- -D warnings            -> exit 101, 108 errors
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings -> exit 101
```

Lint distribution (candidate `33e7334`, compiler 1.98.1, `T03b.log`):

| Lint | Count | Location |
|---|---|---|
| `clippy::collapsible_if` (let-chain suggestions) | 88 | 35 production files |
| `clippy::manual_is_multiple_of` | 17 | production code |
| `clippy::chunks_exact_to_as_chunks` | 1 | production code |

**Proof of mechanism (not a general "main is dirty" claim).** On the untouched BASE
worktree, at the same compiler, the same command passes:

```text
BASE 66cd0d6, RUSTUP_TOOLCHAIN=1.98.1, cargo clippy --locked --workspace --all-targets -- -D warnings -> exit 0
```

Probes on the candidate worktree (each reverted immediately; the frozen commit is
unchanged):

| Probe | Result |
|---|---|
| `clippy.toml` with `msrv = "1.85"` | exit **0** (restores the old suppression) |
| `clippy.toml` with `msrv = "1.98.1"` | exit **101**, 108 errors (same as no MSRV) |

Clippy infers its target from `package.rust-version`. Removing that field — the explicit
purpose of this PR — removes the inferred minimum, so Clippy now suggests APIs stabilized
after 1.85 (let-chains, `u64::is_multiple_of`, `as_chunks`). This is a direct, mechanical
consequence of a mandatory edit, not a pre-existing defect.

**Why this is a STOP rather than an auto-resolution.** Every remedy available in the
repository is explicitly prohibited by the approved plan:

| Remedy | Plan status |
|---|---|
| Modernize the 108 sites (let-chains, `is_multiple_of`, `as_chunks`) | §3 "Not authorized: … converting compatibility-era Rust code to let-chains or newer APIs"; §0 "Do not solve old issues simply because they become possible with a newer compiler"; I07 "no production Rust tokens changed" |
| Add Clippy `allow` attributes or a `[lints]`/`clippy.toml` suppression for these three lints | §3 "Not authorized: … clippy allow attributes" |
| Keep `rust-version` or `clippy.toml msrv = "1.85"` | §6.1 requires all first-party `rust-version` declarations to be removed; retains exactly the minimum-version policy the maintainer removed |
| `clippy.toml msrv = "1.98.1"` | Measured: does not help (108 errors) |

D06 (compiler-dependent code/build behavior not covered) and D18 (contradiction in
governing active sources) both direct a HARD STOP of the affected work rather than an
improvisation.

**Assessed blast radius.** Only the Clippy dimension is blocked. Every other gate passes on
the same frozen candidate: formatting, tests (2902/2947 passed, 0 failed), line coverage
94.91%/94.67%, documentation, benchmark build, standalone adapters, policy tests, installer
contract tests, benchmark script tests and Python suites.

**Resolution (maintainer authorization, option 1).** The maintainer authorized the mechanical
lint corrections inside this PR, rejecting both an artificial MSRV via `clippy.toml` and any
lint suppression. Authorized scope and the required verification were stated explicitly:
behavior-preserving corrections for `collapsible_if` (let-chains preserving evaluation order,
temporary/lock lifetimes and short-circuiting), `manual_is_multiple_of` (native method where
zero-divisor and arithmetic semantics are preserved) and `chunks_exact_to_as_chunks`
(fixed-size chunks preserving remainder handling and boundary validation), with no new
suppressions, no dependency or lockfile changes, preserved error/cancellation/resource/
concurrency semantics, per-modification review, and a full QA matrix on 1.98.1 only.

**Applied.** 41 `%`-predicates became `is_multiple_of`, one `chunks_exact` became `as_chunks`,
the remainder were nested-`if` collapses (139 fixes across 53 files). Every divisor is a
non-zero compile-time constant; no collapsed branch had an `else`; all `lock()` guards are
pre-bound `let` values; no comment, `unwrap`, `panic!`, `unsafe` or arithmetic operator changed.
Test and ignored-test counts are identical before and after the fixup (2902/16 and 2947/107),
line coverage rose marginally to 94.93% / 94.68%, and both Clippy regimes are green.
Per-site review: [clippy-lint-conformance-review.md](clippy-lint-conformance-review.md).

**Historical options considered (superseded by the resolution above):**

1. **Authorize a mechanical lint-conformance pass** of exactly these three lint families
   (108 sites) as part of this PR, with the full local matrix re-run afterwards. This
   contradicts §3/I07 but is the only option that leaves the repository genuinely clean on
   the single toolchain without suppressions.
2. **Authorize a narrowly scoped suppression** (a reviewed `clippy.toml`/workspace-lints
   entry for these three lints, with a tracking note), keeping production code byte-identical
   in this PR and deferring modernization to its own PR.
3. **Amend the plan** in another way that keeps `rust-version` removal and a green Clippy
   gate, and re-issue the affected stages.

Nothing was silently waived: the failing command, its log and the mechanism probe are
retained as evidence.

## D-PRE-D01-02 — AUTO-RESOLVE (D05): stale CI-roster assertion in `benchmarks/pr15d/harness/test_pr15d.py`

**Trigger.** The live test asserted `_job_names(ci.yml) == ["rust", "msrv", "rustfs"]` and
`assertNotIn("pr15d", ci.yml)`. Both were already false on BASE because `ci.yml` had gained
the `benchmark-adapter-contract` and `python-benchmark-framework` jobs (which legitimately
reference `benchmarks/pr15d/adapters/**`).

**Action.** The roster assertion now names the four real jobs; the obsolete `assertNotIn("pr15d")`
was replaced with two explicit assertions that the standard workflow declares no
`comparative-smoke` / `comparative-full-correctness` jobs (stronger, and truthful). The
`msrv` block assertions were removed with the job. No comparative-workflow assertion was
weakened; its trigger-path, checksum and smoke tests still run and pass (13/13).

**Proof.** BASE `83 tests, 4 failures, 3 skips` → candidate `83 tests, 3 failures, 3 skips`;
the remaining three are pre-existing (Tantivy pin drift and two environment-gated checks).

## D-PRE-D01-03 — DEFER (D07): standalone probe lockfile drift

**Trigger.** `cargo check --locked` fails for `pr15f/reopen_probe`,
`pr15i_0/mutation_probe`, `pr15i_a/{remote,reopen}_probe`, `pr15i_b/{codec_lab,remote_probe,reopen_probe}`,
`pr15i_c/stage_probe` ("cannot update the lock file because `--locked` was passed").

**Action.** Reproduced the same ten commands on the detached BASE worktree at 1.98.1:
identical results (8 pass, the same 8 fail). Lockfiles are byte-identical to BASE and were
not refreshed (prohibited). `cargo metadata --locked --no-deps` passes for all twelve
independent projects, so this is resolution drift inside their own lockfiles, not a
toolchain-policy regression.

**Residual risk.** Those probes cannot be compiled until their own lockfiles are updated in
separate, explicitly authorized work. Recorded as pre-existing/BLOCKED, not waived.

## D-PRE-D01-04 — AUTO-RESOLVE (D09): dated records retained

**Trigger.** Residual `MSRV`/`1.85`/`msrv` matches in
`docs/decisions/PR03*`, `PR04*`, `PR05*`, `QMA-001`, `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md`,
`docs/ROADMAP_V01.md`, `docs/PERF_OPTIMIZATION_ROADMAP.md` and
`docs/benchmarking/BENCHMARKING_ROADMAP.md`.

**Action.** Bytes preserved for every historical statement, decision table, numeric outcome
and approved dependency pin. A dated precedence note was added near the opening of each
mixed document stating that toolchain policy for new work is `docs/RUST_TOOLCHAIN.md` and
that recorded compiler constraints/commands/job names are execution-time history. No old
receipt was relabelled and no dependency upgrade was implied.

## D-PRE-D01-05 — N/A: child-build compiler propagation (U14)

**Trigger.** §6.4 rule 2 requires propagating the exact compiler where current-main code
builds a historical source revision in an isolated worktree.

**Resolution.** N/A for this change. The only such paths were inspected. `crates/quervant-core/tests/m1_compat/run.sh` does
`cd "$ROOT"` and then runs `cargo build --manifest-path "$BASE_WT/Cargo.toml"` (lines
96 and 101), so Rustup selects the toolchain from the pinned current tree, not from the
baseline checkout; `benchmarks/quervant_bench/lean/*` builds committed source trees without
any old selector. No current-main path executed an old compiler. The obsolete `+1.85.0` identity captures were deleted, so no
new child-boundary assertion was needed. No U14 test was added.
