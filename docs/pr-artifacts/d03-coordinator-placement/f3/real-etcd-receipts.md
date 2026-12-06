# D03-F3 real etcd receipts

Pinned official etcd `3.6.17` (SHA-256 `b185e71f…ecf8c8`), authenticated three-member
fixture, `--test-threads=1`. Raw logs are external; this file records safe typed
results and hashes only.

## Roster

- D03: 20 `D03_MEMBER_READY`, 20 `D03_MEMBER_REAP`, 6 `D03_REAL_PASS`.
- Per parent reaps: R01=3, R02=3, R03=3, R04=5 (two genuine restarts), R05=3, R06=3.
- D03 validator: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`.
- D02: 10 `D02_REAL_PASS`; validator `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.
- Every parent finished with both the owned task and fixture children reaped.

## Parent transitions and raw proofs

| Parent | Actual typed transitions | Raw / task proof |
|---|---|---|
| R01 | concurrent bootstrap exactly one winner; one election winner; loser Standby; idle `Stable`; `resign` → `Changed`; successor `Acquired{term=2}`; stale admin `NotLeader`/`LeaseLost` | Complete control image deltas: bootstrap writes `term=T0,state=S0` (lease 0); election writes `term=T1,leader=L1` (leader lease, term unleased); idle `Stable` writes nothing; resign deletes only `leader`; reacquire writes `term=T2,leader=L2`. D02 catalog image unchanged. |
| R02 | 4 registrations; deterministic writer 1 readers {2,3}; Bootstrapping→Ready7; `set_node_mode(2,Draining)` adds node 4; drain/release completes | No-op `configure_node` leaves the whole control image unchanged. The four report calls change only `nodes/2/live` and `nodes/3/live` (exact scope). |
| R03 | proxy partition; partitioned tick typed `Unavailable`/`Deadline`/`LeaseLost`/`LeaseUncertain` only; successor acquires higher term; valid stale CAS refused; stale admin `NotLeader`/`LeaseLost` | `OwnedCoordinatorRun` verified `!is_finished()` before cancel and joined `Ok(())` within 12s. Desired `state` image byte-equal across failover and after the refused stale CAS. |
| R04 | actual Raft leader stop; higher-term reacquire; second member stop → no quorum; both restarted; recovery | Catalog inventory image equal; `state` and `term` byte-equal across quorum loss and recovery. No-quorum proof required an actual linearizable Range failure, not an outer timeout. |
| R05 | inc1 register/report; live lease expiry removes stale assignment; inc2 same id; stale token `StaleAssignment`; rev2>rev1 and inc2=2; rename keeps assignment; schema reset; tombstone; same-name recreate id2 | Registration changes only `nodes/1/epoch` and `nodes/1/live`. Refused stale report changes nothing. D02 historical receipts and D02 raw map preserved by D03-only phases. |
| R06 | A/B inc1 placement; observer positive view; coordinator/node Put P/D negatives; attached B lease renewal denied; outsider `PermissionDenied`; wrong CID/native `WrongCluster`; TLS negatives; A resign; B `Acquired2`; same handles inc1 renew/report Ready8 | Each raw denial group left the complete `/quervant/v1/` image unchanged (exact scope). Attached lease ID/TTL observed before the denied renewal. Observer empty grant accepted only with TTL 15..30 or denied. |

## Evidence hashes

- `f3-d03-real.log`: `4a7009aca675056b99a66cf7116dbe204309220673be6136cb37eb4edf6f3632`
- `f3-d03-roster.log`: `6da652b618a062f00fb1f9d68ee6e236a3510a78f4a96373918219a753d85578`
- `f3-d02-real.log`: `4507eff270b8a7020e2f1102f1826c331023c2479c1884d6b267b66fe2772549`
- `f3-d02-roster.log`: `d3f42fc2f3109b934004e3b64d0adb24c8708cc16a944f6758c776cdd18d448b`
