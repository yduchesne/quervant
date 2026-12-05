# D02-F2 real etcd receipts (sanitized)

- etcd **v3.6.17** (official archive, SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, 25,282,039 bytes).
- One isolated single-member process per fixture: loopback HTTPS client listener,
  loopback HTTP peer (test-only), unique temp data dir, runtime PKI (trusted +
  untrusted CA), real etcd RBAC (`root`, `d02-bootstrap`, `d02-writer`,
  `d02-reader`, `d02-outsider`).
- Independent `etcd-client` raw oracle asserts actual bytes + create/mod
  revision + version + lease, and typed authorization codes. No product code is
  used as the oracle. Product handles never run as root.

Counts from the executed log: **25 READY, 25 REAP, 10 REAL_PASS**.

## Child runs (actual PID/native/port)

- `D02_CHILD_READY case=R01 fixture=1 run=1 pid=547984 native=9069273345281014911 port=42605 version=3.6.17`
- `D02_CHILD_READY case=R02 fixture=1 run=1 pid=548121 native=7151425959657909851 port=43771 version=3.6.17`
- `D02_CHILD_READY case=R03 fixture=1 run=1 pid=548261 native=7560757950262914563 port=40187 version=3.6.17`
- `D02_CHILD_READY case=R04 fixture=1 run=1 pid=548406 native=10953415513699505880 port=37033 version=3.6.17`
- `D02_CHILD_READY case=R05 fixture=1 run=1 pid=548549 native=10429371363277307831 port=39623 version=3.6.17`
- `D02_CHILD_READY case=R05 fixture=2 run=1 pid=548688 native=4726199645667202112 port=33489 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=1 run=1 pid=548830 native=12674102079409269989 port=45263 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=2 run=1 pid=548972 native=8468104306702149591 port=44913 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=3 run=1 pid=549111 native=2035565033654337231 port=38499 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=4 run=1 pid=549248 native=17869825945380269782 port=43065 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=5 run=1 pid=549386 native=12953012364785736874 port=41283 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=6 run=1 pid=549527 native=12064626767739688877 port=45431 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=7 run=1 pid=549666 native=16798767479262098933 port=39279 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=8 run=1 pid=549798 native=18292283361980771231 port=38327 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=9 run=1 pid=549940 native=12199375587880888404 port=36891 version=3.6.17`
- `D02_CHILD_READY case=R06 fixture=10 run=1 pid=550080 native=15443567482782728954 port=36681 version=3.6.17`
- `D02_CHILD_READY case=R07 fixture=1 run=1 pid=550213 native=17501745957940579230 port=34219 version=3.6.17`
- `D02_CHILD_READY case=R08 fixture=1 run=1 pid=550354 native=11807046337773821326 port=43207 version=3.6.17`
- `D02_CHILD_READY case=R08 fixture=1 run=2 pid=550506 native=11807046337773821326 port=43207 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=1 run=1 pid=550520 native=14845100384625461849 port=34263 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=2 run=1 pid=550659 native=6824939322563083511 port=45465 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=3 run=1 pid=550798 native=11969905220029215654 port=37663 version=3.6.17`
- `D02_CHILD_READY case=R09 fixture=4 run=1 pid=550935 native=1270314050739492587 port=33899 version=3.6.17`
- `D02_CHILD_READY case=R10 fixture=1 run=1 pid=551076 native=4296327967765719764 port=38269 version=3.6.17`
- `D02_CHILD_READY case=R10 fixture=1 run=2 pid=551218 native=4296327967765719764 port=38269 version=3.6.17`

## Reaps

