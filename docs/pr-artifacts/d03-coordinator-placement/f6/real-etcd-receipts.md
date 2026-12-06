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
| R06 | all 13 cases; original inc1 handles; scoped denials; exact V_B; mismatch boundary; tied election; original-token report. |

## M12-bounded raw TLS negatives

Each uses one fresh client, exactly one invalid TLS dimension, one first RPC, no
caller cancellation, one bounded deadline, a positive counterpart correcting only
that dimension and succeeding on the same member, unchanged full persisted image,
and preserved product/RBAC expectations.

| Case | Provenance |
|---|---|
| R06-tls-no-client | `rpc-cancelled-first` |
| R06-tls-ca | `connect-stage` |
| R06-tls-dns | `connect-stage` |
| R06-tls-untrusted | `rpc-cancelled-first` |

An earlier full-roster attempt observed `Unknown` for R06-tls-untrusted; the first
failure was preserved, and two isolated runs plus a full roster retry returned the
admissible `Cancelled` provenance. `Unknown` is not admitted by the oracle.

Archive `5c6365e0…0909c`; binary `b185e71f…cf8c8`.
