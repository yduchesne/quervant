# D03 — Coordinator HA, membership and deterministic desired placement

**Status:** implemented and merged in D03; metadata-only. D03 is a roadmap work-package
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

### Liveness versus fatal failure

The autonomous `run` loop continues on recoverable conditions only:
`Unavailable`, `Deadline`, `Conflict`, `SnapshotExpired`, `AmbiguousWrite`,
`LeaseUncertain`, `LeaseLost` and `NotLeader`. A conflict still preserves a
session only after a bounded, read-only exact re-observation of the same leader
(or node) proof. Every other error is fatal: the loop emits one sanitized fatal
event, drops local proof and returns the original typed error. There is no
same-operation retry, catch-up burst or endpoint rotation for identity,
permission, corruption or unsupported-format failures. `bootstrap_control`
uses exactly the first configured endpoint in that one call; a caller may issue
a new explicit bootstrap with a newly ordered endpoint set. Sticky per-operation
endpoint selection rotates only the next operation on a transport-class failure.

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
    // D04-P1 fenced provisioning metadata operations.
    pub async fn begin_provisioning(&mut self, id: IndexId, expected: EntryVersion, operation: ProvisioningOperationId) -> ControlResult<BeginOutcome>;
    pub async fn confirm_provisioning_shard<S: ObjectStore>(&mut self, id: IndexId, operation: ProvisioningOperationId, shard: u32, objects: &S) -> ControlResult<ConfirmOutcome>;
    pub async fn finish_provisioning<S: ObjectStore>(&mut self, id: IndexId, operation: ProvisioningOperationId, finish_operation: OperationId, objects: &S) -> ControlResult<FinishOutcome>;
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

All D03 control keys live under `/quervant/v1/control/`; D02 catalog records are
unchanged. The D04-P1 provisioning route additionally writes exactly the
catalog meta/index/ops/provisioning records and the two publication-domain
prefixes under `/quervant/v1/publication/{grants,recovery}/`; it never writes a
name or schema record and never asks D02 to run a mutation.

| Key | Kind | Authority |
|---|---|---|
| `term` | durable | only bootstrap/election write it |
| `state` | durable | only a term-fenced Coordinator writes it |
| `leader` | lease-bound | exact election identity (`term`,`coordinator`,`lease`) |
| `nodes/<16hex>/epoch` | durable | monotone node incarnation, node credential only |
| `nodes/<16hex>/live` | lease-bound | membership/report observations, same node credential |

All desired-state changes go through one checked successor helper: a durable
`state_rev` of `i64::MAX-1` is the last representable value, and any further
change returns `LimitExceeded` before a transaction. The write-side validator
enforces the same caps, initial-empty shape, counts and relationships as the
decoder. A persisted zero native id, logical id, coordinator/node id or
`last_writing_term` beyond the durable term is `CorruptMetadata`; a nonzero
foreign T/S record is `WrongCluster`, while other foreign observed records are
corruption. Unknown QCTL versions remain `UnsupportedFormat`.

Records use an independent `QCTL` v1 binary envelope (magic, format, kind,
big-endian body, SHA-256 trailer over a domain-separated frame). All counts are
bounded and validated before allocation; canonical arrays are numerically
sorted; decode re-encodes and compares exact bytes. Unknown format is
`UnsupportedFormat`; known malformed bytes are `CorruptMetadata`.

## Snapshot and transactions

D04-D implements durable writer-grant allocation on this same pinned-read and
leader-fenced transaction approach. `Coordinator::allocate_writer_grant` reads
the exact QPUB authority pointer read-only (512-byte limit), then takes a fresh
linearizable catalog anchor plus a D03 pinned snapshot. Admission requires a
`Provisioned` index whose complete provisioning bitmap confirms the shard and
whose frozen schema/routing equal the current entry, an exact managed desired
binding, the exact desired writer row, an Enabled profile, a live writer
advertisement and the exact durable/live incarnation. The existing durable
allocation and generation-1 `NORMAL` recovery records must be present, unleased
and generation-consistent with the pointer; any future recovery generation stays
inadmissible until D04-H extends the gate codec. An installed owner at the same
epoch must match the latest allocation, while a higher allocated but uninstalled
epoch is legal.

The latest grant is replayed without a transaction only when it exactly matches
the current writer node, incarnation, assignment revision and frozen binding.
Otherwise the checked successor of the durable high-water mark is allocated
(epoch 1 only from the exact empty value; `u64::MAX` returns `LimitExceeded` and
never wraps) and persisted together with the latest grant in one replacement of
the same canonical kind-7 key. A dedicated grant transaction route admits
exactly one unleased `Put` to that key and no delete, recovery write, pointer
write or arbitrary publication key. Its compares are the observed catalog meta,
term, desired state, leader lease, confirmed provisioning progress, target node
epoch/live, allocation and recovery gate (≤ 32 compares). Verified compare-false
is `Conflict`; a submitted transaction with a lost, malformed or expired reply is
`AmbiguousWrite` and is never resubmitted in the same invocation. Allocation never
installs an owner, writes an ObjectStore pointer, publishes data, resets a domain
or activates a writer.

