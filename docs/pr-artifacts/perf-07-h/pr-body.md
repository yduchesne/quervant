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

TESTED `db24d6cd2d43cc12500c6ab7a11af9bca194e9be` passed the focused, terminal
and real-service campaigns: H 11/11 serial and parallel, F/G/B 12/10/20,
workspace 2895/2940/2895/2940 with zero failures, Lines coverage 94.66% default
and 94.34% all features (Regions 94.90/94.64, Functions 89.43/89.26), QA17
108/0, and RustFS T04 8/8 (generation-4 compacted probe; pairs
(1,1),(2,2),(1,1)), T05 1/1, T06 7/7 with cleanup and exact container absence.
The compacted K1 probe yields first doc-0382/r2116 and next doc-0381/r2115.
Local disposition: `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`. Hosted CI is
unobserved and PERF-07-I owns performance qualification.
