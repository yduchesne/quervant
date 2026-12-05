# D02 dependency audit

Direct addition (Distributed only):

```toml
etcd-client = { version = "=0.20.0", default-features = false, features = ["raw-channel"] }
```

- Upstream `etcd-client` v0.20.0, `MIT OR Apache-2.0`, resolved from crates.io.
- Lock change is **purely additive**: exactly one new package record plus the new edge
  in `quervant-distributed`. Every pre-existing package key/version/source/checksum is
  retained; no package was removed or version-changed.
- Transitive packages (`http 1.5.0`, `prost`, `tokio`, `tokio-stream`, `tonic`,
  `tonic-build`, `tonic-prost`, `tonic-prost-build`, `tower`, `tower-service`) were
  already present; no second Tonic/Prost/TLS runtime is introduced.
- `raw-channel` enables `Client::from_channel`; TLS is provided by the existing D01
  `tonic/tls-ring` feature and `ClientTlsMaterial`. No new TLS stack, no ambient roots.
- Upstream retry is disabled for this configuration: `caller.rs` bypasses retry when
  refresh is off / no credentials, so catalog operations never auto-retry.
- Vendored `protoc-bin-vendored 3.2.0` (already present) is exported as `PROTOC` before
  Distributed/workspace builds; resolved path reports `libprotoc 31.1` on linux-x86_64.
- Standalone `quervant-core` and `quervant-objectstore` normal/build dependency graphs
  are identical to BASE (verified against a detached BASE worktree, normalized paths).
