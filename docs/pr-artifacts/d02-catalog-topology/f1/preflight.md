# D02-F1 preflight (P0)

- `START` = `50e214881c4bc990322b346fdc2150d6c6b36f5a` (= planned START, remote head of PR #149).
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` (= accepted D01 merge, ancestor of START).
- PR #149 OPEN, draft, head `50e21488…`, base `main`. No competing commits; branch fast-forwarded no-op.
- M02 limited exception: the only untracked path is the exact previously reported
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  (`sha256 c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`,
  demonstrably untracked). It was left untouched and never staged; only explicit
  allowlisted paths were added.
- Toolchain: rustc/cargo **1.98.1**; Python 3.12.3; cargo-llvm-cov 0.9.1;
  `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1`; Linux x86_64; disk 42%.
- Vendored `PROTOC` resolved to `…/protoc-bin-vendored-linux-x86_64-3.2.0/bin/protoc`,
  `libprotoc 31.1`.
- Pinned dependency `etcd-client =0.20.0` (`raw-channel`) unchanged; no lock change.
- Core/objectstore/distributed dependency graphs captured before and after: byte-identical.
