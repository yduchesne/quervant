# PERF-07-H source identities

| Identity | Value |
| --- | --- |
| Reviewed G final head (planning basis) | `719ebcc15b3b00710ce4fa02f0348dfc61444a04` |
| Reviewed G final tree | `53c78600b4304105b551e956e41176d22c9683b3` |
| `origin/main` observed at execution | `5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47` |
| `origin/main` tree | `53c78600b4304105b551e956e41176d22c9683b3` |
| G incorporation | `5241f1b` is the merge commit of PR #142 (`dev/perf-07-g`); its tree is byte-identical to the reviewed G final tree. G is incorporated by ancestry **and** exact tree equivalence. |
| `BASE_H` | `5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47` (tree `53c78600b4304105b551e956e41176d22c9683b3`) |
| Execution branch | `dev/perf-07-h` |
| `TESTED_H` | `9009563ca8ed86cd3347820b88ba1337832c4e57` (tree `7ec2c3274b9c286ba59e9846c344f88a7389e7a3`) |
| `REVIEWED_H` | `ea0bd812d46335e2ff76a8e0de06d368aa5a36eb` (tree `a37bae989ccf33d9e5baf20469f0e719b7df9f15`) |
| `FIX_SOURCE` | `6c8faaab660b9a7bf7e5d5ff94749ea9e10f3c70` (tree `b149639041dbd9f3f7784175014a6e360f04b76e`); direct child of `REVIEWED_H` |
| `START` / `TESTED` | `db24d6cd2d43cc12500c6ab7a11af9bca194e9be` (tree `2651dd2b276355a71d06a06d2ef49f677f059216`); `FIX_SOURCE -> START` adds only the reviewer-fix plan document |
| `FINAL` | The tip commit containing only the documentation/evidence delta; its production, test, harness and Cargo inputs are byte-identical to `TESTED` (`git diff --name-status TESTED FINAL` contains only `docs/pr-artifacts/perf-07-h/**` and the H documentation passages). |
| Narrow executable repairs | None required; all focused checks passed unchanged on `START`, so `TESTED = START`. |
| Historical evidence archive | `d562af0ffe5c720a1f8f871b894d5b249fb34d36dd22c0a4e20b922adadc225a`, blob `196e9970371d3d5500a568f9b1be372342a502cb`, preserved byte-for-byte. |

## Toolchain and tool provenance

| Tool | Observed |
| --- | --- |
| pinned CI toolchain | `rustc 1.98.1 (48a229cea 2026-09-01)` / `cargo 1.98.1 (797e8a9bc 2026-08-05)` |
| MSRV | `1.85.0` (`rustup` toolchain present) |
| coverage | `cargo-llvm-cov 0.9.1` |
| Git | `git version 2.43.0` |
| service image (planned) | `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c` |

`QUERVANT_PR15I_D3C_STRATEGY` and `QUERVANT_PR15I_D3C_PREFILTER_PROFILE` were
absent for every gate.
