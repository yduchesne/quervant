# D03-F6 real etcd receipts

Pinned official etcd 3.6.17; authenticated three-member loopback; D03 20 READY/20 REAP/6 PASS,
D02 10 PASS/25 children; validators `parents=6 members=20` and `parents=10 children=25`.

| Parent | Proof |
|---|---|
| R01 | exact concurrent bootstrap pair, repeated no-write, T0/S0/T1/L1/T2/L2 deltas, term2/new lease, Standby/Stable. |
| R02 | exact S1–S14, exact E/V registration, exact B/C/D report V deltas, negative duplicate/digest/lower/early-release, drain/removal/no-spare. |
| R03 | held relay + scoped view, full original S, typed partition, exact successor T/L, old-handle NotLeader/Standby, full refused-CAS equality. |
| R04 | full original S across term2, bounded term proof, authorized survivor-only failures, no-quorum Range, recovery, five reaps. |
| R05 | exact inc2 E/V and V-expiry, rev2>rev1/inc2=2, op1–op6 receipts/schema history, reset/remove/recreate id2, 16-shard routes. |
| R06 | original inc1 handles, typed TLS transport, scoped denials, exact V_B read, mismatch-key boundary, tied observer election, original-token Ready8 V-only. |

Archive `5c6365e0…0909c`; binary `b185e71f…cf8c8`.
