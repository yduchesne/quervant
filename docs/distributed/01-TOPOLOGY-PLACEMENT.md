# 01 — Roles, topology, sharding and placement

**Status:** approved architectural direction; no distributed runtime implied.

## Layering

`quervant-core` is a standalone, independent single-index/single-shard engine. `quervant-objectstore` provides authoritative remote committed state with immutable segments/manifests and qualified conditional publication. `quervant-distributed` composes these capabilities without introducing etcd, routing or cluster dependencies into core.

Logical roles (may be colocated as processes without conflating authority):

| Role | Owns | Must not own |
|---|---|---|
| Coordinator | Desired topology, placement, membership, epoch allocation, reconciliation, admin lifecycle | Query data path, shard-local indexing |
| Query Aggregator | Stateless read admission, plan, routing snapshot, direct Search Node fan-out, global merge | Writers, direct index mutation, Coordinator-proxied queries |
| Indexing Coordinator | Stateless write admission, stable routing, batching, retries, per-shard results | Segment construction, publication, core mutation semantics |
| Search Node | One or more shard-local core readers and fenced writers; observed readiness | Global routing authority |
| Publication Authority | Validated, serialized shard ownership/publication transitions and recovery barriers | Query hot path or mutation indexing |
| ObjectStore | Installed ownership state, committed generation and immutable objects | Node placement |
| etcd | Durable desired state, election/leases, allocation records, retention coordination | Committed shard data |

Publication Authority is a **logical validation boundary**, initially deployable with the Coordinator control plane, not an independently required new network hop for every mutation. It must be leader-fenced, recoverable, and the only authorized path for pointer transitions. Search Nodes may upload immutable data but cannot bypass validated pointer publication. The approved [D04 security architecture](D04-PUBLICATION-AUTHORITY.md#credential-and-service-isolation-d04-b) keeps pointer-update credentials in the trusted Coordinator/Authority boundary, independently of node credentials; direct immutable uploads require provider-enforced create-only access. Provider authorization must be established by D04-B.

D04-B establishes the pinned single-instance RustFS 1.0.7 policy behavior for the canonical separate authority/data prefixes and the three application principals, using raw signed S3 probes plus independent root re-reads. The probes cover absent-key Authority copy and node metadata creation, full-canonical-key batch deletion (HTTP 200 with exactly one parsed per-key `AccessDenied` for the exact key and no `Deleted` entry, plus a root-only deletion control on a separate disposable key), stale/unconditional multipart completion with checked normal-path and best-effort unwinding abort guards, exact `s3:if-match` condition probes for the Authority CURRENT replacement (wildcard, quoted lone star, empty quoted tag, weak, unquoted and comma-separated forms are denied), and encoded/traversal paths built from the full segment filename; fixture identities and IAM secrets are OS-random and response reads are bounded to 1 MiB. The pinned provider retains standard HTTP `If-Match: *` semantics. The scoped IAM string conditions admit a single quoted nonempty tag shape; the provider's conditional write enforces equality to CURRENT's ETag. R1 requires the primary scoped wildcard PUT to return direct `403 AccessDenied` with unchanged root-observed bytes/ETag, paired with a final root wildcard PUT of the same request shape returning `200` with new bytes/ETag. Quoted lone star, empty, weak, unquoted and both comma-list raw PUT forms require direct `403`. Internally quoted malformed raw PUT permits definite `400` syntax rejection or `403`; wildcard multipart initiation permits `400`, `403` or `412`, or guarded initiation whose part fails or whose completion gets direct `403` after a successful part. Wildcard completion from a valid-token upload requires direct `403`; comma-list completion permits `400` or `403`. These permitted branches are fail-closed evidence, not observed IAM denials. Duplicate `If-Match` fields can fail before IAM and are fail-closed evidence only. D04-B does not establish runtime credential delivery, rotation, node enrollment, multi-node topology or production IAM administration; those remain later deployment and D04-C/F/G/I items.

## Logical shard identity and routing

- Stable identity: `(cluster_id, index_id, shard_id)`; fixed initial shard count per index.
- Canonical routing key defaults to stable document key; deterministic versioned hash and modulo/range mapping must be specified and tested. Document updates/deletes preserve their original shard; arbitrary routing-key changes are not ordinary mutations.
- Routing topology has an independent version; adding/removing Search Nodes changes **placement**, never document-to-shard mapping.
- Automatic resharding and cross-shard document moves are deferred. Future explicit migration requires topology versions, mutation catch-up, cutover, cursor policy and recovery.

## Authority and fencing

Separate desired assignment (etcd), installed writer authority (ObjectStore), and observed readiness (node report). One authoritative writer incarnation per shard may publish at a time, enforced by the publication pointer and [FP-002](06-SAFETY-PROTOCOLS.md#fp-002--writer-publication-fencing). etcd lease/election alone cannot fence ObjectStore writes. Ownership transitions require monotonically increasing epochs within a recovery generation. A writer-hosted reader is allowed but not required.

## Reader lifecycle

`UNASSIGNED → ASSIGNED → BOOTSTRAPPING → READY → DRAINING → RELEASED`.

- Assignment is revisioned and includes node incarnation.
- BOOTSTRAPPING obtains authoritative manifest and immutable objects from ObjectStore; verify digest and complete materialization.
- Committed READY requires the exact generation and manifest digest and the [D05 physical identity checks](D05-SEARCH-NODE-ARCHITECTURE.md#reader-lifecycle-and-placement). A separately verified Empty capability can satisfy initial placement without a manifest. Reports alone, including stale incarnation or assignment observations, cannot establish either identity.
- New replica activates before old reader drains whenever feasible; existing in-flight snapshot pins must finish or expire safely.
- No peer-to-peer mutable segment migration; local cache is disposable.
- Default desired reader count: two placements when capacity permits, subject to explicit hard anti-affinity and degraded-mode policy.

## Placement scheduler

Separate eligibility constraints from scoring and reconciliation. Hard constraints include node capability, resource capacity, supported index format, failure domain and lifecycle. Deterministic tie-breaking, movement hysteresis, bounded concurrent bootstrap and writer handoff prevent churn.

Priority: P0 recover missing safe writer; P1 restore at least one queryable replica; P2 restore target replicas and failure-domain diversity; P3 hard resource pressure; P4 balance; P5 cache locality. Only an active, etcd-fenced Coordinator leader may commit desired placement.

Writer transfer: allocate grant, install successor through Publication Authority, reconcile authoritative generation, then admit writes. Old writer may still have been executing before successor installation; its publications are rejected **after** successor authority is installed. No claim of atomic lease-expiry revocation.

## Acceptance

Stable document routing under node churn; node incarnation/revision checks; failure-domain placement; reader activate-before-drain; stale writer rejection; deterministic scheduling and no unnecessary movement after leader failover. Real provider CAS qualification and fault-injection tests are mandatory before writer failover is declared safe.
