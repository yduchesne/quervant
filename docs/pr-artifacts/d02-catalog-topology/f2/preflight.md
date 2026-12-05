# D02-F2 preflight (P0)

- `START` = `ec08d149b1dd04b7f79e0aebe79e91a847798b71` (planned START; PR #149 remote head at inspection), tree `c8032ff7…`.
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` (accepted D01 merge, ancestor of START).
- PR #149 OPEN, draft, base `main`; fast-forward no-op; no competing source commits.
- F1 evidence-only delta (`81fbe18c…` -> `ec08d149…`) is exactly nine `f1/*.md` files.
- M02 limited exception: the only untracked path is the pre-recorded
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  (`sha256 c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`),
  unchanged, never staged.
- Toolchain: rustc/cargo **1.98.1**, Python 3.12.3, cargo-llvm-cov 0.9.1,
  `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1` (16 manifests), Linux x86_64.
- `PROTOC` resolves to the pinned `protoc-bin-vendored-linux-x86_64-3.2.0`
  (`libprotoc 31.1`); pinned `etcd-client =0.20.0` (`raw-channel`).
- Dependency inputs (`Cargo.lock` and every manifest) are byte-identical to START;
  no new dependency. Integration tests use the crate's regular `etcd-client`/`tonic`
  dependencies directly, so the raw MVCC oracle required no manifest change.
- Pinned etcd archive: v3.6.17 linux-amd64, SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes.
