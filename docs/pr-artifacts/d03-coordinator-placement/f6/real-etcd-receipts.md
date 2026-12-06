# D03-F6 real etcd receipts

Pinned official etcd 3.6.17; authenticated three-member loopback.
D03 20 READY/20 REAP/6 PASS; D02 10 PASS/25 children; validators exact.

| Parent | Proof |
|---|---|
| R01 | exact bootstrap pair, repeated no-write, T0/S0/T1/L1/T2/L2 deltas, term2/new lease, Standby/Stable. |
| R02 | exact S1–S14, exact E/V, exact B/C/D report deltas, negatives, drain/removal/no-spare. |
| R03 | held relay/scoped view, full original S, typed partition, exact successor, old-handle NotLeader/Standby, refused CAS equality. |
| R04 | full original S, term2 proof, authorized survivor-only failures, no-quorum Range, recovery, five reaps. |
| R05 | inc2 E/V, V-expiry, rev/inc, op1–op6 receipts, reset/remove/recreate id2, routes. |
| R06 | original inc1 handles, typed TLS, scoped denials, V_B equality, mismatch boundary, tied election, original-token report. |

Archive `5c6365e0…0909c`; binary `b185e71f…cf8c8`.