- `D02_CHILD_REAP case=R01 fixture=1 run=1 pid=547984 native=9069273345281014911`
- `D02_CHILD_REAP case=R02 fixture=1 run=1 pid=548121 native=7151425959657909851`
- `D02_CHILD_REAP case=R03 fixture=1 run=1 pid=548261 native=7560757950262914563`
- `D02_CHILD_REAP case=R04 fixture=1 run=1 pid=548406 native=10953415513699505880`
- `D02_CHILD_REAP case=R05 fixture=1 run=1 pid=548549 native=10429371363277307831`
- `D02_CHILD_REAP case=R05 fixture=2 run=1 pid=548688 native=4726199645667202112`
- `D02_CHILD_REAP case=R06 fixture=1 run=1 pid=548830 native=12674102079409269989`
- `D02_CHILD_REAP case=R06 fixture=2 run=1 pid=548972 native=8468104306702149591`
- `D02_CHILD_REAP case=R06 fixture=3 run=1 pid=549111 native=2035565033654337231`
- `D02_CHILD_REAP case=R06 fixture=4 run=1 pid=549248 native=17869825945380269782`
- `D02_CHILD_REAP case=R06 fixture=5 run=1 pid=549386 native=12953012364785736874`
- `D02_CHILD_REAP case=R06 fixture=6 run=1 pid=549527 native=12064626767739688877`
- `D02_CHILD_REAP case=R06 fixture=7 run=1 pid=549666 native=16798767479262098933`
- `D02_CHILD_REAP case=R06 fixture=8 run=1 pid=549798 native=18292283361980771231`
- `D02_CHILD_REAP case=R06 fixture=9 run=1 pid=549940 native=12199375587880888404`
- `D02_CHILD_REAP case=R06 fixture=10 run=1 pid=550080 native=15443567482782728954`
- `D02_CHILD_REAP case=R07 fixture=1 run=1 pid=550213 native=17501745957940579230`
- `D02_CHILD_REAP case=R08 fixture=1 run=1 pid=550354 native=11807046337773821326`
- `D02_CHILD_REAP case=R08 fixture=1 run=2 pid=550506 native=11807046337773821326`
- `D02_CHILD_REAP case=R09 fixture=1 run=1 pid=550520 native=14845100384625461849`
- `D02_CHILD_REAP case=R09 fixture=2 run=1 pid=550659 native=6824939322563083511`
- `D02_CHILD_REAP case=R09 fixture=3 run=1 pid=550798 native=11969905220029215654`
- `D02_CHILD_REAP case=R09 fixture=4 run=1 pid=550935 native=1270314050739492587`
- `D02_CHILD_REAP case=R10 fixture=1 run=1 pid=551076 native=4296327967765719764`
- `D02_CHILD_REAP case=R10 fixture=1 run=2 pid=551218 native=4296327967765719764`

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

## Per-parent subcase outcomes

| Case | Observed |
|---|---|
| R01 | `open` on empty → `NotInitialized`, no records; concurrent bootstrap → exactly one success; raw meta version1/create==mod/lease0 with exact CID/native/next1/C0; repeated bootstrap/open/view unchanged; reader cannot bootstrap. |
| R02 | Five records share one transaction mod revision; meta version2; independent index/name/receipt field parse; rename preserves routing/schema and releases only the old binding; schema v1 bytes retained after v2 replace; begin reserves the name; finish removes only the name; recreate → id3; no non-catalog keys. |
| R03 | Concurrent same-name create → exactly one commit (loser `NameConflict`/`Conflict`), winning records share one mod revision, replay idempotent; second round with independent handles retried exactly once → ids 1,2,3, C3/next4, 13 records. |
| R04 | Concurrent same-version rename → one winner; two ids racing one unused name → one winner, loser keeps its name; reserved name refuses create; finish releases; new id reclaims. |
| R05 | All five commands replay byte-identically with unchanged raw inventory; changed command → `OperationConflict`; delete+recreate keeps original create replay; same-op simultaneous identical create → one allocation/receipt, identical receipts. |
| R06 | Fixture 1: pages/cursor/tombstone, held-view stability, `SnapshotExpired` after compaction. Fixtures 2–10 each inject one isolated fault via root and assert `CorruptMetadata` on the affected production read/list/mutation with the full corrupt MVCC snapshot unchanged: deleted schema, malformed schema (KV1), identical schema overwrite (KV2), wrong name association (two phases), deleted index, copied index body, identical receipt overwrite (KV2), reinserted tombstone binding, wrong embedded descriptor SHA with valid QCAT. |
| R07 | Reader reads but its create/rename reach a denied Txn → `AmbiguousWrite` with the exact op id and no receipt; raw reader put and raw writer parent get/put → `PermissionDenied`; reader cannot bootstrap; outsider open → `PermissionDenied`; five negative-TLS cases (no identity, wrong CA, wrong DNS, untrusted client, mismatched key) never authenticate; wrong logical/physical → `WrongCluster`; plaintext rejected; writer still works. |
| R08 | Abrupt kill + restart on the same data dir/new PID/same native+port: full raw inventory and all MVCC metadata unchanged, roles still enforced, old view usable, exact replay allocates nothing, next create → id3. |
| R09 | A: parent sentinel blocks bootstrap unchanged; B: orphan catalog key blocks open/bootstrap unchanged; C: foreign logical/physical identity → `WrongCluster`; D: all of C's raw records copied into an independent cluster with a distinct native id → both identity expectations fail `WrongCluster`, bootstrap fails closed, copied bytes unchanged. |
| R10 | With the backend stopped, fresh view/get/create/rename/replace each fail bounded (`Unavailable`/`Deadline`) with no cached success; restart leaves the raw inventory identical, none of the attempted receipts exist, and a fresh create → id2. |

Cleanup: every fixture reaps its owned child and removes only its owned temp dir.

Not established: multi-member quorum/HA/leadership, writer authority, ObjectStore,
DR-002, retention or performance.
