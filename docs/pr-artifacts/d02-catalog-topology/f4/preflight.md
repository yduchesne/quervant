# D02-F4 preflight (P0)

- `START` = `a3660e147d4d0fb3a3f184bb63a1290317c1486b` (= planned START; PR #149 remote head), tree
  `cb29439e720d5ded2d3ffa7dc6efcd90b0fa54df`.
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` (accepted D01 merge, ancestor of START).
- PR #149 OPEN, draft, unmerged. F3-tested -> START delta is exactly the seven
  `f3/*.md` Markdown artifacts (verified by `git diff --name-status`).
- M02 limited exception: the only untracked path is the pre-recorded
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  (`sha256 c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`),
  unchanged and never staged.
- Toolchain: rustc/cargo **1.98.1**, cargo-llvm-cov 0.9.1,
  `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1` (16 manifests), Linux x86_64.
- `PROTOC` = pinned `protoc-bin-vendored-linux-x86_64-3.2.0/bin/protoc`, `libprotoc 31.1`.
- Pinned etcd v3.6.17 archive SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes.

## Prior hosted failure (source evidence, captured before the fix)

Run `47487051265`, job `145571066799` (sanitized log kept outside the repo):
`D02_CHILD_REAP case=R05 fixture=1`, then `D02_REAL_PASS case=R05`, then
`D02_CHILD_REAP case=R05 fixture=2`, then `D02_REAL_ETCD_GATE_FAIL MISSING_CHILD_REAP`.
That is the deterministic marker-ordering defect F3-R02, and it is fixed here by
emitting the parent marker only after both checked reaps.

## Plan hash

original `0af800d321562fa5c7d3849545fe99d570ce28f2972135351ba1fd7e0b7fb162`; normalized copy `0af800d321562fa5c7d3849545fe99d570ce28f2972135351ba1fd7e0b7fb162` (identical: True).
