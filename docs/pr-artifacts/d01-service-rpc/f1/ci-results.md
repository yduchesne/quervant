# D01-F1 hosted CI results

**Status: hosted acceptance PASS** at run `47466135648` (attempt 2) for the exact merge of
the F1 head onto `main`. One unrelated external-infrastructure failure was observed
on attempt 1 and is recorded below without concealment.

## Local QF05 routing simulation (whole-PR delta 42cee207737f6c6f3680e90615fbda71bfaa93a3..342c2f229e3501c5597e5d32bc602a9e7bec5ceb)

| Item | Value |
|---|---|
| Synthetic merge commit | `22886bc50beed026439240ada317888ef4f0807a` |
| Parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, 342c2f229e3501c5597e5d32bc602a9e7bec5ceb]` (base `main`, then the F1 head) |
| Tree | identical to `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` |
| Event | `pull_request`, base ref `main`, base `42cee207737f6c6f3680e90615fbda71bfaa93a3`, head `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` |
| Classifier exit | 0 |
| Docs link check | passed |
| **Result** | **`scope=FULL`, `reason=LOCK_UNPROVEN`** |

The reason is the original #148 lock delta (feature edges activated on existing
`tokio`/`tower`/`hyper`/`time` packages), not an F1 regression: F1 changes no
manifest or lock entry. Per `M16`/`D14` this conservative `FULL` is accepted, and
no classifier, workflow or PR-splitting trick was used to force `RPC`. A re-run of
the cheap simulation on `FINAL_F1` produced the same `FULL`/`LOCK_UNPROVEN` result.

## Hosted run `47466135648`

| Item | Value |
|---|---|
| Workflow run | [`47466135648`](https://github.com/yduchesne/quervant/actions/runs/47466135648) |
| Event | `pull_request` |
| PR head (`GITHUB_SHA`) | `6fcbfeae1f15dba0af10399b33fccb9405a35e76` |
| Actual merge checkout (verified from `refs/pull/148/merge`) | `aed7e63dfcf4c1786eb5126335a9c7ab1af99925` |
| Merge tree | `1b21dbab9c8777db5fd78b18141d88f1f54b9691` (= `FINAL_F1` tree) |
| Ordered merge parents | `[42cee207737f6c6f3680e90615fbda71bfaa93a3, 6fcbfeae1f15dba0af10399b33fccb9405a35e76]` — source-equivalent merge, no rebase |
| Attempt 1 | `benchmark-adapter-contract` failed (see classification below); `workspace`, `rustfs`, `python-benchmark-framework`, `scope` passed |
| Attempt 2 (failed jobs only) | all jobs pass; required aggregator `QA_GATE_PASS scope=FULL`; run conclusion `success` |

| Job | Status | Evidence |
|---|---|---|
| `scope` | **pass** | classifier `{"reason": "LOCK_UNPROVEN", "scope": "FULL"}`; docs link + QA contract checks |
| `workspace` | **pass** (15m 41s) | fmt, clippy (default + all-features), one default workspace test run, one all-feature workspace coverage run (workspace floor + separate Distributed report), docs, bench build |
| `rustfs` | **pass** (2m 23s) | FULL-scope storage regression (untouched paths) |
| `benchmark-adapter-contract` | **pass** on attempt 2 (1m 26s) | FULL-scope adapter contract compile |
| `python-benchmark-framework` | **pass** (2m 29s) | FULL-scope Python benchmark framework |
| `rust` (required) | **pass** | `QA_GATE_PASS scope=FULL` |
| `comparative-*` | not selected | ordinary D01/F1 paths are not comparative-adapter paths |

### F1 evidence observed inside the hosted `workspace` job

- `quervant-distributed` library suite: `test result: ok. 125 passed` (both regimes).
- Real cross-process suite: `32 passed; 0 failed; 1 ignored` with
  `test d01_child_server ... ignored, D01 child server entry point` in **both** the
  default and all-feature coverage regimes, and 64 `f1_*`/`n*` result lines, i.e.
  every F1 case and every original `n01`–`n19` case actually ran on the runner.
- Distributed package floor: `COVERAGE_PASS package=quervant-distributed lines=6472
  covered=6184 percent=95.5501` — identical to the local measurement.

## Failure classification (attempt 1)

`benchmark-adapter-contract` failed while resolving Java dependencies:

```
Could not GET 'https://repo.maven.apache.org/maven2/org/apache/lucene/lucene-core/9.12.3/lucene-core-9.12.3.pom'.
Received status code 429 from server: Too Many Requests
```

Classification (`§10.6`): **environment/external infrastructure failure**, not an
introduced regression. Supporting facts: the job compiles a third-party Java adapter
contract, F1 touches no benchmark, adapter or Java path, `Cargo.lock`/manifests are
byte-identical to `START`, and the same job passed on the two previous D01 heads at
the same base. Remediation: re-run of the *failed jobs only* at the identical head
(`gh run rerun --failed`), which succeeded. Both attempts are preserved in the
evidence directory; the aggregate `rust` status was re-evaluated and passed on
attempt 2. No gate was skipped, weakened or re-labelled.

## Interpretation

- Hosted scope `FULL` matches the local simulation, so every conservative `FULL`
  gate executed; the selective `RPC` route remains unobserved for this PR (QA
  follow-up on a later eligible PR, not a blocker).
- Local product acceptance is claimed only from `TESTED_F1` `342c2f229e3501c5597e5d32bc602a9e7bec5ceb`; the hosted run is
  at the evidence-only `FINAL_F1` `6fcbfeae1f15dba0af10399b33fccb9405a35e76` whose tree differs only by F1 artifact
  Markdown (proven by `git diff --name-status --no-renames 342c2f229e3501c5597e5d32bc602a9e7bec5ceb 6fcbfeae1f15dba0af10399b33fccb9405a35e76`).
- No merge, tag, release, ready-flag or branch-protection change was made.
