# D03-F6 closeout real etcd receipts

> **HISTORICAL RECEIPTS — NOT CURRENT QUALIFICATION.** The figures and local receipts below apply only to the previous TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`. The new reviewer-authored source checkpoint is `f561bdde3289c8f0be2109ba46d8017805c84d4d`. Its local and hosted qualification is pending; do not infer readiness H or reuse the prior run as same-head acceptance. The reviewer cannot access the agent's local log bytes or run Rust/etcd in this environment. The original F6 plan and 220-case inventory are unchanged.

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

## Independently inspected historical hosted receipt (run 47684607573)

Actual tested merge: `d0cfb8f9da8624c17458d3ecf207e0a670be671d`. Official archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`; hosted etcd reports 3.6.17. Prior local binary hash (agent-reported) `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`. Actual historical hosted D02 validator `D02_REAL_ETCD_GATE_PASS parents=10 children=25`; D03 `D03_REAL_ETCD_GATE_PASS parents=6 members=20`. Independently reconciled 53 unique real F6 markers, 20 READY, 20 REAP, six parent successes. Exact historical positive META identity for all four TLS pairs: native=3037248179746684138, member=8750438604073451611, revision=14. Old raw outcomes Cancelled/connect-stage/connect-stage/Cancelled; actual product negatives for CA/DNS/untrusted all Unavailable. These are historical observations, not current-source receipt values.

The new source adds an eight-entry source-chain audit, explicit independent nested status denial and truncation rejection, bounded local classifier self-checks within the existing R06 parent, and defers PROVENANCE/POSITIVE until full differential equality. Same four real cases, same three product negatives, same 13 R06 markers and three reaps, no new acceptance ID or real parent. New actual chain/positive/product/marker ordering and all required current-source real receipts remain pending.
