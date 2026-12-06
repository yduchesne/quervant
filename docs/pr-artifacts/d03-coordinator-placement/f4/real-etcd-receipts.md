# D03-F4 real etcd receipts

Pinned official etcd 3.6.17; authenticated three-member loopback fixture; `--test-threads=1`.
Archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`;
installed binary SHA-256 `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`.
Raw logs are external; no secrets or raw record dumps are committed.

## Roster

- D03: 20 `D03_MEMBER_READY`, 20 `D03_MEMBER_REAP`, 6 `D03_REAL_PASS`.
- Per parent reaps: R01=3, R02=3, R03=3, R04=5 (two restarts), R05=3, R06=3.
- Validator: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`.
- D02: 10 `D02_REAL_PASS`; `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

## Labeled transitions

| Parent | Actual proof |
|---|---|
| R01 | Concurrent bootstrap pair exactly one `Ok` + one `AlreadyInitialized`/`Conflict`; winner `Acquired1`; loser `Standby`/`Conflict` then `Standby`; exact T0/S0, T1/L1, resign L-only, T2/L2 deltas; successor exactly term2; stale admin `NotLeader`/`LeaseLost`; idle Stable no write; catalog image unchanged. |
| R02 | Configure S1–S4 and Manage S5 exact literal state deltas; exact epoch/live registration bodies with server lease IDs; deterministic writer A/readers B,C; Boot/Ready; Draining adds D; wrong tuple does not drain; matching tuple MarkDrain; release/removal; no-spare keeps C with `DrainPending`; reservations and distinct domains exact; catalog image unchanged. |
| R03 | Held loopback TCP stream plus separate scoped `ControlReader.view` through the proxy; `b.tick()` Standby; partition closes relays; partitioned A tick exactly `Unavailable`/`Deadline`/`LeaseLost`; successor exactly term2; successor preserves original state bytes; refused stale CAS; fresh owner tick Standby; `OwnedCoordinatorRun` not finished before cancel and bounded `Ok(())`; proxy stop and three reaps. |
| R04 | Actual Raft leader stop; survivors agree; reacquire exactly term2 and Stable; T2/L2 and state preserved; second survivor stop; one live child; no-quorum actual linearizable Range failure; fresh survivor-only `ControlReader` and inactive `Coordinator` both `Unavailable`/`Deadline`; old admin `NotLeader`/`LeaseLost`; restart both (new PIDs, same IDs/native/ports); recovery exactly term3; catalog/state unchanged; five reaps. |
| R05 | inc1 register/report; exact V deletion and E retention at expiry; stale tick/report `LeaseLost` with no write; inc2 registration exact epoch/live delta with new lease; stale token `StaleAssignment` no write; rev2>rev1 and inc2=2; op1–op6 receipts and schema1/schema2 descriptors re-read equal; rename keeps assignment; schema reset clears all 16 shards; tombstone; recreate gamma id2 with no implicit placement; route table exact. |
| R06 | Original A/B inc1 handles; renewals between denial groups; no re-registration; observer/coordinator/node raw permission denials leave the full `/quervant/v1/` image unchanged; attached cross-node lease renewal denied; product wrong-CA, wrong-DNS and untrusted-CN readers fail closed; outsider `PermissionDenied`; wrong CID/native `WrongCluster`; A resign L-only; B exactly term2; original inc1 handles renew; A original-token Ready8 `Changed`; V-only delta; three reaps. |

## Evidence hashes

- `f4-d03-real.log`: `92c679b0477384ecfae07cf7a205a22be48419a9995ec9b8d4d37ff4976517cd`
- `f4-d03-roster.log`: `6da652b618a062f00fb1f9d68ee6e236a3510a78f4a96373918219a753d85578`
- `f4-d02-real.log`: `81e70759e8c8a10e69b76c4716e93f93cb6a30927a484f8c95d2b5c28e7c070f`
- `f4-d02-roster.log`: `d3f42fc2f3109b934004e3b64d0adb24c8708cc16a944f6758c776cdd18d448b`
