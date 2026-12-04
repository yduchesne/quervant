# PERF-07-H implementation and verification

**PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI**. The reviewer-fix campaign
qualified TESTED `db24d6cd2d43cc12500c6ab7a11af9bca194e9be` with no narrow
source repair; `review-fix-verification.md` maps A01–A15 to the focused and
terminal receipts. Hosted CI is unobserved.

## Historical campaign

The archive qualified the assertions present in `9009563c`. It contains 301
verified files. The four workspace test runs passed 2895, 2940, 2895 and 2940
tests. QA11 measured Lines 94.61%, Regions 94.84% and Functions 89.37%.
QA12 measured Lines 94.29%, Regions 94.59% and Functions 89.20%. The QA10
receipt shows a pass. The previously reported first failure, cause and cleanup
remain unverified. T04/T05/T06 passed 8/1/7. Each public lifecycle recorded
40 successful searches, 360 checked hits, 36 token checks and one stale-token
rejection. The service reported provider pairs (1,1), (2,2), (1,1) and removed
its container. These figures belong to the historical commit.

## Reviewer amendment

B02/B03 exercise bounds allocation, validation and real live/nonmatching
long-value cases. Q01–Q04 cover response, decode, sparse, tie and duplicate
obligations. Q05/Q06 cover resource precedence, cancellation and recovery.
Q07/Q08 cover dispatch, siblings and owner-bound lifecycle replay.

The first writer commit uses the default block size. The amended tests retain
that behavior and exercise the requested size on genuine compacted output.
On the 506-live, 505-matching view a descending rank K1 query returns
`doc-0382/r2116`, followed by `doc-0381/r2115`. Q08 checks actual avoided
preparations inside the library. I01 and RF01 independently exercise the
public two-page result after their existing four-view schedule has reached
compaction. Only Q08 has the private H-disable and mechanism witnesses.

## Current-source qualification

Focused: H 11/11 serial and parallel, F/G/B 12/10/20, I01 both compacted/I01
markers, core Clippy clean on both toolchains, RF compiled/listed. Terminal:
QA07/QA09 2895 passed (0 failed, 16 ignored), QA08/QA10 2940 passed (0 failed,
107 ignored), QA01–QA06/QA13–QA15/QA17 exit 0 (QA17 108/0), QA11 Lines 94.66%
(Regions 94.90%, Functions 89.43%), QA12 Lines 94.34% (Regions 94.64%,
Functions 89.26%). Real service: T04 8/8 with generation-4 compacted probe and
RF01 40/360/36/1 pairs (1,1),(2,2),(1,1); T05 1/1; T06 7/7; session exit 0,
cleanup_failed 0, exact container absent. Hosted CI remains unobserved.
PERF-07-I owns timing and throughput qualification.