D03 writer intent remains desired placement, not installed authority.
[D04-P1/P2 provisioning admission](D04-PUBLICATION-AUTHORITY.md#durable-catalog-provisioning-and-authority-initialization-d04-p1--d04-p2)
is an explicit prerequisite. D04-P1 extends the D03 Creating-only managed
binding to Creating, Provisioning and Provisioned (implemented), preserving
otherwise valid assignments across those transitions; deleting/deleted bindings
are removed and schema/routing checks are preserved. Grants and publication
require Provisioned, existing durable allocation metadata and a matching explicit
NORMAL recovery gate initialized by D04-P1/P2; D04-H extends the gate with
operational recovery phases. D04-E owns owner installation.

### D04-P1 provisioning transaction route

A separate discriminated transaction shape is admitted only for `Begin`,
per-shard `Progress` and `Finish`. Its validator accepts only the prescribed
catalog/provisioning/grant/recovery keys and writes for that variant (≤ 96
comparisons; four writes for Begin, at most three for Progress/Finish; 256-byte
keys; 65,536-byte values; 256 KiB aggregate input), and every provisioning write
is durable and unleased. The ordinary three-write control transaction and its
control-only key policy are unchanged. The production etcd adapter and the
deterministic MVCC fixture implement the same route.

`Begin` and `Finish` write the incremented catalog meta and the affected index
entry, so the Coordinator credential needs write access to exactly
`/quervant/v1/catalog/{meta,indexes,ops,provisioning}` and
`/quervant/v1/publication/{grants,recovery}`; it still cannot write catalog
names, schemas or unrelated publication keys. No node credential receives those
writes. Real RBAC denial is covered by the provisioning fixture suite.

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

### Strict proof time and post-submit ambiguity

Every operation uses the tighter of its 10 s absolute budget, the existing
lease proof `valid_until`, and (for a conflict re-observation) one additional
second. A renewal proof is computed from the monotonic timestamp *before* the
renewal request, not from the response time; a verified TTL of 4 s therefore
yields only a 1 s local proof, and a TTL of 30 s is clamped to 12 s. Stable and
Renewed results are never published after that proof expires. A no-op or pure
read after the bound returns `Deadline`; an applied mutation whose final
publication check crosses the bound returns `AmbiguousWrite`, and no committed
event is emitted. Verified compare-false remains `Conflict` and is never
retried in the same operation. An active scheduler conflict re-observes the
leader using the refreshed session and the tighter `D' = min(op, old proof,
new proof)`, so a short renewed TTL is never restored after expiry. Post-submit errors, malformed or foreign replies
and late acknowledgements are conservative ambiguities; state is reconciled by
a fresh read on the next operation.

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

A recovered accepted report prunes reports that no longer reference a current
managed catalog binding, a current assignment token or an applicable reader
role/format; a no-op or invalid report preserves the complete live record,
including stale rows. Empty values are not admitted as known records, and a
zero native/revision range reply is `Unavailable` while a nonzero foreign native
is `WrongCluster`.

Reader observations are contextual: an exact live report is exposed only when
the managed catalog binding is still current, the durable epoch and live
incarnation both equal the assignment incarnation, and the configured and
advertised roles plus core format permit a reader. An invalidated catalog
binding, an old incarnation or a missing role/format yields `NotObserved`, not a
stale ready claim; a draining member remains observable until an exact
`Released`. A live node that never observed an assignment may acknowledge an
exact `Drain` with `Released`; this is a V-only observational release, never
`Released` while `Assign`, and D05 must establish physical release safety before
relying on it. The healthy-reader diagnostic counts only an exact eligible live
`Assign` reader, so a new incarnation cannot make an old row look healthy.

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

Run `bash tests/distributed/run.sh` for ordinary Distributed Rust tests and real etcd integration, or `bash tests/etcd/run.sh` for the real suites alone. The same required CI job runs both the D02 authenticated single-member and D03 authenticated three-member integration targets. The assertions in the Rust suites and their fixtures are the acceptance mechanism; no separate qualification ledger or log validator is required.

The control tests cover exact independent command and reply outcomes (including pre-submit and post-submit ambiguity), guard races and stale leadership, pinned catalog reads and compaction, bounded deadlines and proof ownership, typed admission and counter limits, report pruning and placement constraints, and structured telemetry. The real scenarios verify atomic bootstrap, concurrent election/resignation, exact raw control-state transitions, original node incarnation/report continuity, schema/tombstone reconciliation, client-path partition and automatic failover, actual Raft leader/quorum loss and restart recovery, and scoped mTLS/RBAC with wrong-cluster rejection. Fixtures assert native identities, bounded waits and owned process/task cleanup.

These tests establish observed metadata/control-plane outcomes, not physical writer or reader readiness or stop. See [testing policy](../TESTING.md) for executable test organization and commands.

## Not in D03

No publication pointer/owner epoch, real writer grant, manifest/generation
validation, query-readiness, physical shard start/stop, destructive cleanup,
pin/GC, DR restore, mutable capacity, elective rebalance, watch API, tenant
authorization or public admin RPC. D04 may only start after D03 is merged and PRE-D04-TEST is accepted.
