# D03-F6 closeout real etcd receipts

Official etcd 3.6.17, authenticated three-member loopback. All six parents pass;
D03 20 READY/20 REAP/6 PASS; D02 10/25; validators exact.

| Parent | Result |
|---|---|
| R01 | PASS; bootstrap pair, repeat no-write, exact T/L deltas, term2 new lease, 3 reaps |
| R02 | PASS; exact S1–S14, E/V, report deltas/negatives, drain/no-spare, 3 reaps |
| R03 | PASS; held relay, original S, term2, old-handle Standby, refused CAS, 3 reaps |
| R04 | PASS; member/quorum loss, authorized survivor failures, recovery, 5 reaps |
| R05 | PASS; inc2, expiry, reset/remove/recreate, receipts/history, 3 reaps |
| R06 | PASS; 13 cases, 3 reaps |

## R06 TLS differential (owner-approved C12-A)

Each case: fresh client, one invalid dimension, one first Range, no caller
cancellation, shared 10s bound, correct-counterpart success with exact present
META/native/member/revision, full state equality, product negative, RBAC distinct.

| Case | Negative observation | Positive | Product |
|---|---|---|---|
| R06-tls-no-client | `rpc-cancelled-first` | observer exact-meta | n/a |
| R06-tls-ca | `connect-stage` | observer exact-meta | Unavailable |
| R06-tls-dns | `connect-stage` | observer exact-meta | Unavailable |
| R06-tls-untrusted | `rpc-cancelled-first` (Unknown admissible only for this direct first-Range case) | coord_a same-CN exact-meta | Unavailable |

The narrowly amended classifier accepts `Unknown` **only** for
`Range(GRpcStatus(Unknown))` of R06-tls-untrusted; the final run emitted
`Cancelled`. The earlier fresh-`Unknown` failure is preserved with its exact
diagnostic; its cause is `HISTORICAL_CAUSE_UNDETERMINED`. No precise
cryptographic handshake stage is claimed.
