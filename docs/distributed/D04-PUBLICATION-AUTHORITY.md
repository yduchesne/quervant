# D04 — Publication Authority architecture

**Status: D04-ARCH working draft.** The existing FP-002 architectural invariants remain binding. The implementation decomposition has been agreed; the unresolved design choices below require explicit maintainer approval. This document does not claim provider qualification, completed formal proof, implemented runtime behavior, or authorization to start D04-A.

## Purpose and scope

D04 establishes the sole authoritative per-shard publication boundary and fenced writer grants. D04-ARCH is a documentation-only PR in which the maintainer and architecture reviewer settle the detailed design, compatibility decisions, cross-component contracts and implementation sequence before delegating any D04 implementation.

The controlling specifications are [FP-002, GC-002 and DR-002](06-SAFETY-PROTOCOLS.md), [roles and placement](01-TOPOLOGY-PLACEMENT.md), [storage and retention](05-STORAGE-GC.md), [ingestion](02-INGESTION.md), [W0 contract review](W0-CONTRACT-REVIEW.md), and the [integration roadmap](../INTEGRATION_ROADMAP.md). The [D04 sub-PR roadmap](D04-PUBLICATION-AUTHORITY-ROADMAP.md) assigns implementation ownership. Where a detailed decision would amend an approved contract, update the affected specification explicitly in D04-ARCH rather than silently reinterpret it.

D03 and PRE-D04-TEST are merged. D04 adds no Search Node lifecycle (D05), distributed mutation admission (D06), query execution (D07), operational service deployment (D13), destructive remote GC or complete disaster recovery (D14). No runtime implementation, dependency change, CI change, storage migration, or provider certification is authorized by D04-ARCH.

## Current implementation to reuse

| Component | Existing source and contract | Implication for D04 |
|---|---|---|
| ObjectStore | [contract.rs](../../crates/quervant-objectstore/src/contract.rs), [transfer.rs](../../crates/quervant-objectstore/src/transfer.rs), [capability.rs](../../crates/quervant-objectstore/src/capability.rs) | Preserve immutable object semantics, bounded transfers, capability checks and explicit caller-owned retries. Determine whether a separate revision-bearing pointer primitive is necessary. |
| S3 adapter | [s3.rs](../../crates/quervant-objectstore/src/s3.rs), [real RustFS tests](../../crates/quervant-objectstore/tests/pr13_s3_rustfs.rs) | Existing digest-based IfMatch captures an ETag with HEAD, validates the bytes through GET and performs conditional PUT. Existing concurrent replacement tests are a starting point, not proof of the stronger FP-002 contract. |
| Standalone core publication | [publication.rs](../../crates/quervant-core/src/remote/publication.rs), [remote module](../../crates/quervant-core/src/remote/mod.rs), [CURRENT codec](../../crates/quervant-core/src/index/current.rs) | Stages immutable segments, mutation state and manifest, verifies dependencies and advances CURRENT last. Preserve standalone semantics while establishing a single distributed publication authority. |
| Coordinator and catalog | [D02 catalog contract](D02-CATALOG-TOPOLOGY.md), [D03 control-plane contract](D03-COORDINATOR-PLACEMENT.md), [driver.rs](../../crates/quervant-distributed/src/control/driver.rs) | Reuse stable shard identity, incarnation, term/lease leadership and fenced desired-state transactions. D03 does not allocate writer grants or install ObjectStore ownership. |
| Testing | [TESTING.md](../TESTING.md), [QA execution policy](../QA_EXECUTION_POLICY.md), [Distributed runner](../../tests/distributed/run.sh) | Rust executable tests, shared fixtures, actual etcd/RustFS and standard CI results; no separate qualification ledger, acceptance manifest, execution receipt or hash certification. |

## Binding architectural invariants

