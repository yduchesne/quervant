# 04 — HA, recovery, scaling and cluster lifecycle

**Status:** D1, D2, D4 and D5 approved architectural direction.

## Coordinator HA and etcd

Multiple Coordinators; exactly one active leader elected via etcd lease, with monotonic leadership term and **transactionally fenced** control-plane writes. A process-local leader flag is not authority. etcd stores durable index/routing definitions, desired placement, writer allocation records, operation intents, cluster identity and revisioned metadata; ephemeral membership/readiness observations are lease- and node-incarnation-bound. etcd does **not** store committed shard generations.

On failover: read a consistent etcd snapshot; recover desired topology and incomplete operations; reconcile ObjectStore installed ownership and generation; re-observe node readiness; resume idempotent transitions; defer elective balancing. Watch compaction/revision gaps trigger full reload; stale watch events cannot roll state backward.

etcd quorum loss: no new placement or ownership grants. Existing verified readers may serve bounded cached routing/snapshots where retention permits. Writers lose admission/publication when they cannot maintain required lease authority. Lease expiry means *suspect*, not proof that an old process stopped; ObjectStore publication fencing remains necessary.

## Search Node lifecycle and failure

Node identity is stable `node_id` plus fresh `incarnation_id` on each restart. Distinguish membership lease, generation-specific readiness and data-plane RPC health. States `REGISTERING → ACTIVE ↔ SUSPECT → LOST` and `ACTIVE → DRAINING → REMOVED`; LOST does not prove process termination.

Reader failure: route to surviving READY replica for required snapshot, otherwise mark shard read-unavailable; replacement bootstraps verified committed state from ObjectStore, never from another node's mutable cache. Writer failure: allocate/install new fenced ownership, recover authoritative committed generation and operation dedup state, then admit writes. `ACCEPTED` may be lost; `DURABLE` cannot. Degraded availability is operation- and consistency-specific, not a single Boolean.

Failure domains are administrator-labeled region/zone/rack/host constraints. Recovery prioritizes first queryable replica and safe writer, then target replica count/diversity. Bootstrap has per-node and cluster concurrency, memory, disk and ObjectStore bandwidth caps. Graceful drain activates readers before release and transfers writer through fenced cutover. A cold cache never proves READY without verification.

## Scaling and rebalancing

Three dimensions: add readers for query concurrency, distribute one writer per logical shard for aggregate ingestion throughput, grow ObjectStore for durable storage. Adding nodes **does not** change shard count or document routing; write parallelism is bounded by the number of independently active logical shard writers. Read-hot, write-hot and storage-hot shards need distinct remedies. Reader replica scaling is policy-bounded with minimum/maximum and cooldowns; v0.2 need not implement predictive autoscaling. Writer moves are conservative, hysteresis-controlled and fenced.

Eligibility/hard resource constraints precede scoring. Deterministic tie-breaks, failure-domain anti-affinity, movement budgets, bootstrap concurrency and recovery priority prevent storms and churn. Explicit capacity admission for index creation and degraded states when constraints cannot be met. Online shard split/merge/repartitioning deferred, with versioned routing reserved.

## Index and cluster lifecycle

Version **metadata format**, **routing topology** and **placement revision** independently. Index lifecycle target: `CREATING → PROVISIONING → PROVISIONED → ACTIVE → DELETING → DELETED`, with explicit FAILED/recoverable operation state. The approved D04-P1/P2 scope ends at PROVISIONED (all initial shard pointers confirmed); ACTIVE, physical deletion and broader operational transitions require later work. ACTIVE is lifecycle, not perpetual full availability. Preserve the metadata-only unprovisioned deletion branch before provisioning admission.

[D05](D05-SEARCH-NODE-ARCHITECTURE.md) specifies the initial static cluster budget partition and the one-way Active transition. Each shard needs one eligible physical writer and at least one matching verified reader, including the explicit Empty case. Keep repairing a missing second replica. The transition records observed eligibility and cannot replace checks at use time.

Creation: validate schema/shard count/placement; allocate immutable index ID; persist topology; initialize authoritative shard publication state; provision writer/readers; transition ACTIVE after required readiness. Every step idempotent across Coordinator failover.

D04-P1 operational note (implemented): `Creating -> Provisioning -> Provisioned` is driven by the current lease-fenced Coordinator. `begin_provisioning` freezes schema/routing and installs the zero-bit progress record; `confirm_provisioning_shard` requires the exact initial ObjectStore pointer and atomically creates only missing explicit allocation/recovery domains and its own bit; `finish_provisioning` requires the complete bitmap, every domain and every pointer before one lifecycle transition. A submitted transaction whose reply is lost is `AmbiguousWrite`; a later explicit call reconciles from persisted state (an unchanged prior state is not asserted as a definitive abort). Corrupt metadata, a missing/non-initial pointer or a closed gate is a typed failure and never a repair invitation. `Provisioning`/`Provisioned` are not readiness, activation, grants or publication; D04-P2 owns pointer creation and cross-store resume, D04-D/H own grants and recovery, and D14 owns controlled restore/quarantine.

Deletion: mark DELETING, reject new admission, fence writers, drain queries and pins under explicit policy, safely GC objects, preserve deletion tombstone and never reuse index ID. Deletion tombstones must survive metadata restoration or ambiguous restored state must be quarantined.

Cluster bootstrap is explicit and cluster-ID-bound, validates etcd metadata and ObjectStore conditional-write capabilities. Never auto-create a fresh cluster because etcd data disappeared. The implemented [D04-H recovery-generation protocol](D04-PUBLICATION-AUTHORITY.md#recovery-generation-barriers-d04-h) provides per-shard durable admission gates initialized at provisioning, closed operational phases, authoritative barriers bound to deterministic source/target recovery-operation identities, post-barrier core verification, the sole authorized allocation-domain reset, FinishRecovery and fenced admission reopening. Ordinary Coordinator/node failover does not advance recovery generation; a successor resumes the same durable operation. This is not complete disaster recovery: explicit controlled disaster recovery is still required after metadata restore, including cases where rollback is not detectable from the installed epoch. D14 owns the cluster-wide restore workflow and backup administration. Durable metadata backups required; restore follows [DR-002](06-SAFETY-PROTOCOLS.md#dr-002--catastrophic-metadata-restoration), never blindly trusts stale allocation counters or readiness.

## Upgrade compatibility and APIs

Nodes advertise protocol versions, core index formats, plan/operator capabilities and storage features. Coordinator uses them for placement; Aggregator for plan dispatch. Reject incompatible operators or formats; do not silently upgrade persisted index formats. Define bounded mixed-version windows.

Minimal admin APIs: create/get/list/delete index, update placement policy, shard status, node drain, cluster status, long-running operation status. Long-running operations have stable IDs and survive leader failover.

## Required fault-injection gates

Coordinator crash before/after etcd txn and ObjectStore CAS; concurrent leaders; lease loss; quorum partition; watch compaction; stale incarnation; writer crash pre/post commit; reader loss; ObjectStore outage; simultaneous node failures; bootstrap storm; drain; capacity exhaustion; metadata rollback; rolling version mismatch. Observe time to first READY replica, writer takeover, under-replication, unavailable shards, recovery bytes, placement churn and stale-publication rejection. Set numerical SLOs only after measured benchmarks.
