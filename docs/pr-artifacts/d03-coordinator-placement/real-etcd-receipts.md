# D03 real etcd receipts (TESTED_D03 `55808edf9a01c82eca9b7aafc7920f10ddd072f2`)

Command: `bash tests/etcd/run.sh` (pinned official etcd v3.6.17; D02 first, then
D03). Exit `0`.

```
D02_REAL_ETCD_GATE_PASS parents=10 children=25
D03_REAL_ETCD_GATE_PASS parents=6 members=20
```

The D02 single-member suite and its unchanged validator ran first and passed.
The D03 suite then ran six parent tests serially, each owning a genuine
three-member mTLS/RBAC cluster. There were exactly 20 checked
`D03_MEMBER_READY` and 20 checked `D03_MEMBER_REAP` receipts, all after explicit
process reaping and bounded stderr-drain joins.

## R04 restart evidence (the only restart parent)

All three members were initially ready with the same native etcd id and distinct
member ids/ports/PIDs. The actual Raft leader and one survivor were stopped,
reaped, and later restarted on the same data directories, ports, certificates
and names. Example from the tested log:

```
D03_MEMBER_READY case=R04 member=1 run=1 pid=762079 native=12274720725259678060 member_id=14869180430390406627 port=37215 version=3.6.17
D03_MEMBER_READY case=R04 member=2 run=1 pid=762080 native=12274720725259678060 member_id=8503250263276660122 port=42321 version=3.6.17
D03_MEMBER_READY case=R04 member=3 run=1 pid=762081 native=12274720725259678060 member_id=10395994235155513130 port=40405 version=3.6.17
D03_MEMBER_REAP case=R04 member=2 run=1 pid=762080 native=12274720725259678060 member_id=8503250263276660122
D03_MEMBER_REAP case=R04 member=1 run=1 pid=762079 native=12274720725259678060 member_id=14869180430390406627
D03_MEMBER_READY case=R04 member=2 run=2 pid=762807 native=12274720725259678060 member_id=8503250263276660122 port=42321 version=3.6.17
D03_MEMBER_READY case=R04 member=1 run=2 pid=762822 native=12274720725259678060 member_id=14869180430390406627 port=37215 version=3.6.17
D03_MEMBER_REAP case=R04 member=1 run=2 pid=762822 native=12274720725259678060 member_id=14869180430390406627
D03_MEMBER_REAP case=R04 member=2 run=2 pid=762807 native=12274720725259678060 member_id=8503250263276660122
D03_MEMBER_REAP case=R04 member=3 run=1 pid=762081 native=12274720725259678060 member_id=10395994235155513130
D03_REAL_PASS case=R04
```

Restarted members kept the same native/member/port identity but had different
PIDs. The validator accepts exactly two distinct restarted ordinals (the plan's
runner contract does not hardcode which members the real leader/survivor were).

## What each parent proves beyond test names

- **R01:** two concurrent `bootstrap_control` calls produce exactly one success;
  the repeated call is `AlreadyInitialized` and writes nothing. Two coordinators
  race and exactly one acquires term 1; the loser is `Standby`/verified
  `Conflict`. T and L share the election transaction revision, S is unchanged,
  the lease has positive TTL, a stable tick does not advance state, resign
  removes only L, and the stale winner cannot mutate.
- **R02:** immutable profile repetitions are `Unchanged`; the deterministic
  writer/reader order is A/B/C; Bootstrapping then Ready is accepted; marking B
  `Draining` adds the distinct-domain spare D before any drain is considered.
- **R03:** an owned loopback relay forwards real TLS bytes. After partition the
  partitioned coordinator's active tick fails and loses its proof; a direct
  coordinator automatically acquires a higher term; a stale raw CAS using the
  captured old guards is refused and desired state is byte-identical.
- **R04:** after abrupt real Raft leader loss the survivors agree on a new
  leader, the same handle reacquires a higher term, and no desired state moves.
  With two of three members stopped, a linearizable range fails on the survivor
  and the coordinator cannot mutate. Both stopped members restart with the same
  data and identity; catalog/T/S restore exactly; a later configure proves
  recovery. Term is never reset.
- **R05:** stopping ticks lets the live lease expire; the coordinator removes the
  stale assignment. The same stable id re-registers incarnation 2; an old-token
  report is `StaleAssignment`; a fresh token reports. Rename preserves the token;
  schema replacement resets 16 shards; unprovisioned deletion removes the managed
  record; a recreated name gets a fresh id and explicit management.
- **R06:** real scoped RBAC denies coordinator writes to catalog meta and node
  epoch/live keys, node writes to term/leader/another node/meta, and outsider
  reads. Wrong native is `WrongCluster`. Five TLS negatives (missing identity,
  untrusted CA, wrong DNS, untrusted duplicate-CN leaf, mismatched key) do not
  produce an authenticated range. A root snapshot before/after the denial phase
  is byte-identical. An observer-cert coordinator cannot acquire after resign;
  a valid coordinator acquires and a valid node report commits.

No credentials, PEM, raw record values or customer data are recorded here.
