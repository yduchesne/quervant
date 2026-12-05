# D02-F2 preflight (P0)

- `START` = `ec08d149b1dd04b7f79e0aebe79e91a847798b71` (planned START; PR #149 remote head), tree `c8032ff7…`.
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` (= accepted D01 merge, ancestor of START).
- PR #149 OPEN, draft, base `main`. Fast-forward no-op; no competing source commits.
- `81fbe18c…` -> `ec08d149…` is exactly nine `f1/*.md` artifacts (F1 evidence-only), confirmed by
  `git diff --name-status --no-renames`.
- M02 limited exception: only untracked path is the pre-recorded
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`,
  `sha256 c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7` (unchanged), left
  untouched and never staged.
- Toolchain: rustc/cargo **1.98.1**, Python 3.12.3, cargo-llvm-cov 0.9.1,
  `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1`, Linux x86_64.
- `PROTOC` resolved to the pinned `protoc-bin-vendored-linux-x86_64-3.2.0/bin/protoc`
  (`libprotoc 31.1`); pinned `etcd-client =0.20.0` (`raw-channel`), no lock/manifest change.
- No dependency/graph change; six dependency graphs are identical to START.
