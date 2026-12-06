# D03-F5 real etcd receipts

Pinned official etcd 3.6.17; authenticated three-member loopback; `--test-threads=1`.
Archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`;
binary SHA-256 `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`.

- D03: 20 READY / 20 REAP / 6 PASS; R04 has 5 reaps, others 3.
- D03 validator: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`.
- D02: 10 PASS; `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

| Parent | Exact proof |
|---|---|
| R01 | one Ok + one `AlreadyInitialized`/`Conflict`; winner/loser exact; T0/S0, T1/L1, resign L-only, T2/L2 deltas; idle Stable no write; catalog unchanged. |
| R02 | literal S1–S14 deltas with exact state revisions; exact E/V registrations; report phases; wrong tuple; MarkDrain; release/removal; no-spare `DrainPending`; reservations/domains; catalog unchanged. |
| R03 | held loopback stream plus scoped view; original desired-state RawRecord preserved; typed partition; term2; refused stale CAS full equality; old-handle Standby; owned run bounded join; proxy stop; three reaps. |
| R04 | exact T2/T3; authorized `coord_a` survivor-only reader+coordinator fail closed; actual no-quorum Range; exact T2/L2 and S preservation; S-only post-recovery profile2 write; five reaps. |
| R05 | exact V-expiry delta (or already-observed equality); E retained; inc2 exact E/V; rev2>rev1 and inc2=2; op1–op6 receipts and schema1/2 history; reset removes only old binding; tombstone/recreate id2; 16-shard routes; three reaps. |
| R06 | original A/B inc1 handles; exact Stable renewals with raw equality; no re-registration; scoped denials full raw equality; attached cross-node lease denial; product wrong-CA/DNS/untrusted fail closed; mismatched key raw `tls config` + product `CorruptMetadata` with raw equality; A resign L-only; B term2; original-token Ready8 exact V-only delta; three reaps. |

Hashes: `f5-d03-real.log` `8dad7270…8b0244`; roster `6da652b6…d85578`; `f5-d02-real.log` `5dcc077a…2d2d`; roster `d3f42fc2…d448b`.
