# D02 real etcd receipts (sanitized)

- etcd: **v3.6.17**, official GitHub release archive
  `etcd-v3.6.17-linux-amd64.tar.gz`, SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`,
  size `25,282,039` bytes; `etcd Version: 3.6.17` reported by the binary.
- Fixture: one isolated single-member process per case, loopback HTTPS client listener,
  loopback HTTP peer listener (test-only), unique temp data directory, runtime PKI
  (trusted CA + untrusted CA), real etcd RBAC enabled, distinct CNs
  `root`, `d02-bootstrap`, `d02-writer`, `d02-reader`, `d02-outsider`.
- Native etcd cluster id is read by root-authorized `endpoint status` and used as the
  expected physical identity; it is synthetic and per-fixture, so concrete values are not
  retained here (they are not secrets but carry no lasting meaning).
- No raw credential, PEM, DER or password content is recorded.

| Case | Observed |
|---|---|
| R01 | `open` on empty namespace → `NotInitialized`, zero catalog keys; two concurrent bootstraps → exactly one success, other `AlreadyInitialized`/`Conflict`; one `meta` record (KV version 1); repeated bootstrap `AlreadyInitialized`; `view` twice leaves meta bytes unchanged. |
| R02 | create alpha/id1/C1; five catalog records on one revision; beta/id2; rename → gamma (old view still alpha); replace schema v2 (v1 addressable); begin delete (name reserved, create conflicts); finish delete (name released, tombstone by id); recreate gamma → id3; illegal transitions rejected without increment. |
| R03 | concurrent create same name → exactly one commit, loser `NameConflict`/`Conflict`; inventory exactly five keys, C=1; serial creates → ids 2,3, C=3. |
| R04 | concurrent rename from same expected version → exactly one winner, loser `StaleEntry`/`Conflict`; no orphan old binding; reserved name refuses create; finish releases; new id reclaims. |
| R05 | all five commands replay byte-identically on an independent client with no revision/inventory change; changed command under existing op → `OperationConflict`, even after delete+recreate. |
| R06 | two-page enumeration contiguous; held view unaffected by later mutations; root compaction of the pinned revision → `SnapshotExpired`; fresh view still works. |
| R07 | reader reads; reader create reaches a denied Txn and yields `AmbiguousWrite`/`PermissionDenied` with no persisted receipt/index; outsider denied at open; wrong logical and physical identities → `WrongCluster`; `http://` rejected locally; valid writer still works afterwards. |
| R08 | after abrupt kill + restart on the same data dir, native id and meta bytes persist, ids/lifecycle/schema versions survive, exact replay allocates nothing, new index gets the next id. |
| R09 | parent-namespace sentinel blocks bootstrap; orphan catalog key blocks open and bootstrap; foreign logical id rejected; stale native identity rejected as `WrongCluster` before any write, namespace unchanged. |
| R10 | with the backend stopped, `view`/`get`/`create` fail bounded and non-cached (`Unavailable`/`Deadline`), no fabricated receipt; after restart the meta is unchanged, no attempted op receipt exists, and a fresh create succeeds. |

Cleanup: each fixture reaps its owned child and removes only its owned temporary directory.

Not established: multi-member quorum, leader election/fencing, deterministic after-commit
network loss in the real single member (scripted U22/U23 covers classification), DR,
ObjectStore, and performance.
