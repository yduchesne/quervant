# D01-F2 preflight — synchronization, admission and source proof

**Disposition at admission:** ADMITTED under matrix `M02` (benign evidence-only advance).
No hard stop triggered.

## Identities verified at P0

| Item | Value |
|---|---|
| Repository / PR | `yduchesne/quervant` / [#148](https://github.com/yduchesne/quervant/pull/148) |
| Live PR state | **OPEN**, `isDraft=false`, `mergeCommit=null` (preserved unchanged) |
| Branch | `dev/distributed-d01-service-rpc` |
| `BASE` (`origin/main`) | `42cee207737f6c6f3680e90615fbda71bfaa93a3` (unchanged from the plan) |
| Planned `START` | `6fcbfeae1f15dba0af10399b33fccb9405a35e76` |
| **Actual `START`** | `2f5085aad6a2579654604bf7f978b7e4a12646d6` (tree `45c4c9699bcfd3d888bbd357840540f9aa9be10d`) |
| `TESTED_F1` | `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` |
| Ancestry | `BASE` -> `TESTED_F1` -> planned START -> actual START all proven with `git merge-base --is-ancestor` |
| Advance itself | `git diff --name-status 6fcbfea..2f5085a` = **2 modified Markdown files** under `docs/pr-artifacts/d01-service-rpc/f1/` (`ci-results.md`, `log-hashes.md`) |
| Executable inputs across the advance | `git diff --exit-code 6fcbfea 2f5085a -- <lock, manifests, crates, docs/distributed, docs/TESTING.md, .github, tests/qa, tests/toolchain, benchmarks, rust-toolchain.toml>` = **identical** |
| Primary checkout | clean apart from the pre-existing untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` (untouched) |

`M02` therefore applies exactly: the remote advanced only by our own F1 evidence Markdown,
with every executable and documentation-contract input byte-identical, the base
unchanged and the PR still open on the same branch. Continuation used a fast-forward
only; no rebase, force-push, stash or branch/PR change.

Toolchain: `rustc 1.98.1 (48a229cea 2026-09-01)`, `cargo 1.98.1 (797e8a9bc 2026-08-05)`,
active toolchain `1.98.1-x86_64-unknown-linux-gnu` (pinned by `rust-toolchain.toml`),
`QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16`, `cargo-llvm-cov 0.9.1`,
Python 3.12.3, disk 44% used, loopback available.

## Historical F1 hosted outcome at inspection

Run [`47466135648`](https://github.com/yduchesne/quervant/actions/runs/47466135648) at
`6fcbfea`: attempt 1 failed only in `benchmark-adapter-contract` with Maven Central
`HTTP 429` while resolving `org.apache.lucene:lucene-core:9.12.3`; the other selected
jobs passed. A single failed-job retry (attempt 2) passed and the required `rust`
aggregator reported `QA_GATE_PASS scope=FULL`, so the run concluded `success`. This is
historical F1 evidence, **not** F2 acceptance, and it was not re-run for F2.

## Confirmed F2 source anchors at START

| Finding | Symbol | Observed defect at START |
|---|---|---|
| F1-R01 | `rpc/server.rs` `FrameStream::poll_next` | Sample branch only incremented `samples`; the End branch assigned `payload = end.payload_bytes`. A 3-sample 8192-byte prefix that stops before End therefore logged `samples=3, payload_bytes=0`. |
| F1-R02 | `rpc/client.rs` `ProbeReaderCore::advance` | `Complete \| Failed` arm returned `Ok(Step::Terminal(ProbeEvent::End { 0,0,0 }))` — a fabricated success if ever reached. |
| F1-R03 | `tests/rpc_process.rs` `f1_n05_*` | Interrupted probe read only `Start` then dropped, so zero samples were emitted and the accounting defect was invisible; no partial-aggregate, verified-terminal-role or exact-field-set assertion; only one certificate body line and no private-key body was checked. |
| F1-R04 | `tests/rpc_process.rs` `f1_n01_*` | `assert_eq!(receipt.pid, receipt.pid, ...)` was tautological. |

`tests/rpc/process.rs` already compares the reported `D01_READY` pid with the spawned pid
and reaps the owned child, so only the N01 assertion needed repair.

## P1 correctness gate

The working inventory (external, summarized here) mapped every F2 case to a literal
oracle and to the wrong implementation it must reject. The required baseline
counterexample was executed on the uncorrected production code with only the new
`f2_s01`/`f2_s02` test bodies present:

```
assertion `left == right` failed: F2-S01 after 3 bytes
  left: (1, 0)
 right: (1, 3)
```

Exit code 101. This is the expected-red receipt (`f2-expected-red.txt`), not final
evidence. It proves the byte total was zero before the fix and that the new assertion
would have caught it. No design alternative was needed; no `M19` stop.

Predicted registration (125 lib + 8 new = 133; 17 contract; 33 process = 183) was
confirmed from the actual libtest inventory before freezing.
