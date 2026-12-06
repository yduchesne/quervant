# D03-F1 real etcd receipts

Command: focused `cargo test --test control_etcd -- --ignored --test-threads=1`
against the pinned authenticated three-member v3.6.17 fixture, then the unchanged
`validate-control-log.py`.

- `D03_MEMBER_READY` = 20
- `D03_MEMBER_REAP` = 20
- `D03_REAL_PASS` = 6
- `D03_REAL_ETCD_GATE_PASS parents=6 members=20`
- D02 suite remains green: `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

Each parent owns a fresh three-member cluster; R04 owns exactly five member runs
(three initial plus two genuine restarts with the same native/member/port and a
different PID). The fixture now binds the expected native **and member** identity
on every raw response, uses one absolute startup/command deadline, proves the
surviving member is alive for the no-quorum Range failure, retries only
`Unavailable`/`DeadlineExceeded`/`Cancelled` transport outcomes, and joins/checks
every owned child before emitting REAP or PASS.

Corrected scenario evidence:

- R01: exact QCTL T0/S0 bodies for the actual native id, no L/E/V keys after
  bootstrap, same T/S commit revision, concurrent election, successor term.
- R02: complete P0/P1/P2 placement, exact Ready tuple, wrong-tuple no-drain, B
  MarkDrain with the preserved token, exact Released removal, no elective
  movement after re-enable, and a no-spare DrainPending case.
- R03: the stale CAS changes S seq and profile mode and guards absent E1/V1;
  after failover the scoped stale submission is false and the original S body and
  mod revision are byte-identical.
- R04: actual Raft leader loss, two-survivor agreement, term2 reacquisition,
  typed no-quorum failure on the live survivor, two restarts, term3 recovery and
  a committed configuration change.
- R05: old NodeAgent object retained; stale tick/report return LeaseLost; new
  incarnation 2; rename preserves the token; schema reset clears 16 shards;
  tombstone removal; same released name `gamma` recreated with a fresh id and
  explicit management.
- R06: coordinator/node scoped write denials, node A read of B's live record,
  actual renewal of B's attached lease with node A identity denied
  (`PermissionDenied`), TTL observation positive, observer grant outcome
  recorded, wrong native/CID, five TLS negatives, unchanged raw inventory,
  observer election failure, valid successor and higher-generation report.

No credentials, PEM or raw record values are recorded here.
