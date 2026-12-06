# D03-F2 preflight

- BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- F2 START: `b798ff86ee1e1ed905cbf5cf7aeb8ada762bd1bf` (tree `b36d0969cf855db96a16103f6eff2174a20daca6`).
- TESTED_F2: `2139217e7845dadf123067a895dfe1478e94517d` (tree `ca80a8a9bec8bbb9358e49b102d55e2c62c0ab3f`).
- Tested synthetic merge fixture: `1ca56a2c5bff2c84ff157f0e6f72dc0bb69fd0d2`, parents `[BASE, TESTED_F2]`.
- Approved continuation plan copy: SHA-256 `0fc0357e5b683502ed1c3b0439ee912ef7755f65b51532736dc6acc5622d0deb`.
- Toolchain: rustc/cargo `1.98.1`, cargo-llvm-cov `0.9.1`, Python `3.12.3`, vendored `libprotoc 31.1`.
- Pinned fixture: official etcd `3.6.17`, archive size `25282039`, SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`.
- The only foreign untracked path is `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` with the recorded SHA-256 `c286db99...e7c7`; untouched.
- Dependency graphs for core/objectstore/distributed are byte-identical to the F1 captures.
- P1 red counterexamples reproduced before edits: active renewed-TTL Conflict could restore an expired refreshed proof; report no-op expiry returned LeaseLost; zero-native Range mapped WrongCluster; stale report on an invalidated catalog survived an accepted prune; absent/Drain Release was rejected; empty Put/ValueEq were accepted.
