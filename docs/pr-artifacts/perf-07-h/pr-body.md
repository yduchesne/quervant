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

## Local verification

The coding agent qualified `db24d6cd2d43cc12500c6ab7a11af9bca194e9be`.
All 11 H tests passed serially and in parallel. In the compacted K1 case, H
skipped 128 sort-row preparations, reducing the count from 505 to 377. The
real filesystem and RustFS probes both returned `doc-0382/r2116` followed
by `doc-0381/r2115`.

The four workspace test runs passed 2895, 2940, 2895 and 2940 tests.
Workspace Lines coverage was 94.66% default and 94.34% with all features.
The script suite passed 108/108. The three RustFS targets passed 8/8, 1/1
and 7/7. The service runner verified removal of the exact container.

## Evidence and disposition

The closeout correction separates gate results from archive member paths,
indexes focused and terminal evidence for each acceptance group, reconciles
the decision ledger and records the reviewer-fix member manifest's SHA-256.
All 347 reviewer-fix and 301 historical archive members verified.

The last focused gate finished 29 seconds before terminal QA started. The
archive contains the final disposition and timestamps. A contemporaneous
`READY_LOCAL` decision is missing from the retained evidence.

Local disposition is `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`. Hosted
CI is unobserved in this review. PERF-07-I owns performance qualification.

[Verification and receipt map](https://github.com/yduchesne/quervant/blob/dev/perf-07-h/docs/pr-artifacts/perf-07-h/review-fix-verification.md) · [Archive checksums](https://github.com/yduchesne/quervant/blob/dev/perf-07-h/docs/pr-artifacts/perf-07-h/evidence/SHA256SUMS)
