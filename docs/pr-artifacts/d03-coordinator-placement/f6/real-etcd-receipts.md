# D03-F6 real etcd receipts

Pinned official etcd 3.6.17; authenticated three-member loopback; `--test-threads=1`.
Archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`;
binary SHA-256 `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`.

- D03: 20 READY / 20 REAP / 6 PASS; R04 five reaps, others three.
- D02: 10 PASS / 25 children.
- Validators: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`, `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

| Parent | Exact proof |
|---|---|
| R01 | concurrent bootstrap exactly one winner and one `AlreadyInitialized`/`Conflict`; repeated bootstrap full no-write; T0/S0, T1/L1, resign L-only, T2/L2 deltas; successor term2/new lease; loser Standby/Stable; catalog unchanged. |
| R02 | exact S1–S14 literals; exact E/V registration; exact B/C/D report V deltas and duplicate/digest/lower/early-release no-write negatives; wrong tuple, MarkDrain, release/removal, no-spare; reservations/domains; catalog unchanged. |
| R03 | held relay + scoped view; full original S record; typed partition; successor term2/coordinator/lease/version; immediate old-handle NotLeader; restore Standby; full refused-CAS equality; owned join; three reaps. |
| R04 | full original S across term2; bounded term proof; authorized survivor-only reader/coordinator fail closed; no-quorum Range; recovery; five reaps. |
| R05 | exact inc2 E/V and V-expiry delta; rev2>rev1/inc2=2; op1–op6 receipts and schema1/2 history; reset/remove/recreate id2; 16-shard routes; three reaps. |
| R06 | original inc1 handles; exact typed TLS transport; V_A/S/V_B write denials; exact V_B read; wrong logical/native cluster; attached lease denial; mismatched-key raw `tls config` + product `CorruptMetadata`; A resign; B term2; original-token Ready8 V-only; three reaps. |

Hashes: `f6-d03-real.log` `1d7ecf16…04f08e3`; roster `6da652b6…d85578`; `f6-d02-real.log` `9d27a05b…6fcf86`; roster `d3f42fc2…d448b`.
