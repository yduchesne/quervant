# D02-F3 real etcd receipts (sanitized)

- etcd **v3.6.17**, official archive SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes.
- Isolated single-member process per fixture; loopback HTTPS client listener; runtime PKI
  (trusted + untrusted CA, untrusted leaf re-issued with CN `d02-writer`); real RBAC.
- Focused execution: each of the ten parents was run in its own invocation
  (`--ignored --test-threads=1`), each returning `test result: ok`. Totals across the
  ten focused logs: **25 READY, 25 REAP, 10 REAL_PASS**.
- The terminal merged-suite roster validator (`D02_REAL_ETCD_GATE_PASS parents=10 children=25`)
  was **withheld** because the readiness predicate is false (see `decisions.md`, M19).

## Child runs

- `D02_CHILD_READY case=R01 fixture=1 run=1 pid=585665 native=9664306964408827348 port=44535 version=3.6.17`
- `D02_CHILD_READY case=R02 fixture=1 run=1 pid=585818 native=13569462954882060359 port=42471 version=3.6.17`
- `D02_CHILD_READY case=R03 fixture=1 run=1 pid=585967 native=868368131562936359 port=34957 version=3.6.17`
- `D02_CHILD_READY case=R04 fixture=1 run=1 pid=586128 native=13937817824515474392 port=42831 version=3.6.17`
- `D02_CHILD_READY case=R05 fixture=1 run=1 pid=586282 native=16437952678644993462 port=44305 version=3.6.17`
- `D02_CHILD_READY case=R05 fixture=2 run=1 pid=586421 native=14222486430755845798 port=42937 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=1 run=1 pid=586575 native=16611411545419634455 port=46101 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=2 run=1 pid=586714 native=13903921096760219387 port=35145 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=3 run=1 pid=586855 native=1295437750099895681 port=46547 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=4 run=1 pid=586997 native=10161980869811982221 port=45865 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=5 run=1 pid=587131 native=12839640559563978943 port=42707 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=6 run=1 pid=587273 native=9403582595602953804 port=33519 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=7 run=1 pid=587413 native=11207737848729080215 port=40259 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=8 run=1 pid=587558 native=3110649785464639208 port=36357 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=9 run=1 pid=587698 native=9742987563175932709 port=34165 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=10 run=1 pid=587839 native=5962545274635801777 port=38117 version=3.6.17`
- `D02_CHILD_READY case=R07 fixture=1 run=1 pid=587995 native=9324179463295593027 port=46025 version=3.6.17`
- `D02_CHILD_READY case=R08 fixture=1 run=1 pid=588143 native=17275788096835078889 port=35801 version=3.6.17`
- `D02_CHILD_READY case=R08 fixture=1 run=2 pid=588283 native=17275788096835078889 port=35801 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=1 run=1 pid=588316 native=6496152614802299582 port=34409 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=2 run=1 pid=588458 native=14283066128875628862 port=36079 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=3 run=1 pid=588597 native=9680705562764299579 port=40401 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=4 run=1 pid=588738 native=8299236315329573777 port=39965 version=3.6.17`
- `D02_CHILD_READY case=R10 fixture=1 run=1 pid=588885 native=2142977708983608908 port=33473 version=3.6.17`
- `D02_CHILD_READY case=R10 fixture=1 run=2 pid=589028 native=2142977708983608908 port=33473 version=3.6.17`

## Reaps

- `D02_CHILD_REAP case=R01 fixture=1 run=1 pid=585665 native=9664306964408827348`
- `D02_CHILD_REAP case=R02 fixture=1 run=1 pid=585818 native=13569462954882060359`
- `D02_CHILD_REAP case=R03 fixture=1 run=1 pid=585967 native=868368131562936359`
- `D02_CHILD_REAP case=R04 fixture=1 run=1 pid=586128 native=13937817824515474392`
- `D02_CHILD_REAP case=R05 fixture=1 run=1 pid=586282 native=16437952678644993462`
- `D02_CHILD_REAP case=R05 fixture=2 run=1 pid=586421 native=14222486430755845798`
- `D02_CHILD_REAP case=R06 fixture=1 run=1 pid=586575 native=16611411545419634455`
- `D02_CHILD_REAP case=R06 fixture=2 run=1 pid=586714 native=13903921096760219387`
- `D02_CHILD_REAP case=R06 fixture=3 run=1 pid=586855 native=1295437750099895681`
- `D02_CHILD_REAP case=R06 fixture=4 run=1 pid=586997 native=10161980869811982221`
- `D02_CHILD_REAP case=R06 fixture=5 run=1 pid=587131 native=12839640559563978943`
- `D02_CHILD_REAP case=R06 fixture=6 run=1 pid=587273 native=9403582595602953804`
- `D02_CHILD_REAP case=R06 fixture=7 run=1 pid=587413 native=11207737848729080215`
- `D02_CHILD_REAP case=R06 fixture=8 run=1 pid=587558 native=3110649785464639208`
- `D02_CHILD_REAP case=R06 fixture=9 run=1 pid=587698 native=9742987563175932709`
- `D02_CHILD_REAP case=R06 fixture=10 run=1 pid=587839 native=5962545274635801777`
- `D02_CHILD_REAP case=R07 fixture=1 run=1 pid=587995 native=9324179463295593027`
- `D02_CHILD_REAP case=R08 fixture=1 run=1 pid=588143 native=17275788096835078889`
- `D02_CHILD_REAP case=R08 fixture=1 run=2 pid=588283 native=17275788096835078889`
- `D02_CHILD_REAP case=R09 fixture=1 run=1 pid=588316 native=6496152614802299582`
- `D02_CHILD_REAP case=R09 fixture=2 run=1 pid=588458 native=14283066128875628862`
- `D02_CHILD_REAP case=R09 fixture=3 run=1 pid=588597 native=9680705562764299579`
- `D02_CHILD_REAP case=R09 fixture=4 run=1 pid=588738 native=8299236315329573777`
- `D02_CHILD_REAP case=R10 fixture=1 run=1 pid=588885 native=2142977708983608908`
- `D02_CHILD_REAP case=R10 fixture=1 run=2 pid=589028 native=2142977708983608908`

## Parent acceptance markers

- `D02_REAL_PASS case=R01`
- `D02_REAL_PASS case=R02`
- `D02_REAL_PASS case=R03`
- `D02_REAL_PASS case=R04`
- `D02_REAL_PASS case=R05`
- `D02_REAL_PASS case=R06`
- `D02_REAL_PASS case=R07`
- `D02_REAL_PASS case=R08`
- `D02_REAL_PASS case=R09`
- `D02_REAL_PASS case=R10`

Every REAP above was produced by the checked `stop_owned` path (signal → bounded
`wait` → non-success status → `try_wait` reap → bounded drain join), never by a
successful-looking fallback.

Not established: multi-member quorum/HA/leadership, writer authority, ObjectStore,
DR-002, retention, or performance.