- Exactly one authoritative committed-generation pointer per logical shard (cluster ID, index ID, shard ID). etcd desired placement, installed ObjectStore authority and observed readiness are distinct. No competing writable CURRENT or alternate publication path.
- etcd allocates grants under fenced leadership. ObjectStore serializes installed ownership and committed generations. There is no distributed transaction spanning these stores.
- An owner installation preserves the committed generation and strictly increases the ownership epoch within the same recovery generation. A normal publication preserves the installed owner and recovery generation.
- The Publication Authority alone has storage credentials allowing authoritative pointer transitions. A Search Node with an arbitrarily fresh storage token cannot bypass validation. Immutable dependencies are durably available and protected before publication.
- A provider conditional update must serialize against an exact revision without undetected ABA. Validate a legal transition against the same observed state that the conditional update protects. Conflict requires revalidation, never blind replay of a stale replacement image.
- An old writer may publish before a successor's installation; after installation it cannot. Lease expiry alone is not atomic ObjectStore revocation. Writers fail closed for new admission and publication on lease uncertainty.
- Recovery-generation advancement is privileged, operation-bound and monotonic. An old grant cannot cross a recovery barrier even if its epoch is numerically higher. A publication serialized before the barrier must be recovered by a post-barrier read.
- An unknown operation outcome is not success or a confirmed abort. Do not acknowledge DURABLE without authoritative confirmation. Preserve dependencies while uncertainty remains.
- Preserve standalone core behavior and its independence from cluster dependencies. No destructive remote reclamation until GC-002 is implemented and its safety prerequisites are established.

## Authority and ownership model

```text
Coordinator / etcd
  desired writer placement + fenced grant allocation
            |
            v
Publication Authority (trusted logical boundary)
  validates grant, installed owner, generation, revision,
  dependencies, retention and recovery transitions
            |
            v
ObjectStore
  sole authoritative per-shard pointer + immutable data

Search Node / core
  prepares and uploads immutable candidate dependencies
  submits a typed publication request to Publication Authority
  cannot directly update or delete the authoritative pointer
```

The Publication Authority is a logical validation boundary, not necessarily an independently deployed service. Its concrete process, API and credential ownership are design decisions below. The existing Coordinator does not become the query or indexing data path.

## Decisions to settle during D04-ARCH

These are design topics, not a test inventory or an execution checklist. Resolve them in coherent reviewed specification sections, and reconcile the affected authoritative documents. Provider-dependent assumptions remain explicit implementation prerequisites rather than being declared proven by this document.

### Storage conditional-update semantics (D04-A)

- Determine the exact observed revision/token representation, how bytes and token are obtained consistently, and whether the existing digest/ETag conditional replacement contract can be reused or needs a distinct pointer interface.
- Define initial creation, conflict, transport uncertainty, read-after-write reconciliation, monotonic logical revision and ABA prevention, including delete/recreate and restore assumptions.
- Identify the provider behaviors and supported configurations that must be tested against actual RustFS before dependent operations can be enabled. An ETag is not a content digest or automatically a monotonic version.

### Credential and service isolation (D04-B)

- Specify authority, node, reader and administrative principals and actual storage policy boundaries. Determine the key/prefix organization needed to enforce the separation.
- Account for direct PUT, conditional PUT, delete, copy, multipart and other available mutation paths, as applicable to the chosen provider and interfaces. Ensure node access cannot mutate already committed immutable dependencies.
- Decide credential distribution, rotation and trust assumptions, and how the authority API is bound to authenticated callers and fenced control-plane ownership. Test real provider authorization; a Rust type restriction alone is insufficient.

### Sole pointer and generation representation (D04-C / D04-F)

- Decide how the existing standalone CURRENT and distributed fencing-aware pointer become one logical source of truth. Specify exact namespace, record/codec version, identity, logical revision, owner and recovery fields, committed generation and manifest reference, and initialization/empty-shard semantics.
- Define valid InstallOwner, PublishGeneration, BeginRecovery and FinishRecovery transitions and typed rejection boundaries, overflow/corruption handling and compatibility behavior.
- Specify how readers recover the authoritative generation, and how standalone readers/writers retain existing behavior. No unapproved core-format migration or second authority.
- Resolve W0's competing-manifest problem: independent attempts at the same next generation must stage without immutable name collision poisoning the winner or successor. Decide attempt-scoped versus content-addressed naming, manifest addressing and compatibility. The loser must not become authoritative.
- Decide the core preparation API and separation of immutable uploads/reference validation from authority-controlled publication. Inventory direct CURRENT mutation paths, including recovery and retries, and ensure distributed mode cannot use a bypass.

