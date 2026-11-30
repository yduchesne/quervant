# PERF-07-D execution report

- **Plan:** [PERF07D_DETAILED_IMPLEMENTATION_PLAN.md](PERF07D_DETAILED_IMPLEMENTATION_PLAN.md)
- **Branch:** `dev/perf-07-d`
- **Pinned base:** `7918c9cffa46ad3d753f913ccd9d97daf6b3750a` (tree
  `ac373d52af6b2794aca0509e25c41ccbf355c845`, PR #137 merge)
- **RED_D:** `742b8905ce96de4c2b8362ede3a1fc94e0d5bb62` (tree
  `7e88b3e6fb432f2b3757c7cc95caeaea14445437`)
- **TESTED_D:** `5f86bcc27f7705b5ef48d309a2b1e92899c6989a` (tree
  `eac5a5309ee4c32ec11a31e7c77b8eb588605253`)
- **H_D:** docs/evidence-only commit after TESTED_D; its hash is recorded in the
  terminal receipt and PR body.
- **Terminal status:** `PERF07_D_BLOCKED` — every D-introduced local gate passes,
  but QA18 (`--locked` standalone probe) is a deterministic pre-existing
  lockfile drift that also fails on BASE_D and cannot be repaired without the
  prohibited lockfile edit. Hosted CI is pending.
- **DELIVERY_STATUS:** see terminal receipt / PR body. Draft, unmerged;
  independent review pending. No performance claim.

## Intended design and source implementation

D adds `QueryDemand::{Legacy, NoScores, CountOnly}` with Legacy defaults and
canonical count factories. NoScores omits BM25-specific statistics, norm
consumption, IDF/avgdl and scorer work while preserving complete membership,
validation, explicit ordering, projection, exact totals and demand-bound
cursors. CountOnly reuses the existing non-scoring membership visitor and
returns an exact count plus optional aggregation with no hits or cursor. Strict
NoScores retains the existing static/B1/`M > K+1` admission and obtains an
independent exact effective-live term cardinality proof. Batch slots propagate
demand; direct lexical/typed/mutation-selection/sibling APIs are unchanged.

## Causal RED witness

Before production demand routing, only API scaffolding plus observations and R01
were committed. The prescribed command produced binary exit 101, one selected
and one failed test, with the exact first observation mismatch:

```text
assertion `left == right` failed: PERF07D R01 no-score warm preparation
  left: (1, 1, 3)
 right: (0, 0, 0)
```

The raw receipt, commit object, full-index patch, identities and frozen R01
source are under `evidence/red/`. R01 is byte-identical to RED_D (SHA-256 `40b91f50…b0947`) and passes unchanged on TESTED_D with the full
seven-element score activity `(0,0,0,0,0,0,0)` and one strict-cardinality proof.

## Correctness and focused acceptance

| Gate | Result | Actual observation |
|---|---|---|
| `inventory-lib-f4` | PASS | 1284 listed; exactly 16 `perf07d_` names |
| `inventory-lib-all-f4` | PASS | 1326 listed; same 16 names |
| `inventory-fs-f4` | PASS | 18 physical bodies including I01 |
| `inventory-rf-f4` | PASS | 5 RustFS bodies including RF01 |
| `d-serial-f4` | PASS | 16 selected / 16 passed |
| `d-parallel-f4` | PASS | 16 selected / 16 passed at 8 threads |
| `b-regression-f4` | PASS | existing 20 selected / passed |
| `c-regression-f4` | PASS | existing 14 selected / passed |
| `physical-f4` | PASS | 18/18 passed |
| `rustfs-d-f4` | PASS | 5/5 real RustFS bodies, 0 ignored |
| `rustfs-regression-f4` | PASS | existing `perf06_b1_rustfs` 1/1 |

Baseline before D: library 1268 listed (1267 passed + 1 ignored), physical 17.
Final: library 1284 (1283 passed + 1 ignored), all-feature 1326, physical 18,
RustFS 5.

Real-boundary schedules printed by the passing tests:

- I01: `no_scores=28 count=16 legacy=3 total=47 per_hit=73 cursors=15 stale=1`.
- RF01: `no_scores=20 count=16 legacy=3 total=39 per_hit=27 cursors=5`;
  provider repeat pairs `1->1`, `2->2`, `1->1`; stale rejection verified.

## Repository QA

| Gate | Command | Result |
|---|---|---|
| QA01 (f4) | `cargo +1.98.1 fmt --all -- --check` | PASS |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | PASS |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | PASS |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | PASS |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | PASS |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | PASS |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | PASS |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | PASS |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | PASS |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | PASS |
| QA16 | probe adapter locked test | PASS |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | PASS |
| QA18 | selected-probe `check --locked` | **FAIL (deterministic pre-existing)** |

Measured line coverage:

| Mode | Lines total | Missed | Lines % | Regions % | Functions % | Branches |
|---|---:|---:|---:|---:|---:|---|
| Default | 88,995 | 5,240 | **94.11%** | 94.41% | 88.91% | unmeasured |
| All features | 90,505 | 5,655 | **93.75%** | 94.13% | 88.73% | unmeasured |

QA18 error on TESTED_D:

```text
error: cannot update the lock file .../benchmarks/pr15i_b/selected_probe/Cargo.lock
because --locked was passed to prevent this
```

The same command fails identically on an isolated BASE_D worktree
(`cargo +1.98.1 metadata --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml`,
exit 101). The stale lock contains unused packages that current Cargo removes.
The plan prohibits lockfile/manifest edits, so QA18 remains an open
pre-existing gate. It is not classified as a D regression.

## Residual limits

- No measured latency/throughput claim; PERF-07-I owns timing.
- Current postings formats and full-leaf materialization remain; E/F/G/H own
  storage modes, bounded blocks and pruning.
- Ordinary segment-open integrity validation, including norms/columns, remains.
  New modes omit search-side BM25 preparation, not reader admission.
- New modes intentionally omit errors that could arise only from unrequested
  key/projection/BM25 work, within the fixed §4.5 policy.
- Remote standalone `compact()` followed by mutation-free `commit()` remains a
  separately deferred lifecycle issue; RF01 uses the accepted tombstone
  publication topology.

## Delivery and hosted status

The branch is pushed and one draft PR is opened only after the final docs commit.
Hosted current-head jobs are observed under the plan's bounded polling. The
terminal receipt under task evidence records PR number/URL, head equality,
hosted job states, cleanup and disk usage.
