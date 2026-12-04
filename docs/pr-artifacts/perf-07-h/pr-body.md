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

## Evidence and disposition

The historical source `9009563c` passed the local and real-service campaign.
Workspace Lines coverage was 94.61% default and 94.29% all features. The
reviewer amendment strengthens test assertions and adds the compacted K1 public
probe. Its local disposition is `PERF07_H_REVIEW_FIX_VERIFICATION_PENDING`.
See `implementation-and-verification.md` for source attribution. Hosted CI
is unobserved and PERF-07-I owns performance qualification.
