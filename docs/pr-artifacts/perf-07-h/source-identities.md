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
| `FINAL_H` | `ea0bd812d46335e2ff76a8e0de06d368aa5a36eb`, historical reviewed head; its production, test, harness and Cargo inputs are byte-identical to `TESTED_H` (`git diff --name-status TESTED_H FINAL_H` contains only `docs/pr-artifacts/perf-07-h/**` and the four documentation files). |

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
