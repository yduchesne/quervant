# D03 — Coordinator HA, membership and deterministic desired placement

**Status:** implemented in `quervant-distributed::control`; local and hosted
qualification pending independent review and merge. D03 is a roadmap work-package
ID, not a PR number.

D03 is a **trusted embedded Coordinator control-plane library**, not a service
binary. It provides a durable leadership term, lease-fenced desired state,
per-node incarnations, a read-only observation view and a deterministic sticky
scheduler. It does **not** provide a gRPC method, HTTP endpoint, query routing,
indexing, ObjectStore operation, publication pointer, owner epoch, physical
shard lifecycle, file download, destructive cleanup, pin/GC or disaster
recovery. Those belong to D04/D05/D13/D14.

## Authority and boundaries

- **Etcd is authoritative for control metadata, not for committed segment data.**
- The catalog (`catalog`, D02) owns stable cluster/index/shard identity, schema
  and fixed routing. D03 never changes D02 records; it only reads them through
  the crate-private, read-only `control_admit`/`control_index_at` bridge.
- D03 owns one durable **desired-state** record. Only a Coordinator holding the
  current elected term can write it, and every write is one atomic etcd
  transaction guarded by the exact catalog meta, term, state, leader lease and
  node epoch/live observations it read.
- A node agent may write only its own durable incarnation and live record
  through the validated registration/report protocol.
- A **writer intent is desired placement, not a writer grant, permission or
  fence.** D04 must validate term/assignment/incarnation and install the FP-002
  publication pointer; D05 must verify manifests/generations and perform true
  activation and drain. D03 cannot prove a process has stopped because its
  lease expired.
- **Node membership and reported readiness are typed observations, not attested
  data-plane readiness.** There is no `is_query_ready` or `is_writer_authorized`
  API.
- D03 does not auto-bootstrap. An operator must initialize D02 first and then
  explicitly call `bootstrap_control`.

## Trust model

Operator and node credentials are provisioned out of band and are assumed
non-compromised. Etcd RBAC is enforced in addition to the trusted embedded API.
The numeric `CoordinatorId` is not cryptographically bound to a credential.
There is no Byzantine-coordinator or malicious-root protection, no tenant
authorization and no public admin RPC. D03 does not claim recovery from a
catastrophic etcd rollback; D14 owns restoration.

## Public surface

```rust,ignore
pub struct ControlEndpoints { /* 1..=3 EtcdCatalogConfig */ }

pub async fn bootstrap_control(endpoints: ControlEndpoints) -> ControlResult<()>;

pub struct ControlReader { /* private */ }
impl ControlReader {
    pub fn new(endpoints: ControlEndpoints) -> Self;
    pub async fn view(&mut self) -> ControlResult<ControlView>;
}

pub struct Coordinator { /* private */ }
impl Coordinator {
    pub fn new(endpoints: ControlEndpoints, id: CoordinatorId) -> Self;
    pub async fn tick(&mut self) -> ControlResult<CoordinatorTick>;
    pub async fn run(&mut self, cancel: CancellationToken) -> ControlResult<()>;
    pub async fn configure_node(&mut self, profile: NodeProfile) -> ControlResult<ChangeOutcome>;
    pub async fn set_node_mode(&mut self, id: NodeId, mode: NodeMode) -> ControlResult<ChangeOutcome>;
    pub async fn manage_index(&mut self, id: IndexId, policy: PlacementPolicy) -> ControlResult<ChangeOutcome>;
    pub async fn resign(&mut self) -> ControlResult<ChangeOutcome>;
}

pub struct NodeAgent { /* private */ }
impl NodeAgent {
    pub fn new(endpoints: ControlEndpoints, id: NodeId, advert: Advertisement) -> Self;
    pub async fn tick(&mut self) -> ControlResult<NodeTick>;
    pub async fn report(&mut self, report: ReportRequest) -> ControlResult<ChangeOutcome>;
    pub async fn leave(&mut self) -> ControlResult<ChangeOutcome>;
}
```

`ControlView` is an immutable read-only snapshot with the admitted D02
`CatalogView`, term counter, optional leader observation, desired-state
revision/last writing term, node observations and managed-index placements with
ordered diagnostics. It exposes raw desired intent and explicit
`catalog_current`/observation state. It has no mutation, query-readiness or
writer-grant method.

## Persisted layout

All keys live under `/quervant/v1/control/`; D02 `/quervant/v1/catalog/` is
unchanged.

| Key | Kind | Authority |
|---|---|---|
| `term` | durable | only bootstrap/election write it |
| `state` | durable | only a term-fenced Coordinator writes it |
| `leader` | lease-bound | exact election identity (`term`,`coordinator`,`lease`) |
| `nodes/<16hex>/epoch` | durable | monotone node incarnation, node credential only |
| `nodes/<16hex>/live` | lease-bound | membership/report observations, same node credential |

Records use an independent `QCTL` v1 binary envelope (magic, format, kind,
big-endian body, SHA-256 trailer over a domain-separated frame). All counts are
bounded and validated before allocation; canonical arrays are numerically
sorted; decode re-encodes and compares exact bytes. Unknown format is
`UnsupportedFormat`; known malformed bytes are `CorruptMetadata`.

## Snapshot and transactions

