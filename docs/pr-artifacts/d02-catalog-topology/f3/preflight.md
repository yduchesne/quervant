# D02-F3 preflight (P0)

- `START` = `546e915299f0e54d0e97762abf67e137c0e9fc48` (= planned START; PR #149 remote head), tree
  `97fa72f86bce3c044c4ad0288e29b7321db698a9`.
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` (accepted D01 merge, ancestor of START).
- PR #149 OPEN, draft, unmerged; branch `dev/distributed-d02-catalog-topology`.
- Predecessor predecessor delta `0358fb54… -> 546e9152…` is exactly eleven `f2/*.md`
  Markdown paths (evidence-only), verified by `git diff --name-status`.
- F2 tested tree re-verified: `0def0dd90fa38b2778e367195da6ab5f440b3a02`.
- M02 limited exception: the only untracked path is the pre-recorded
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  (`sha256 c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`),
  unchanged and never staged.
- Toolchain: rustc/cargo **1.98.1** (`48a229cea` / `797e8a9bc`), cargo-llvm-cov 0.9.1,
  `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1` (16 manifests), Linux x86_64, disk 42%.
- `PROTOC` = pinned `protoc-bin-vendored-linux-x86_64-3.2.0/bin/protoc`, `libprotoc 31.1`.
- Pinned etcd archive v3.6.17, SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes.
- **Production is byte-identical to START**: `catalog/{types,codec,schema,kv,store,etcd,selection,mod}.rs`,
  `lib.rs`, manifests/locks, D01, core, objectstore, workflows, scripts and docs are unchanged.
  The only modified paths are the four allowlisted test files.
- Plan hash: original `0f19fcb45236e7184a1aef4627f523424580ef9757058082c6d65c6380530ee5`; normalized copy `0f19fcb45236e7184a1aef4627f523424580ef9757058082c6d65c6380530ee5` (identical: True).
