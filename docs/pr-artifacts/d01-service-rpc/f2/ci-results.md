# D01-F2 hosted CI results

## Local Q2-05 routing proof (whole-PR delta 42cee207737f6c6f3680e90615fbda71bfaa93a3..741da1151ced6190dbf49176ea1bf399abdd64ac)

| Item | Value |
|---|---|
| Synthetic merge commit | `1e52b6f6d2e9bf84c090089bf967abac54a6451e` |
| Parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, 741da1151ced6190dbf49176ea1bf399abdd64ac]` (base `main`, then TESTED_F2) |
| Tree | identical to `741da1151ced6190dbf49176ea1bf399abdd64ac` |
| Event | `pull_request`, base ref `main`, base `42cee207737f6c6f3680e90615fbda71bfaa93a3`, head `741da1151ced6190dbf49176ea1bf399abdd64ac` |
| Classifier exit | 0 |
| Docs link check | passed |
| **Result** | **`scope=FULL`, `reason=LOCK_UNPROVEN`** |

The reason is the original #148 lock delta (feature-edge activation on existing
`tokio`/`tower`/`hyper`/`time` packages), not F2: F2 changes no manifest or lock entry.
Per `M15` this conservative `FULL` is accepted.

## Historical F1 hosted run (not F2 evidence)

Run [`47466135648`](https://github.com/yduchesne/quervant/actions/runs/47466135648) at
`6fcbfea`: attempt 1 failed only in `benchmark-adapter-contract` with Maven Central
`HTTP 429` resolving `org.apache.lucene:lucene-core:9.12.3`; a single failed-job retry
passed and the required aggregator reported `QA_GATE_PASS scope=FULL`. That run was not
re-run for F2 and does not qualify the F2 source.

## F2 hosted run `47469221263`

| Item | Value |
|---|---|
| Workflow run | [`47469221263`](https://github.com/yduchesne/quervant/actions/runs/47469221263) |
| Event / attempt | `pull_request` / attempt **1** (no retry needed; the historical Maven 429 did not recur) |
| PR head | `b78133fae198719eb44af60aa6c5cece801aa26c` (`FINAL_F2`) |
| CI checkout (from the actual `actions/checkout` log line) | `ff9bbb3` — "Merge b78133fae198719eb44af60aa6c5cece801aa26c into 42cee207737f6c6f3680e90615fbda71bfaa93a3" |
| Ordered parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, b78133fae198719eb44af60aa6c5cece801aa26c]` (base `main`, then the F2 head) |
| `origin/main` at observation | `42cee207737f6c6f3680e90615fbda71bfaa93a3` (unchanged; `FINAL_F2` descends from it, so the merge checkout is source-equivalent) |
| Conclusion | **success** |

| Job | Status | Evidence |
|---|---|---|
| `scope` | **pass** (9s) | classifier `{"reason": "LOCK_UNPROVEN", "scope": "FULL"}`; docs link + QA contract checks |
| `workspace` | **pass** (20m 17s) | fmt, clippy (default + all-features), one default workspace test run, one all-feature workspace coverage run with the separate Distributed report, docs, bench build |
| `rustfs` | **pass** (3m 6s) | FULL-scope storage regression (untouched paths) |
| `benchmark-adapter-contract` | **pass** (1m 36s) | FULL-scope adapter contract compile (no Maven 429 on this run) |
| `python-benchmark-framework` | **pass** (2m 32s) | FULL-scope Python benchmark framework |
| `rust` (required) | **pass** (6s) | `QA_GATE_PASS scope=FULL` |
| comparative jobs | not selected | ordinary D01/F1/F2 paths are not comparative-adapter paths |

### F2 evidence observed inside the hosted `workspace` job

- `quervant-distributed` library suite: `test result: ok. 133 passed`.
- `tests/rpc_contract.rs`: `17 passed`.
- Real cross-process suite: `32 passed; 0 failed; 1 ignored` with
  `test d01_child_server ... ignored, D01 child server entry point` in **both** the
  default and all-feature regimes.
- 20 `f2_s*`/`f2_c01`/`f1_n01`/`f1_n05` result lines, i.e. every new F2 case and the two
  strengthened real-process cases actually executed on the runner with their children.
- Distributed package floor: `COVERAGE_PASS package=quervant-distributed lines=6912
  covered=6625 percent=95.8478` — identical to the local measurement.

### Re-run of the cheap routing proof on the final head

Fixture `1a8239849cb56176657b76a99d80a5115378ea5e` (parents `[42cee207737f6c6f3680e90615fbda71bfaa93a3, b78133fae198719eb44af60aa6c5cece801aa26c]`, tree identical to `FINAL_F2`) produced the
same `scope=FULL`, `reason=LOCK_UNPROVEN` result, and `git diff --check BASE FINAL_F2`
passed.

The historical F1 run was **not** re-run or reused for F2 acceptance, and no manual
workflow dispatch, trigger edit or duplicate full run was performed.