Every operation takes one fresh linearizable D02 catalog anchor and pins all
dependent reads to that exact revision. There are **no watches and no cache**;
each tick reloads actual persisted state, so compaction returns a typed
`SnapshotExpired` and the next tick reloads.

Desired writes use one ordered compare set: catalog meta (mod+value), term
(mod+value), state (mod+value), leader (mod+value+lease or absence), then each
configured node's epoch (mod or absence) and live (mod+lease or absence) in
ascending node-id order. A new profile additionally reads its unconfigured
epoch/live keys at the same revision and guards their absence. A successful
write is exactly one state `Put` with `state_rev+1` and the active term; no-op
or stable states never increment the revision.

A submitted transaction is never retried. A verified false compare is
`Conflict`; any error/late/malformed/foreign response after submission is
`AmbiguousWrite`; the next tick reconciles from freshly persisted state. The
backend returns a sanitized reply and every response header must carry a
nonzero exact native id and positive revision.

Leases: grant requests 15 s, accept a server TTL in `15..=30`, and compute a
local `valid_until` from the monotonic timestamp **before** the grant/renew
start, minus a 3 s safety margin. Renewal requires the initially consumed stream
identity plus one explicit keep-alive request and one verified response header;
the returned keeper alone is not accepted as proof. No production code revokes
leases: explicit `resign`/`leave` delete only the exact owned key and let the
lease expire.

## Deterministic placement

The scheduler is pure and deterministic (no clocks, randomness or hash order).
It enforces hard role/format/live/draining/resource/failure-domain/bootstrap
constraints before scoring with the ascending tuple
`(used reader+writer slots, used memory, used disk, node id)`. Priorities:

1. `P-2` catalog invalidation: remove a non-`Creating` managed index or reset
   the whole binding on a schema change (fixed routing mismatch is corruption).
2. `P-1` invalid membership / released drain, plus bounded replacement
   cancellation.
3. `P0` missing or draining writer intent.
4. `P1` restore a shard's first reader placement.
5. `P2` restore the target reader count.
6. `P3` graceful reader replacement: the old reader is marked `Drain` only after
   the replacement reports the matching generation/digest tuple; reservations
   are retained until an exact `Released` report or membership loss.

Exactly one transition is committed per successful step (except whole-index
metadata cleanup/reset). There is **no elective balancing, cache locality or
predictive scaling**, and a new lower-scored node or a term change does not move
existing placements.

## Bounded admission

Conservative first control-plane deployment bounds:

- at most **16** configured nodes and **16** managed indexes;
- at most **128** managed logical shards in total;
- **1 or 2** desired readers per shard (default 2), with at most 3 reader rows
  including a retiring replacement;
- reader/writer/bootstrap slots `0..=32`; resource units `1..=4096`.

Managing an entire index beyond the shard bound returns `LimitExceeded` and never
truncates or splits an index. D02 still supports 1024 shards/index and more
metadata entries. A capacity-short cluster accepts the desired policy and
reports degraded/pending diagnostics rather than ready. No unbounded scans.

## Operations

Deployment configuration: explicit 1–3 normalized `https://host:port` endpoints,
equal logical/native cluster identity, unique endpoints, each with its own
explicit CA/identity/DNS. Etcd RBAC should grant coordinators read on the
catalog/control prefixes and exact readwrite on `term`/`state`/`leader`; node
credentials should read both prefixes and write only their own epoch/live keys;
the bootstrap credential may write only the control prefix.

Operator sequence:

1. Initialize D02 explicitly (separate D02 bootstrap).
2. Explicitly `bootstrap_control`.
3. `configure_node` immutable profiles (mode starts `Enabled`).
4. `manage_index` immutable index IDs with a placement policy.
5. Drive `Coordinator::tick` + admin calls from an owned handle, or call `run`
   with a cancellation token for autonomous reconciliation.
6. Drive `NodeAgent::tick`/`report` from the node; no detached heartbeat.

There is no actual node daemon, service binary or RPC integration in D03. D05
and D13 wire trusted operations to services with authenticated principal
binding.

## Verification

Ordinary unit tests run with the package; the real suite is `#[ignore]`d and is
selected by `bash tests/etcd/run.sh` (pinned official etcd v3.6.17). The same
required `etcd-catalog` job now runs both the D02 single-member suite and the D03
authenticated **three-member** suite, then validates each roster independently.
D03 prints `D03_MEMBER_READY`/`D03_MEMBER_REAP` receipts (20 checked member runs
across 6 parents, including two genuine restarts) and the validator prints
`D03_REAL_ETCD_GATE_PASS parents=6 members=20`. The D02 markers and validator
are unchanged.

D03 acceptance covers: atomic explicit bootstrap; concurrent election and
resignation; stale term/lease rejection; node registration/renewal/reporting and
incarnation replacement; schema/reset and tombstone reconciliation; resource,
failure-domain and bootstrap budgets; client-path partition with automatic
failover; actual Raft leader loss, quorum loss and restart recovery; and real
mTLS/RBAC negative matrix with wrong-cluster rejection.

## Not in D03

No publication pointer/owner epoch, real writer grant, manifest/generation
validation, query-readiness, physical shard start/stop, destructive cleanup,
pin/GC, DR restore, mutable capacity, elective rebalance, watch API, tenant
authorization or public admin RPC. D04 may only start after D03 is accepted and
merged.