### Durable grant allocation and installation (D04-D / D04-E)

- Specify grant identity, node/incarnation, shard, epoch, recovery generation, transition identity and persistent allocation records. Define monotonic allocation floors and exhaustion behavior, replay and cancellation semantics.
- Define exact etcd admission conditions and transactions, including desired writer placement, leader term/lease, current node incarnation, relevant catalog state and prior allocation. Specify authorization of publication authority operations and how stale leaders or grants are rejected.
- Define the cross-store ordering without assuming atomicity between validation in etcd and CAS in ObjectStore. Explicitly address grant allocation followed by leadership loss, grant revocation or supersession, delayed installation, concurrent installation, and ambiguous acknowledgments. State what can and cannot be guaranteed in each interleaving.
- Define recovery of outstanding grants after Coordinator failover and the relationship between allocated versus installed ownership. No node becomes active solely because a grant was allocated.

### Publication, uncertainty and immutable protection (D04-G)

- Specify the exact request identity and installed-owner checks, expected base generation/revision, dependency verification and retention/intent prerequisites.
- Define authoritative success, conflict, unavailable, ambiguous/unknown and cancellation outcomes; specify how committed-but-unacknowledged publication is recognized, including when another legal transition has since advanced the pointer.
- Decide the minimum D04 protection contract consistent with GC-002 and disabled destructive GC. The full pin/claim/deletion protocol belongs to D14, but D04 must not bypass a required protection invariant or permit a future unsafe reclamation path.
- Define safe intermediate state and the point at which publication can be enabled. D04-G cannot expose usable distributed writer publication before required recovery-generation fencing and full D04 integration are established.

### Recovery-generation barriers (D04-H)

- Specify privileged recovery-operation binding, generation advancement, state transitions, reconciliation authority, idempotent resume and exact treatment of prior-generation grants and publications.
- Separate the minimal safe barrier primitives from the full multi-shard restore, quarantine, tombstone and retention reconstruction workflow owned by D14.
- Establish the boundary with D05 writer/reader activation and D13 operational control. No premature recovery or writer-readiness claim.

### Cross-component correctness (D04-I)

- Establish the legal serialization points and failure-interleaving reasoning for FP-002. Pay particular attention to stale clients with fresh revision tokens, publication versus owner transfer, lost acknowledgments, concurrent recovery controllers and stale high-epoch grants.
- Assign component-level executable tests to the implementation PR that introduces each behavior. D04-I exercises their real etcd + RustFS composition, not incomplete component work.
- Document any model-checking or formal reasoning needed to resolve safety-critical protocol questions; use deterministic Rust tests for executable scenarios. Do not replace unresolved correctness requirements with a passing unrelated test.

## Architecture review and closure

The maintainer and architecture reviewer own design choices. Review the current implementation before finalizing contracts. For each unresolved decision, agree on the concrete approach, reconcile contradictions across the design register and identify the implementation PR that owns the necessary tests. Decisions that depend on actual provider semantics must have an explicit failure/STOP boundary; the empirical tests themselves belong to D04-A or D04-B.

D04-ARCH can be merged after the architecture decisions and roadmap are approved, the necessary normative documents are reconciled, the provider assumptions and implementation stopping points are clear, and applicable documentation CI passes. It does not mark FP-002, IG-02, IG-05, D04, GC-002 or DR-002 implemented or qualified. D04-A receives its own detailed execution plan against fresh main after this PR merges. No later implementation PR is opened until its prerequisites have been accepted and merged.

Follow the [authoring guide](../DETAILED_PR_PLAN_AUTHORING_GUIDE.md) and the executable-test policy. No separate certification artifacts are required.
