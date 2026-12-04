## Why

The admitted strict Keyword Top-K route prepared each matched sort row even when
a validated physical column block could not enter its full K+1 heap.

## Change

- Retain optional metered Single-only block bounds in verified column geometry.
- Bind those bounds to the existing immutable segment/field and shared rank map.
- Skip detailed sort preparation only for strictly losing blocks inside the
  existing PERF-07-F NoScores/deferred route.
- Preserve complete posting traversal, exact totals, duplicate policy, logical
  limits, cancellation, primary/binder/tail order and existing fallbacks.

## Evidence

- BASE_H: `5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47` (tree `53c78600b4304105b551e956e41176d22c9683b3`; G incorporated by ancestry and exact tree equivalence).
- TESTED_H: `9009563ca8ed86cd3347820b88ba1337832c4e57` (tree `7ec2c3274b9c286ba59e9846c344f88a7389e7a3`).
- FINAL_H: `0bdb825eb235483c67555763d5deebd9a9375c63` before this body file; the final docs/evidence tip is source-equivalent to TESTED_H.
- 11 library bodies, I01 and real RustFS RF01 pass. Main positive fixture: 384 vs 512 ordinary preparations, 128 prunes; sparse 192 vs 256; U257 128 vs 257.
- Both toolchains/feature regimes and workspace Lines coverage: 94.84% default, 94.59% all features.
- Final non-executable delta/source equivalence and archive checks: see `docs/pr-artifacts/perf-07-h/`.

## Scope and status

No new layout/format, posting seek integration, API/configuration or timing claim.
Local disposition: `PERF07_H_VERIFICATION_INCOMPLETE` because two sibling-route
subcases and parts of Q02.6/B02.6 remain documented gaps; all executed gates pass.
Hosted CI is unobserved; nothing merged.
