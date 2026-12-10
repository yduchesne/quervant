# D04 — Publication Authority architecture

**Status: D04-ARCH and D04 implementation merged.** All twelve implementation PRs have passed their final hosted Rust CI and are merged. The existing FP-002 architectural invariants and CR-1 through CR-3 remain binding. This document retains the approved design and historical planning rationale; see the [D04 closeout](D04-CLOSEOUT.md) for delivered scope, qualification boundaries and the D05 handoff. Completion is not unrestricted formal proof, arbitrary provider qualification or full distributed release acceptance.

## Purpose and scope

D04 establishes the sole authoritative per-shard publication boundary and fenced writer grants. D04-ARCH was a documentation-only PR in which the maintainer and architecture reviewer settled the detailed design, compatibility decisions, cross-component contracts and implementation sequence before delegating any D04 implementation.

The controlling specifications are [FP-002, GC-002 and DR-002](06-SAFETY-PROTOCOLS.md), [roles and placement](01-TOPOLOGY-PLACEMENT.md), [storage and retention](05-STORAGE-GC.md), [ingestion](02-INGESTION.md), [W0 contract review](W0-CONTRACT-REVIEW.md), and the [integration roadmap](../INTEGRATION_ROADMAP.md). The [D04 sub-PR roadmap](D04-PUBLICATION-AUTHORITY-ROADMAP.md) assigns implementation ownership. Where a detailed decision would amend an approved contract, update the affected specification explicitly in D04-ARCH rather than silently reinterpret it.

D03 and PRE-D04-TEST are merged. D04 adds no Search Node lifecycle (D05), distributed mutation admission (D06), query execution (D07), operational service deployment (D13), destructive remote GC or complete disaster recovery (D14). No runtime implementation, dependency change, CI change, storage migration, or provider certification is authorized by D04-ARCH.

## Pre-D04 implementation baseline (historical)

| Component | Existing source and contract | Implication for D04 |
|---|---|---|
| ObjectStore | [contract.rs](../../crates/quervant-objectstore/src/contract.rs), [transfer.rs](../../crates/quervant-objectstore/src/transfer.rs), [capability.rs](../../crates/quervant-objectstore/src/capability.rs) | Preserve immutable object semantics, bounded transfers, capability checks and explicit caller-owned retries. Add the approved revision-bearing conditional-update extension without changing the existing contract. |
| S3 adapter | [s3.rs](../../crates/quervant-objectstore/src/s3.rs), [real RustFS tests](../../crates/quervant-objectstore/tests/pr13_s3_rustfs.rs) | Existing digest-based IfMatch captures an ETag with HEAD, validates the bytes through GET and performs conditional PUT. Existing concurrent replacement tests are a starting point, not proof of the stronger FP-002 contract. |
| Standalone core publication | [publication.rs](../../crates/quervant-core/src/remote/publication.rs), [remote module](../../crates/quervant-core/src/remote/mod.rs), [CURRENT codec](../../crates/quervant-core/src/index/current.rs) | Stages immutable segments, mutation state and manifest, verifies dependencies and advances CURRENT last. Preserve standalone semantics while establishing a single distributed publication authority. |
| Coordinator and catalog | [D02 catalog contract](D02-CATALOG-TOPOLOGY.md), [D03 control-plane contract](D03-COORDINATOR-PLACEMENT.md), [driver.rs](../../crates/quervant-distributed/src/control/driver.rs) | Reuse stable shard identity, incarnation, term/lease leadership and fenced desired-state transactions. D03 does not allocate writer grants or install ObjectStore ownership. |
| Testing | [TESTING.md](../TESTING.md), [QA execution policy](../QA_EXECUTION_POLICY.md), [Distributed runner](../../tests/distributed/run.sh) | Rust executable tests, shared fixtures, actual etcd/RustFS and standard CI results; no separate qualification ledger, acceptance manifest, execution receipt or hash certification. |

## Binding architectural invariants

- Exactly one authoritative committed-generation pointer per logical shard (cluster ID, index ID, shard ID). etcd desired placement, installed ObjectStore authority and observed readiness are distinct. No competing writable CURRENT or alternate publication path.
- etcd allocates grants under fenced leadership, within an explicitly initialized durable allocation domain and matching NORMAL recovery gate. Missing required metadata is not authorization to bootstrap or reset. ObjectStore serializes installed ownership and committed generations. There is no distributed transaction spanning these stores.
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

## Approved design and implementation contracts

These sections capture the approved architectural directions, including the final consistency-review amendments at the end. They are not a test inventory or execution checklist. Provider-dependent assumptions remain explicit implementation prerequisites, not established guarantees.

### Storage conditional-update semantics (D04-A)

**Architecture and API contract: approved.** Actual provider support must be established by D04-A; no stronger capability is presumed from the existing standalone conditional-replacement tests.

#### Separate three identities

| Identity | Meaning |
|---|---|
| Content digest | Byte-level content identity and integrity; retain the existing ContentDigest abstraction. |
| ObjectVersion | Opaque, provider-neutral storage conditional-update token associated with the appropriate namespace and object key. For S3-compatible storage it encapsulates the ETag from the same GET response as the bytes. For the in-memory adapter it may use an internally allocated version. |
| Logical pointer revision | Durable application-level u64 counter in the FP-002 pointer record; not a provider token, digest, ownership epoch, recovery generation or committed generation. |

Retain ObjectStore as the authoritative storage system. Preserve the existing ObjectStore trait and standalone core behavior. Introduce a narrow provider-neutral ConditionalObjectStore extension trait for mutable conditional-update objects, with coherent versioned reads, atomic absent-object creation and exact-token compare-and-swap. The versioned observation contains bytes and their associated ObjectVersion. Implement the extension for the existing in-memory and S3 adapters in D04-A. No cluster dependency is introduced into ObjectStore or core.

#### Approved Rust API contract

The extension reuses the existing provider-neutral ObjectKey, ContentDescriptor, TransferLimits and ObjectStoreError types and the existing RPITIT future convention, without introducing another async abstraction or requiring dynamic dispatch.

```rust
pub trait ConditionalObjectStore: ObjectStore {
    fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> impl Future<
        Output = Result<VersionedObject, ObjectStoreError>
    > + Send;

    fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<
        Output = Result<(), ConditionalWriteError>
    > + Send;

    fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> impl Future<
        Output = Result<(), ConditionalWriteError>
    > + Send;
}

pub struct VersionedObject {
    pub bytes: Vec<u8>,
    pub version: ObjectVersion,
}

pub enum ConditionalWriteError {
    Conflict,
    Rejected(ObjectStoreError),
    OutcomeUnknown(ObjectStoreError),
}
```

ObjectVersion is opaque and equality-comparable, not ordered; application callers cannot manufacture arbitrary provider tokens. Tokens are obtained through read_versioned, bound to the observed storage namespace and object key, and must not be accepted for a different object. Storage-specific token representation remains inside the adapter. An absent read uses ObjectStoreError::NotFound. A successful read returns the exact bytes and corresponding token within the transfer bound.

create_if_absent is strict conditional creation: any existing object, including byte-identical content, is Conflict. Do not reuse the existing immutable put's AlreadyPresent result as confirmation that this conditional creation succeeded. Higher-level idempotency belongs to Publication Authority. Both write operations return Ok(()) only on confirmed application; Conflict means a definitive conditional rejection; Rejected means definitively not applied; OutcomeUnknown means possible application requiring reconciliation. Preserve content descriptor and transfer-limit checks. Never classify a potentially submitted request as definitively rejected merely because its response timed out or was cancelled. Dropping/cancelling a potentially submitted future leaves an unknown outcome for its caller even when no error value can be returned.

Add the distinct ObjectStoreCapabilities field `conditional_versioned_update: bool`, default false. Enable it only for appropriately qualified configurations; implementing the extension or advertising the older conditional_replace capability is insufficient. Unsupported configurations fail closed. Existing ObjectStore operations and their semantics remain intact; the extension adds no unconditional replacement, deletion, public arbitrary-token construction, hidden retry or automatic conflict-resolution operations.

#### Conditional-update protocol

1. Read the pointer bytes and the corresponding storage version in one coherent observation. For S3, take the ETag from the same GET response, not a separately observed HEAD.
2. Publication Authority validates the requested transition against those bytes and constructs the next legal pointer image.
3. Submit a provider-enforced atomic conditional write using exactly that observed version. Do not implicitly refresh the expected token within compare-and-swap. The successful conditional write is the linearization point.
4. A definitive conflict requires a fresh observation and semantic revalidation; never blindly retry a stale replacement image using a refreshed token.

The existing digest-based PutPrecondition::IfMatch remains unchanged for its current users. It is not, by itself, the new FP-002 exact-observation contract. An unqualified endpoint must not advertise or use the required stronger capability.

#### ABA and pointer lifetime

D04-C shall encode a durable logical pointer revision as a u64. Every successful state-changing transition advances it by exactly one using checked arithmetic; exhaustion fails closed. No-op operations do not rewrite the pointer. Ownership installation and recovery-generation advancement do not reset the revision. The authority pointer cannot be deleted and recreated during normal operation, and recovery cannot restore an older pointer image over the current authoritative pointer.

Consequently legal pointer transitions cannot recreate an earlier byte representation merely by returning other logical fields to prior values. This is an application-level invariant combined with qualified provider conditional-update semantics, not a claim that arbitrary storage objects or content-dependent ETags are intrinsically ABA-free. A provider that cannot reliably reject obsolete tokens for distinct legal pointer images is not admissible. Out-of-band pointer rollback, deletion/recreation and compromised authority credentials are not supported normal-operation transitions.

#### Write outcomes and uncertainty

The conditional write contract must distinguish confirmed application, definitive conditional conflict, definitive rejection without application, and unknown outcome after possible submission. The storage adapter performs no implicit retries; reconciliation and bounded retry policy belong to Publication Authority.

A lost response is not a confirmed abort. Re-read the authoritative pointer: an exact intended transition can establish success, while an unchanged base may remain uncertain if the original request can still complete. A different subsequent transition or unreadable pointer requires further reconciliation; a higher generation alone is not evidence that the requested operation succeeded. The precise operation identity and reconciliation rules belong to D04-E/G. Preserve dependencies and never acknowledge DURABLE without authoritative confirmation.

#### Implementation prerequisites and boundaries

D04-A owns the extension trait, storage version representation and versioned-object contract, in-memory/S3 adapter implementation, ordinary Rust conformance tests and actual RustFS tests for coherent observations, atomic absent creation, competing replacements, stale-token rejection, read-after-write visibility and uncertain response behavior. Exercise conditional updates with distinct monotonic revision-bearing values representative of legal pointer transitions. D04-C owns the actual pointer codec, revision progression, exhaustion, no-op and recovery invariants. D04-B owns provider-side access restrictions that prevent bypass, rollback or deletion by node credentials.

Do not claim provider qualification based on an ETag assumption or the prior standalone tests. If the required behavior is not established on the supported provider configuration, stop dependent work and return the architectural decision to the maintainer. D04-A does not change core or Distributed runtime behavior.

### Credential and service isolation (D04-B)

**Architecture: approved.** Storage-provider IAM must enforce the privilege boundary. Direct Search Node-to-ObjectStore immutable uploads are the approved design. The required authorization behavior of the pinned RustFS configuration remains to be established by executable tests in D04-B.

#### Principals and namespaces

Use independently scoped storage principals. These are security roles, not necessarily separate services.

| Principal | Responsibility |
|---|---|
| Storage Administrator | Infrastructure provisioning, IAM policies and credential management; outside application runtime. |
| Publication Authority | Read and conditionally create/update the authoritative pointer; create-only publication intent/history metadata; read and verify immutable dependencies. |
| Writer | Read authoritative pointers and immutable data; create new immutable objects only. |
| Reader | Read authoritative pointers and immutable data only. |

Separate authority and immutable-data key prefixes, preferably in the same bucket, provided the provider enforces the separation. Scope credentials to the applicable cluster namespace and narrower index/shard scopes where configured. The exact key grammar is owned by the D04-C/F/G1 design; there is only one authoritative pointer per logical shard. The approved D04-G amendment adds create-only authority/intents/ and authority/history/ prefixes reserved to Publication Authority; D04-B must qualify their isolation and immutability as well as the pointer/data permissions.

| Normal application operation | Authority | Writer | Reader |
|---|---|---|---|
| Read pointer | Allow | Allow | Allow |
| Strict conditional pointer creation | Allow | Deny | Deny |
| Exact-token pointer replacement | Allow | Deny | Deny |
| Delete pointer | Deny | Deny | Deny |
| Read publication intent/history metadata | Allow | Deny | Deny |
| Strict create-if-absent intent/history records | Allow | Deny | Deny |
| Overwrite or delete intent/history records | Deny | Deny | Deny |
| Read immutable dependencies | Allow | Allow | Allow |
| Atomic create-if-absent immutable objects | Deny | Allow | Deny |
| Overwrite or delete immutable objects | Deny | Deny | Deny |
| Modify IAM policies / credentials | Deny | Deny | Deny |

The trusted Authority uses the approved conditional-update API for pointer mutations; IAM credential separation alone cannot validate application-level transitions. Application principals never receive administrative credentials. Ordinary remote deletion remains disabled pending the D14 safety and authorization design; the authoritative pointer is not subject to normal GC. Administrative mutation, rollback or deletion of authority state is not a supported normal-operation transition.

#### Enforced immutable uploads

Writer credentials must permit atomic create-if-absent uploads only, enforced by the provider, not merely by the cooperative ObjectStore adapter. For S3-compatible storage this means enforcing the required If-None-Match: * precondition on the permitted immutable upload path. Ordinary unrestricted PutObject privileges do not establish immutability.

Deny unconditional creation, unconditional overwrite, conditional replacement, deletion and any copy, multipart or other available mutation route that bypasses the create-only contract. The same create-only enforcement applies to Authority's intent/history writes; separate these immutable metadata permissions from its mutable CURRENT permission. Committed immutable dependencies must remain unmodifiable even when a Writer credential holder invokes the provider API directly. A create-only credential can still attempt to occupy unused names or submit bad content: collision-resistant manifest naming, independent dependency verification and typed conflicts remain necessary in D04-F/G. This boundary protects installed authority and previously committed immutable bytes against unauthorized data-plane mutation; it is not a Byzantine execution or availability guarantee for compromised writers.

If the pinned provider cannot enforce this policy, stop dependent work and return the issue to the maintainer. A trusted staging-and-promotion service is an alternative requiring a separate architectural decision, not a preauthorized fallback. Do not substitute client-side checks for provider-side enforcement.

#### Deployment and credentials

Publication Authority is initially colocated with the trusted Coordinator control plane. Its pointer-update storage principal is distinct from Coordinator etcd credentials and from the data-plane storage principals. It uses restricted etcd access appropriate to the approved control-plane contract. Search Node processes remain outside the trusted control-plane boundary; a node hosting both reader and writer roles may hold their corresponding data-plane credentials but never Authority credentials. Rust module encapsulation is not process-level security isolation.

Credentials are externally provisioned and supplied through configuration or a suitable secret mechanism. Keep root credentials out of application components and credentials out of catalog records, grants, pointers and logs. Allow independently scoped credentials and rotation independent of writer handoff. No credential broker, STS issuance service or dynamic per-grant IAM policy management is introduced by D04.

Credential expiry or revocation is not the primary fencing mechanism. Authority credentials shared across trusted control-plane replicas do not by themselves fence stale leaders. The authenticated caller binding, leader/lease checks, grant admission and exact pointer transition protocol belong to D04-D/E/G2 and D05 as specified below. Do not assume atomic revocation across etcd and ObjectStore.

#### D04-B executable acceptance

Use the actual supported pinned RustFS configuration, isolated fixtures and separate least-privilege principals. Provision policies using administrative fixture credentials, not application runtime credentials. Exercise allowed pointer creation and CAS, pointer/data reads and immutable create-only uploads, and rejected pointer writes/deletes, unconditional or replacement data writes, copy/multipart or other available bypass routes, reader writes and unauthorized IAM operations.

Use the underlying S3 API directly for negative authorization tests so that cooperative Rust adapters cannot mask a provider-policy defect. Assert that denied operations leave authoritative and existing immutable bytes unchanged, and demonstrate positive authorized operations under the corresponding principals so that a blanket-denial or connectivity failure cannot masquerade as security enforcement. The exact policy syntax, supported API surface and principal setup belong to the D04-B execution plan and provider tests. Demonstrate coherent versioned reads of present objects and definitive NotFound for absent keys under the actual least-privilege Authority and relevant data-plane principals, not just administrative credentials. Access denial, ambiguous transport failure and malformed responses must not be converted into absence; if the provider requires narrowly scoped listing permission for this distinction, qualify it explicitly without using listing as a generation selector. Failure to establish the necessary semantics is a STOP for dependent operations. No security ledger or bespoke certification process.

### Sole pointer and generation representation (D04-C / D04-F)

**Structural architecture, pointer representation and state-transition direction: approved.** The final byte-level codec specification and detailed typed API/error contracts remain to be settled. The approved D04-G amendment below adds the intent descriptor to the committed record before D04-C implementation.

#### One remote authority; preserve standalone core

Keep standalone core's existing CURRENT v1 codec, generation-only standalone manifest names, remote publication behavior, segment format, binary manifest format and mutation-state sidecar format unchanged. Distributed shards use a distinct versioned PublicationPointer owned by quervant-distributed, replacing the standalone remote CURRENT for that shard. Do not maintain a second independently writable generation selector or upload the local core CURRENT to distributed remote storage.

The conceptual pointer contains the qualified LogicalShardId, checked monotonic pointer revision, recovery generation, normal/recovering state, bound recovery operation identity, optional installed owner and optional committed generation. InstalledOwner contains NodeId, Incarnation, OwnerEpoch and GrantId. CommittedGeneration contains the positive generation number, the existing ContentDescriptor for the manifest, the PublicationId of the operation that committed it and the ContentDescriptor of its immutable publication intent. The pointer's identity must match the expected shard. Provider storage version tokens are observations used for CAS, not persisted application pointer fields.

#### Shard namespace and immutable addressing

Use the following logical namespace shape, with canonical encodings of immutable catalog identities:

```text
quervant/v1/clusters/<cluster-id>/indexes/<index-id>/shards/<shard-ordinal>/
  authority/CURRENT
  authority/intents/g-<generation>-<publication-id>.intent
  authority/history/g-<generation>.commit
  data/index/manifests/g-<generation>-<manifest-digest>.manifest
  data/index/segments/<content-digest>.seg
  data/index/state/<content-digest>.state
```

The authority and data prefixes implement the D04-B storage authorization separation. Never derive shard roots from index names, node identities, physical etcd identity, coordinator terms, owner epochs or recovery generations. Renaming and owner transfer do not relocate immutable data.

In distributed mode, derive each remote manifest key from both the committed/candidate generation and the manifest content digest. Do not accept an arbitrary manifest key supplied by a caller. This resolves W0's competing-manifest problem: different legitimate candidates for the same next generation stage under different immutable names, while byte-identical manifests may share the same name. The authoritative pointer alone selects a winner; no rename or promotion is required. Preserve existing shard-scoped content-addressed segment and mutation-state addressing. Retain losing candidates; destructive GC is disabled. A malicious create-only credential holder can preoccupy a name with invalid bytes; verify content identity and fail closed on conflicts. This design prevents ordinary competing-attempt name collisions, not deliberate availability sabotage.

#### Approved D04-C module and typed identities

Introduce `quervant-distributed::publication` with `types.rs`, `codec.rs`, `keys.rs`, `transition.rs` and behavior-oriented Rust test modules. Reuse existing LogicalShardId, NodeId, Incarnation and ContentDescriptor. D04-C is deterministic: no ObjectStore I/O, etcd transactions or network operations.

Canonical key components are fixed-width lowercase hexadecimal: cluster ID 32 characters, index ID 16, zero-based u32 shard ordinal 8, committed generation 16, SHA-256 content digest 64. Construct keys through typed functions; no arbitrary caller-supplied authority or manifest paths.

Use distinct validated newtypes for PointerRevision, RecoveryGeneration, OwnerEpoch and CommittedGenerationId (nonzero u64), and GrantId, RecoveryOperationId and PublicationId (nonzero 128-bit identities). GrantId is the shard-scoped big-endian recovery-generation/epoch pair; RecoveryOperationId is the shard-scoped big-endian source/checked-successor-target recovery-generation pair. Validate both deterministic encodings (including their nonzero, nonwrapping components) and their relationship to the record that carries them; PublicationId remains a distinct operation identity. Reuse existing identity conventions, not interchangeable aliases between operation roles. All counters use checked arithmetic; exhaustion is a typed failure. The exact operational allocation cap, generation/epoch allocation rules and replay semantics must be reconciled with the respective allocator contracts.

The approved logical record has private validated fields:

```rust
pub struct PublicationPointer {
    shard: LogicalShardId,
    revision: PointerRevision,
    recovery_generation: RecoveryGeneration,
    state: PointerState,
    recovery_operation: Option<RecoveryOperationId>,
    owner: Option<InstalledOwner>,
    committed: Option<CommittedGeneration>,
}

pub struct InstalledOwner {
    node_id: NodeId,
    incarnation: Incarnation,
    epoch: OwnerEpoch,
    grant_id: GrantId,
}

pub struct CommittedGeneration {
    generation: CommittedGenerationId,
    manifest: ContentDescriptor,
    publication_id: PublicationId,
    intent: ContentDescriptor,
}
```

PublicationId distinguishes a publication operation from its content identity, even when different operations produce identical manifest bytes. The immutable intent descriptor binds the complete admitted operation. Preserve the complete committed descriptor, including publication identity and intent descriptor, across owner installation and recovery. Historical reconciliation uses the approved preserve-before-advance protocol below.

#### Approved QPUB codec direction

Use a canonical bounded binary QPUB v1 record (maximum 512 encoded bytes), with fixed-width integers in big-endian order and conditional fixed-width optional fields. Field order:

| Field | Encoding |
|---|---|
| Magic | 4 bytes, QPUB |
| Format version | u16, initially 1 |
| Reserved | 2 bytes, zero |
| Cluster ID | 16 bytes |
| Index ID | u64 |
| Shard ordinal | u32 |
| Pointer revision | u64 |
| Recovery generation | u64 |
| Pointer state | u8 |
| Recovery-operation presence | u8 |
| Recovery-operation identity | 16 bytes if present |
| Installed-owner presence | u8 |
| Installed owner | Fixed-width node, incarnation, epoch and grant fields if present |
| Committed-generation presence | u8 |
| Committed generation | Fixed-width generation, manifest descriptor, publication identity and intent descriptor fields if present |
| Record integrity checksum | 32-byte domain-separated SHA-256 using RustCrypto |

Reject malformed, noncanonical, truncated or trailing data, unsupported formats, unknown tags, invalid identities, inconsistent state and checksum mismatch. Do not store provider version tokens, variable-length paths, collections or unbounded fields. This checksum protects persisted product metadata; it is unrelated to test certification. Finalize exact tag values, field offsets, descriptor encoding, checksum domain and typed errors before D04-C execution; do not delegate these design choices to the coding agent.

#### Approved deterministic state machine

Initial state: pointer revision 1, recovery generation 1, NORMAL, no recovery operation, no installed owner, no committed generation. Actual data generations start at 1; initialization does not publish data.

| Operation | Required state and validation | State-changing result |
|---|---|---|
| InstallOwner | NORMAL; validated outstanding grant for exact shard and recovery generation; epoch strictly greater than installed epoch, if present | Install complete owner; increment revision once; preserve committed descriptor and recovery generation |
| PublishGeneration | NORMAL; exact installed-owner identity and recovery generation; exact expected base generation; next generation = base + 1 (or 1 when absent); validated immutable dependencies and retention protection | Install new committed descriptor, PublicationId and intent descriptor; increment revision once; preserve owner and recovery generation |
| BeginRecovery | NORMAL; privileged authorized recovery operation bound to the exact source and checked successor target generation, with its deterministic RecoveryOperationId; exact expected revision | Increment recovery generation and revision; bind operation; enter RECOVERING; clear owner; preserve committed descriptor |
| FinishRecovery | RECOVERING; same bound operation; validated reconciliation | Enter NORMAL; increment revision; preserve recovery generation and committed descriptor; leave owner absent; retain completed recovery operation identity |

All operational state-changing replacements require the exact observed revision/token. A no-op does not rewrite the pointer. During RECOVERING ordinary InstallOwner and PublishGeneration are forbidden. FinishRecovery does not activate a writer; new grants must belong to the new recovery generation. Owner epochs may restart in a new recovery generation, but pointer revision and committed generation never reset. A higher numeric epoch from an older recovery generation is stale.

D04-C pure transition functions validate relationships and construct a proposed next pointer; they do not perform authorization or persistence. ValidatedGrant and ValidatedPublication are conceptual authorization inputs, not publicly constructible evidence of operational validation. The operational authority establishes caller/leader/grant/dependency validity, and the exact conditional ObjectStore write supplies serialization. Exact method signatures, error variants and idempotent no-op behavior must be agreed before execution.

#### Core preparation, verification and local materialization (D04-F, approved)

Introduce a generic externally authorized publication mode in quervant-core, using a distinct ExternalPublicationWriter rather than a mode flag on RemoteIndexWriter. Neither the new core type nor its implementation depends on cluster identity, etcd, grants, ownership epochs, recovery generations or publication IDs. Standalone RemoteIndexWriter behavior, standalone CURRENT v1 and all existing binary data formats remain unchanged.

Extract and share private preparation, immutable upload, dependency verification and materialization primitives from the existing remote module. Do not duplicate indexing, mutation, segment construction or manifest encoding logic. The external writer cannot expose an unrestricted mutable underlying IndexWriter, write a remote CURRENT, perform an authority transition or discover an authoritative base by listing storage.

Approved conceptual core-neutral types:

```rust
pub struct RemoteGeneration {
    generation: u64,
    manifest: ContentDescriptor,
}

pub enum RemoteBaseGeneration {
    Empty,
    Committed(RemoteGeneration),
}

pub enum PreparationOutcome {
    NoChange,
    Prepared(PreparedGeneration),
}

pub struct PreparedGeneration {
    base: RemoteBaseGeneration,
    candidate: RemoteGeneration,
}
```

RemoteGeneration validates positive generation, nonzero manifest length and supported digest algorithm. Derive the immutable external manifest key from generation plus digest using the approved addressing convention; no arbitrary writer-supplied path. The prepared result identifies the exact base and candidate, not the bulk bytes or a trusted dependency inventory.

ExternalPublicationWriter opens from an explicit caller-supplied Empty or exact Committed base. Distributed validates its authority pointer and ownership before selecting this base; missing remote authority must never be silently interpreted as Empty. Core verifies and materializes the exact selected descriptor. Preserve existing schema/analyzer/format validation, bounded transfers, aggregate resource admission, cache verification and disposable private workspace semantics.

The conceptual writer API comprises open_from_base, prepare_commit, confirm_publication and close, with existing applicable mutation/flush/reader methods guarded by the external lifecycle. Precise signatures, type visibility, feature wiring and helper boundaries require detailed source-level planning.

Writer lifecycle:

- Usable: accepts ordinary core operations subject to existing contracts.
- Awaiting publication: at most one locally committed candidate; block new mutations, further preparation and other operations that could reuse/advance an unconfirmed base.
- Recovery required: after rejected, cancelled, unresolved or failed publication/preparation, discard or reopen from an externally validated authoritative base; do not reuse advanced unconfirmed local state.

Once local commit advances, synchronously mark the writer non-usable before any subsequent await, preserving the existing cancellation-safe terminal-state principle. A dropped preparation future must not leave a usable advanced writer. NoChange does not produce a publication request or remote CAS, and must not transform unconfirmed mutations into durable ones. Preserve existing mutation replay semantics.

The confirmation method matches the exact pending candidate generation and manifest descriptor. It is a local lifecycle transition, not independent evidence of remote durability or continued distributed write admission. Distributed must obtain authoritative confirmation and verify continued admission before reuse; no distributed DURABLE acknowledgment follows merely from local confirmation. Rejection, uncertainty or mismatch requires recovery rather than rebasing the local candidate onto a different authoritative generation.

Expose a reusable read-only remote-generation verification operation accepting the explicit descriptor and bounded schema/transfer/format context. Publication Authority independently fetches the content-addressed manifest, validates its identity, schema, supported format and required references, and verifies all immutable dependencies. Do not trust a writer-supplied dependency list or success flag. In external mode, each segment reference must match the canonical shard-relative index/segments/<declared-sha256>.seg key and each mutation-state reference the canonical index/state/<declared-sha256>.state key, with supported digest algorithm and exact descriptor. Reject any other reference (including local CURRENT/lock/manifest keys) before fetching or writing it. The existing Manifest decoder validates key syntax but does not by itself establish this mapping. Preserve the core's actual segment/sidecar/schema/feature and committed-state validation so the published candidate is materializable, not merely a collection of digest-matching bytes. Use bounded verified reads and checked aggregate budgets based on validated descriptors/configured limits; the existing S3 head implementation performs a whole GET bounded by provider-reported length, not caller admission. Do not use that unbounded-by-caller path on untrusted candidate dependencies. Reuse the core validation primitives; avoid duplicate indexing logic or changes to standalone semantics. This establishes integrity/format and materializability, not Byzantine correctness of document mutations.

Extract reusable explicit-generation materialization: fetch the exact immutable manifest, verify schema/dependency bounds, materialize verified mutation state and segments through the existing cache/transfer path, write the manifest under the canonical local generation-only key, and construct local CURRENT v1 last. Standalone hydration reuses the same private mechanism after reading its existing remote CURRENT, preserving its behavior and addressing. Never upload the local CURRENT in external mode; no second remote pointer, alternate discovery or fallback to another generation.

D04-F owns shared helper extraction, external writer preparation/confirmation and explicit-generation verification/materialization. D05 owns actual Search Node bootstrap, admission, activation and readiness. D04-F remains one PR initially, with three bounded implementation stages; split before handoff if detailed planning shows preparation and materialization are too large together. Required regression suites preserve standalone core and exercise exact candidate handling, two competing manifests, independent verification, bounded materialization, no-op behavior, cancellation, pending-state restrictions and absence of remote pointer mutation. No operational distributed publication is enabled in D04-F.

#### Initialization

Distinguish an absent authority pointer (uninitialized or unexpectedly missing), an explicitly initialized pointer with no committed generation, and a pointer selecting committed data. Initial owner and committed generation may be absent; do not invent a generation-zero manifest. Actual committed generations start at one. Pointer creation is explicit, authorized and strict create-if-absent. Unexpected loss of a previously initialized pointer is not permission to recreate it. The approved durable provisioning protocol below governs bootstrap admission and missing-pointer handling.

D04-C owns the new type, key grammar, canonical codec, structural invariants and pure transition logic. D04-P1/P2 own catalog provisioning admission and actual pointer initialization. D04-E/G2/H own the corresponding authorized operational CAS paths; D04-F owns core preparation and manifest addressing. No Search Node activation or destructive GC is enabled by this structural decision.

### Durable catalog provisioning and authority initialization (D04-P1 / D04-P2)

**Architecture and subdivision: approved.** Introduce two bounded prerequisite implementation PRs between D04-C and D04-D. D04-P1 establishes the catalog lifecycle and metadata transaction contract; D04-P2 implements resumable authority initialization. Finalize their exact catalog command/record encoding, transaction guards, credentials and error contracts before implementation.

#### Index lifecycle and admission

Extend the existing D02 metadata-only lifecycle with Provisioning and Provisioned, preserving existing Creating, DeletingUnprovisioned and Deleted meanings.

```text
Creating -> Provisioning -> Provisioned
    |
    +-> DeletingUnprovisioned -> Deleted
```

Creating means physical provisioning has not been authorized. Provisioning is an irreversible durable admission boundary: one or more shard pointers may already exist. Provisioned means every expected shard's initial authority pointer and explicit durable allocation/recovery domains have been established and confirmed, not that the index is active or searchable. No transition from Provisioning or Provisioned back to Creating is permitted; physical deletion is outside D04.

| Operation | Creating | Provisioning | Provisioned |
|---|---|---|---|
| Rename | Allow | Allow | Allow |
| Replace schema | Allow | Deny | Deny |
| Begin unprovisioned deletion | Allow | Deny | Deny |
| Initialize authority pointers | Deny | Allow, only under bound provisioning authorization | Deny |
| Allocate ordinary writer grants | Deny | Deny | Allow, subject to grant admission |
| Publish generations | Deny | Deny | Allow, subject to fencing |

Freeze the schema version/digest and routing definition at BeginProvisioning. Rename does not change immutable index identity or shard keys. Schema evolution after provisioning and physical deletion require separately approved later mechanisms. D03 must preserve desired placement for valid Creating, Provisioning and Provisioned bindings and remove it for deleting/deleted indexes; lifecycle advancement alone must not churn otherwise valid assignments. This is desired placement only, not a grant or readiness. D05 retains actual shard lifecycle and activation.

#### Durable progress and operations

Use one bounded durable per-index ProvisioningRecord containing index identity, validated ProvisioningOperationId, frozen schema version/digest, routing definition including shard count, and initialized-shard bitmap. Bind the record to the logical cluster/index and its authorized operation. The existing 1..=1024 shard-count bound permits at most 128 bitmap bytes; reject out-of-range/noncanonical bits. Record and progress survive Coordinator failover. Do not use an in-memory progress cache as authority.

BeginProvisioning atomically transitions Creating to Provisioning and establishes the bound durable record using the catalog's concurrency/idempotency mechanisms, fenced by current Coordinator authority. Compare exact current catalog/schema/routing state; a concurrent schema replacement or unprovisioned deletion cannot cross this boundary. Confirm the durable authorization before any ObjectStore creation.

InitializeShard, under current leader-fenced provisioning admission, reads the exact canonical authority/CURRENT and validates the shard identity and expected initial QPUB state. If its initialized bit is not set and the pointer is absent, use strict atomic create-if-absent for the initial empty pointer. On a conflict or uncertain creation response, re-read and reconcile the exact expected pointer; do not accept an arbitrary existing record, overwrite it or treat a failed read as absence. If the bit is already set and the pointer is unexpectedly absent, malformed or inconsistent, fail closed; never recreate it. After confirming the exact initial pointer, establish or confirm the following durable etcd records and the corresponding progress bit using one bounded leader-fenced per-shard transaction. Progress is monotonic. If pointer creation committed but the metadata transaction did not, a successor reconciles the present initial pointer and completes the same guarded metadata operation.

| Initial record | Required state |
|---|---|
| GrantAllocation | Full shard identity; recovery generation 1; highest allocated epoch absent; latest grant absent |
| RecoveryControl | Full shard identity; effective ordinary-admission generation 1; NORMAL gate; no recovery operation |

D04-P1 owns these minimal canonical record shapes and keys (the allocation and recovery namespaces specified below), and the typed fenced metadata transaction that establishes them alongside the progress bit. While the bit is unset, compare guarded absence or exact valid initial record values and atomically create missing initial records and set the bit. Do not overwrite unexpected values. If the bit is already set, both records and the expected initial pointer must exist and match; do not repair missing or inconsistent confirmed state by recreation. Guard the bound provisioning operation, current catalog and leadership state, prior progress and the two record observations. Reconcile uncertainty by fresh pinned observations; a committed progress bit cannot contradict the initial domains. D04-P2 drives this operation after confirming the initial pointer. No grant issuance or operational recovery is introduced by provisioning.

FinishProvisioning requires all expected initialized bits and confirmation of the complete set of expected initial pointers and initial allocation/recovery records. Atomically finalize the catalog lifecycle to Provisioned, guarded by the exact bound operation, frozen catalog binding, complete durable record and current leader proof. Do not require a transaction with one compare per shard. A repeated already-confirmed completion must not start a new provisioning operation or rewrite storage. Only a confirmed Provisioned index admits ordinary grant allocation and publication.

During Provisioning, no grant allocation, grant installation, recovery transition or generation publication may alter the initial pointer or its established initial domains. This invariant, provider-enforced pointer lifetime/no normal deletion and durable progress make crash reconciliation safe without cross-store transactions. An absent unconfirmed pointer can be created only inside the authorized never-published bootstrap window. Once confirmed, missing authority is a failure, not a bootstrap opportunity; all missing pointers of a Provisioned index fail closed. Out-of-band metadata rollback, storage deletion and restore are not ordinary bootstrap failures; block normal operations until recovery reconciliation. A lost or ambiguous etcd acknowledgment must be reconciled by fresh pinned authoritative reads, not blind replay.

#### Ownership and implementation boundaries

Keep typed catalog mutations inside the existing catalog abstraction; the Coordinator orchestrates them without gaining an unrestricted raw catalog-write API. D02 ordinary catalog receipts are historical results, not proof of current leadership or lifecycle admission. Re-observe current fenced state before acting on a replayed begin/progress/finish receipt; new mutations must compare the required control-plane guards in the same etcd transaction as the catalog/progress writes. Extend transaction caps only to the narrowly required bounded operation, rather than removing key/operation admission. Extend exact key/transaction admission and scoped etcd RBAC only for the new approved operations. Use the approved Authority credentials and strict conditional-create interface. No ordinary application deletion, schema migration, activation or full disaster recovery is introduced.

D04-P1 implements the explicit lifecycle, bounded durable progress, canonical initial allocation/recovery records, fenced begin/progress/finish metadata operations and D03 placement compatibility, with deterministic and real-etcd tests including schema/delete races, monotonic progress, replay and stale leaders. D04-P2 composes those operations with actual ObjectStore initialization and confirmation of both initial domains, including partial progress, concurrent initializers, lost response, crash between stores, missing confirmed pointer or metadata and failover tests using real etcd and RustFS. A complete metadata record without the required authoritative pointers is not successful provisioning. The exact implementation APIs and codec remain subject to detailed plan approval.

### Durable grant allocation and installation (D04-D / D04-E)

**D04-D allocation and D04-E ownership-installation architecture: approved.** Exact record/transaction APIs, codecs and the authenticated publication-caller binding remain to be finalized. D04-P1/P2 supply the approved provisioning prerequisite. Allocation does not install authority or activate a writer.

#### Grant and allocation identities

Extend the existing D03 Coordinator; do not create a separate allocator service. A WriterGrant binds the qualified LogicalShardId, RecoveryGeneration, OwnerEpoch, GrantId, NodeId, Incarnation and AssignmentRevision. Persist the relevant catalog schema and routing identities with the allocation so admission is bound to the actual catalog/placement decision. A grant is not a bearer credential.

Use one durable per-shard allocation record, logically containing the recovery generation, optional highest allocated epoch and optional latest grant. The two optional fields are both absent only in an explicitly established empty allocation domain; otherwise both are present, with the latest grant matching the high-water mark. Reuse the durable initial record and key established by D04-P1/P2; extend the record with the grant fields as necessary using the approved compatible codec contract. D04-H alone may reset an existing allocation domain after the matching authoritative recovery barrier is confirmed. Preserve the high-water mark across Coordinator restart, node departure, desired-placement removal and index-management changes. Do not lease or delete the allocation record as part of ordinary reconciliation. Historical grant records are not required for normal allocation; the current record is the source of truth for the latest allocation, not proof of installed ownership or a receipt for every historical request.

For a new eligible assignment in an initialized, reconciled recovery generation, allocate the checked successor epoch, starting at 1 only when the existing, valid allocation record explicitly represents an empty domain. OwnerEpoch admits the full nonzero u64 range; exhaustion is LimitExceeded. Never reuse an allocated epoch within its recovery generation, even if installation never occurred. Epochs can restart only after authorized recovery reconciliation, not normal allocation.

GrantId is a deterministic, shard-scoped, 16-byte identifier: big-endian recovery-generation u64 followed by big-endian owner-epoch u64. Its complete identity is (LogicalShardId, GrantId); it is not secret or globally unique without the shard. Reject inconsistent encodings. No RNG or separate grant ID allocator is needed.

#### Allocation and replay

Reconcile current desired writer placement, not an arbitrary caller-selected recipient. Require NORMAL ordinary admission (the explicit recovery gate established by D04-P1/P2, matching the pointer and allocation generation), a Provisioned index with confirmed initialized shard authority, a valid frozen catalog binding, an eligible enabled live writer node with exact current incarnation, and the exact desired assignment revision. If the latest grant matches the eligible assignment, schema/routing binding and reconciled recovery generation, return that existing valid grant without advancing the epoch or writing a new record. Changed writer, incarnation, assignment revision or other bound identity requires a higher epoch. Missing/ineligible placement rejects allocation. Coordinator failover alone does not invalidate an otherwise valid grant or consume an epoch.

Read the validated ObjectStore authority pointer and its recovery generation, then obtain a fresh linearizable catalog anchor and read the dependent etcd state at that exact pinned revision. Reuse D03 leader/lease proof, deadline and response admission semantics. A grant mutation is one bounded etcd transaction guarding at least exact catalog meta, term, leader identity/lease, desired state, target node epoch/live observations and the exact existing allocation record, plus the exact matching NORMAL ordinary-admission recovery gate. A missing record is not an admissible first-allocation condition. Compare the actual observed state, not a reconstructed subset that could hide a concurrent change. Reuse the existing exact comparison policy and extend the key classifier only as needed for the reviewed publication keys. A verified compare-false is Conflict; a potentially applied but unconfirmed mutation is AmbiguousWrite. Do not retry a submitted transaction blindly. Reconcile by fresh authoritative reads and validation in a later operation.

The ObjectStore observation cannot be compared atomically in etcd. The grant remains explicitly scoped to its observed recovery generation; D04-E must independently validate it against the current pointer at installation. Preserve allocated vs installed distinctions. A highest allocated epoch above the installed epoch is normal; a lower allocated epoch than installed in the same recovery generation, an unexpectedly missing allocation or recovery record (even with no installed owner), or mismatched/unreconciled recovery generations fails closed. Do not automatically repair allocation state by taking a maximum or silently reset it. D04-H owns authorized recovery reconciliation of allocation state/floors.

#### Namespace and ownership

Allocate under a dedicated etcd publication prefix, separate from D03's desired-state record:

```text
/quervant/v1/publication/grants/<index-id>/<shard-ordinal>
```

Use the canonical fixed-width identity encodings already approved. The record binds the full logical cluster and shard identity. Only the trusted fenced Coordinator/Publication Authority boundary may modify allocation records. Search Nodes have no allocation-write privilege. Exact key admission, persisted record encoding, read permissions and operational interfaces must be fixed in the implementation contract before handoff. No ObjectStore writes in D04-D.

#### Operational ownership installation (D04-E, approved)

Only the Coordinator initiates installation through the trusted internal Publication Authority; Search Nodes cannot self-install or submit arbitrary pointer images. The conceptual internal operation is install_owner(shard: LogicalShardId, grant_id: GrantId) -> PublicationResult<OwnershipInstallation>. The authority obtains the exact persisted grant and constructs the legal next pointer itself. Exact Rust signatures and error types are detailed-plan decisions to be approved before implementation.

For each invocation:

1. Read and validate the authoritative pointer with its exact observed ObjectVersion. Missing or inconsistent initialized authority fails closed.
2. Obtain a fresh linearizable catalog anchor and pinned etcd observations; validate active Coordinator leadership term/lease and bounded proof, Provisioned catalog state, matching explicit NORMAL ordinary-admission gate established during provisioning, frozen schema/routing binding, exact shard, latest durable allocation/grant, desired assignment revision, and enabled/live/eligible target node with exact incarnation.
3. Validate NORMAL state, matching recovery generation and the complete legal owner transition. A newly installed epoch must strictly exceed any installed epoch. Preserve the entire committed-generation descriptor, including publication identity.
4. Check the existing bounded leader proof and absolute deadline immediately before submission. Submit at most one exact-token CAS for the constructed next state. Never implicitly refresh the expected token or submit with an expired or invalid proof.
5. Confirm or reconcile the outcome using bounded read-only observations. Another CAS requires a new invocation with fresh pointer observation and complete current admission validation.

The fresh etcd observation is intentionally late, but it is not atomic with the ObjectStore CAS. A superseded grant fails subsequent admission; an installation already admitted before supersession or leadership loss may still serialize before a higher epoch is installed, provided its exact pointer token is still current. A stale leader must stop new submissions on loss of valid proof. There is no promise of instantaneous cross-store revocation. The pointer serializes installed ownership; once a higher epoch or a new recovery generation is installed, an older grant cannot install over it even with a freshly obtained token. Revalidation includes the semantic grant, not merely the storage token. An obsolete successful installation is not authorization to activate the node. Activation and local recovery belong to D05.

#### Installation idempotency and ambiguity

If the exact requested grant is already installed and passes current admission, confirm the observed ownership without rewriting the pointer or increasing its revision. A same-epoch different owner or inconsistent grant identity is corruption, not an idempotent success. A lower installed epoch permits the legal next transition only after full admission; a higher installed epoch supersedes the request; another recovery generation or RECOVERING blocks ordinary installation.

On ambiguous CAS, cancellation or a late response, use conservative D03-style proof/deadline treatment. Read-only reconciliation of the exact requested installed owner establishes the observed ownership (subject to fresh current admission/proof before returning an admissible confirmation), not the identity of the particular request that installed it. If a higher owner is installed, the requested grant is no longer current; no historical installation receipt is required. An unchanged base does not prove failure while the original request might still complete. Unreadable authority or unresolved outcome remains unavailable/unknown as appropriate. No generic blind retry loop or successful activation claim follows an uncertain result.

D04-E owns the operational integration of D04-C transition functions, D04-D durable grants and D04-A conditional storage. Deterministic fault-injection tests cover competing installations in both serialization orders, supersession, stale incarnation/leadership, fresh-token stale-grant attempts, exact idempotent confirmation, committed-data preservation, recovery-generation mismatches, missing/inconsistent state, cancellation and lost acknowledgments. Real etcd and RustFS tests exercise the actual persistence/admission boundary. No generation publication, local recovery or writer activation is introduced.

### Fenced publication, durable reconciliation and immutable protection (D04-G1 / D04-G2)

**Architecture and subdivision: approved.** D04-G1 establishes immutable publication metadata and reconciliation primitives; D04-G2 composes the operational publication protocol. Detailed codecs, Rust signatures, error taxonomy, limits and exact transport binding are reviewed before implementation. Neither PR enables public writer traffic before D04-H/I and D05 activation.

#### Typed request and admission

The conceptual PublishGenerationRequest contains LogicalShardId, RecoveryGeneration, GrantId, expected PointerRevision, exact RemoteBaseGeneration, candidate RemoteGeneration and PublicationId. The writer supplies descriptors, never a pointer image or arbitrary object path. PublicationId is stable across retries/reconciliation of the same attempt and scoped to (logical shard, candidate generation, publication ID); it is not the core mutation-batch idempotency key. Reuse of the same scoped identity with different admitted request contents is a conflict.

Require an authenticated Search Node principal bound by trusted enrollment to the exact node and incarnation. A request field, stable node identity alone or possession of a grant ID is insufficient. Reuse D01's verified mTLS leaf and role/principal authentication boundary; D04-G2 defines the transport-independent non-forgeable authorization context, while D05 establishes the actual incarnation-specific enrollment and activation mechanism before writer traffic. An obsolete process must not be able to impersonate its successor by changing an incarnation field. A node's self-reported etcd epoch/live record is not an independent authenticated enrollment proof. Bind the verified service principal to the incarnation through trusted enrollment; keep the stated trusted-control-plane assumption distinct from scoped storage-credential compromise. Do not expose an unauthenticated publication transition.

Require active Coordinator leadership and bounded lease proof, explicit NORMAL ordinary-admission gate matching the pointer/allocation recovery generation, Provisioned catalog state, frozen schema/routing identity, latest grant matching the currently eligible desired assignment and live node incarnation, NORMAL pointer, exact recovery generation, complete installed owner, expected pointer revision, exact committed base (generation and descriptor, or validated empty), checked next candidate generation, independently verified immutable dependencies and established retention protection. The authority constructs the next legal pointer itself. Never refresh a stale request's revision or rebase a prepared candidate implicitly.

#### Immutable publication metadata

Use the following authority-only keys under the canonical logical shard root:

```text
authority/CURRENT
authority/intents/g-<16hex-generation>-<32hex-publication-id>.intent
authority/history/g-<16hex-generation>.commit
```

D04-B must enforce exclusive Authority writes and strict atomic create-only access for the intent/history prefixes, with no mutation or deletion by any ordinary principal after creation. Neither intent nor history is an alternate writable generation selector. Access to historical confirmation goes through authorized service logic, not unrestricted node access to authority metadata.

The immutable PublicationIntent binds the complete admitted PublishGenerationRequest and actual InstalledOwner, including shard/recovery/grant, expected revision, exact base, proposed generation/manifest descriptor and publication identity. The candidate manifest determines the dependencies; do not accept a writer-supplied dependency list as authoritative. Persist or confirm the exact intent before pointer CAS. A preexisting byte-identical valid record permits idempotent reconciliation, but differing bytes under the same identity are conflict/corruption as appropriate. An uncertain metadata creation requires reading and verifying the exact expected record; existence alone is not evidence of the intended write. An intent proves the attempt identity and protection, not a commit.

The committed pointer descriptor includes generation, manifest ContentDescriptor, PublicationId and intent ContentDescriptor. Verify the corresponding intent and its identity when reconciling a commit; content equality or a higher generation alone cannot prove that a particular publication succeeded.

**Preserve-before-advance:** before a data publication advances G to G+1, durably preserve the exact confirmed committed descriptor for G in the immutable generation-indexed history record. Derive that record only from a valid authoritative pointer observation of the already-committed generation, never from a prepared candidate, unconfirmed intent or predicted CAS outcome. If the record exists, confirm exact identity; conflicting/missing required historical state or unresolved preservation blocks advancement. Because ownership and recovery transitions preserve the complete committed descriptor, their races cannot change the historical record for a given committed generation. Do not use history to select a current owner or generation.

The first publication has no predecessor to preserve. For any later publication, a successful successor CAS implies that the predecessor history record was already confirmed. A commit remains confirmable through CURRENT while it is current and through history after a legal later generation replaces it. No cross-store receipt gap or unbounded history traversal is necessary.

#### Operational sequence

1. Read/validate CURRENT and its coherent storage token; require the exact requested revision and validate owner, recovery generation, base and candidate progression.
2. Independently verify the candidate manifest, schema/format, bounded references and immutable dependencies using D04-F. Perform the required initial authenticated/control-plane admission before authority metadata creation.
3. Preserve the currently confirmed committed descriptor in history, if any. Confirm the exact immutable record before proceeding.
4. Create or confirm the exact durable intent and establish the retain-all protection contract below.
5. Revalidate fresh pinned etcd admission (including current authenticated incarnation and latest eligible grant), enforce the bounded proof/deadline immediately before submission, and construct the checked next pointer. Use exactly the token associated with the originally validated pointer, never refresh it behind the request.
6. Submit at most one authoritative pointer CAS per invocation. A conflict, cancellation, uncertain or late response triggers bounded read-only reconciliation, not a blind resubmission. A new invocation must perform full current admission and preserve exact attempt identity; a stale revision cannot be rebased.
7. Confirm exact publication or return a typed non-success disposition. Distinguish proof of historical durability from current writer admission.

The same cross-store temporal limitation as D04-E applies: an already-admitted/submitted write may serialize before an intervening owner installation or recovery barrier. Once a successor owner or recovery barrier is installed, an old exact-token publication cannot replace it. A freshly obtained token cannot authorize a stale request. Leadership/lease uncertainty blocks new submission; an expired proof cannot be used to assert continuing writer authority. Publication reconciliation may establish historical success even after ownership changed.

#### Reconciliation and outcomes

Use Committed, Conflict, Rejected and OutcomeUnknown as the principal semantic outcomes, with typed detail/error distinctions defined in the detailed plan. An observed matching current descriptor and validated exact intent confirm the particular publication. If the current generation is later, directly read the required immutable history record for the target generation and verify its complete descriptor and intent identity. A verified different winning record establishes conflict; a missing/corrupt required historical record is an invariant violation, not a confirmed abort. If the original base/token is unchanged and a submitted operation might still complete, retain an unknown outcome. A superseding pointer revision fences the original exact-token CAS from applying later; reconcile whether it applied before the revision changed. If authoritative storage cannot be read, do not guess. Absence of a candidate history record alone never proves failure.

Expose a separate transport-independent read-only reconcile_publication operation, distinct from new publish_generation admission. It binds the exact shard, candidate generation, PublicationId and complete original request/intent identity. An authenticated original node/incarnation may reconcile only its own validated intent; trusted Coordinator/Authority may reconcile for a successor or authorized recovery. Do not expose arbitrary historical metadata to a node or use a caller-supplied owner as authorization. If the original incarnation can no longer authenticate, use the trusted recovery path. No current ownership or latest-grant eligibility is required to confirm historical success. A new request's stale admission, conflict or rejection does not by itself resolve an earlier uncertain submission of the same attempt. Before a definitive nonapplication disposition, use the exact pointer revision/generation progression and required committed history to exclude earlier application and fence any outstanding exact-token CAS. An unchanged original revision, missing/unreadable required metadata or an unverifiable observation cannot establish nonapplication. Identity reuse with different request bytes conflicts, never confirms the different attempt. Reconciliation performs no CAS, creates no history from an unconfirmed candidate, grants no new admission and does not activate a writer. A historically committed generation is not necessarily the current generation; do not permit an old local writer to reuse its workspace merely because its publication committed. D06 maps confirmed publication to mutation DURABLE outcomes using existing core batch replay semantics, never merely a matching manifest or a local commit.

#### Retain-all protection until D14

D04 retains all remote immutable data, published and unpublished candidates, intents and historical commit records. Disable ordinary remote deletion, lifecycle expiration and destructive GC/claims in the supported configuration. Under that explicit no-reclamation invariant, a durably verified immutable dependency cannot become GC-claimed or deleted by a normal application operation before/after CAS. The immutable intent binds the dependency manifest before publication; no independent distributed pin/claim protocol is introduced now.

This is a deliberately conservative D04 protection mode, not implementation or waiver of the full GC-002 proof. D14 must implement an atomic intent/claim protection protocol, settle staged-object and historical acknowledgment retention, and establish an explicit admission/upgrade barrier excluding older retain-all-only publishers before any destructive reclamation is enabled. Unknown attempts stay protected until reconciled; never infer reachability or safe deletion from listing alone.

#### Implementation boundaries

D04-G1 owns deterministic intent/history record types, canonical codecs and keys, Authority-only strict create/confirm and read-only reconciliation helpers, preserve-before-advance primitive and tests of conflicting metadata, uncertain writes, immutable record identity and historical confirmation. It does not advance CURRENT. D04-G2 owns authenticated publication admission, independent D04-F verification, confirmed metadata preparation, exact-token pointer CAS and the separate authorized read-only reconcile_publication operation using D04-G1 outcome logic. Cover prior uncertain submissions followed by stale admission, another CAS conflict, later commits, wrong-owner history access and inaccessible required history. Native Rust tests cover both serialization orders of publication vs takeover/barrier, stale request with a fresh token, same/different intent retries, missing/corrupt dependencies and metadata, lost acknowledgments, subsequent generations, cancellation and no false durable acknowledgment. Exercise actual etcd/RustFS for the operational boundary. The additional small immutable metadata writes are accepted for correctness; measure cost later without weakening the invariant.

### Recovery-generation barriers (D04-H)

**Architecture: approved.** D04-H implements the privileged per-shard recovery primitives and their cross-store ordering, not the complete disaster-recovery product. Ordinary Coordinator or Search Node failover, including temporary quorum loss, must not advance the recovery generation. Full cluster restoration, administrative quiescence, tombstone reconciliation, retention reconstruction and reactivation are owned by D14, with D05/D13 providing their respective node and operational mechanisms.

#### Durable recovery admission

Persist one durable recovery-control record per shard under `/quervant/v1/publication/recovery/<index-id>/<shard-ordinal>`, using the approved canonical logical shard identity encodings. Reuse the explicit generation-1 NORMAL record established by provisioning. The record binds full shard identity, effective admission generation, RecoveryPhase, and, when present, the authorized recovery operation with exact source and checked successor target. The per-shard RecoveryOperationId is exactly the 16-byte big-endian source/target generation pair, with nonzero checked successor values, scoped by LogicalShardId. It identifies one legal barrier transition, not a credential or a freely reusable operation ID. Every recovery invocation validates that exact pair; never reinterpret an old ID against the latest generation. A separate cluster-wide administrative correlation identity belongs to D14. The record is not leased or discarded upon Coordinator failover. Use the existing Coordinator leadership authority, not a second recovery election.

The ordinary-admission gate is NORMAL or closed under FENCING, RECONCILING or FINISHING. A closed gate prevents new normal grant allocation, ownership installation and generation publication. These phases are separate from the QPUB NORMAL/RECOVERING pointer state. Recovery admission requires explicit privileged authorization; a node or an ordinary publication caller cannot begin, advance or finish recovery. The detailed plan must establish exact authenticated control-plane admission, persisted record/transaction formats compatible with the initial gate, error semantics, and proof of operation binding.

The normal-operation paths in D04-D/E/G2 must already check the explicit NORMAL gate established during provisioning and its generation agreement with the pointer and allocation domain. D04-H extends that gate with closed operational phases and verifies that all three paths continue enforcing it. Allocation must compare its exact observed gate in the fenced etcd transaction. Installation/publication must verify it during fresh pinned admission immediately before CAS, consistent with the established cross-store temporal limitation. A closed gate is not instantaneous revocation of a previously admitted/submitted ObjectStore request.

#### Recovery ordering

1. **FENCING:** under current bounded leadership proof, durably authorize the exact operation and source/target recovery-generation pair in etcd and close ordinary admission. Do not mutate the authoritative pointer before confirming this durable gate.
2. **BeginRecovery:** read validated CURRENT and its coherent token. Require the bound source generation and NORMAL pointer, or recognize an already-installed matching barrier on retry. Submit at most one exact-token CAS per invocation to advance the recovery generation by one, increment pointer revision, bind the operation, enter RECOVERING, clear installed owner and preserve the complete committed descriptor. A stale or conflicting recovery operation cannot be rebound to the latest generation. No pointer reset, replacement from etcd, or implicit recreation is allowed.
3. **RECONCILING:** confirm the matching barrier and re-read the post-barrier authoritative committed descriptor. Verify the manifest and dependencies, the bound intent and relevant historical confirmation using the approved D04 contracts. A publication serialized before the barrier is legitimate and must be included in this observation; a previously admitted publication/installation cannot cross the installed barrier. Reconcile the allocation domain in an exact leader-fenced etcd transaction while the gate is closed, setting its recovery generation to the confirmed target with absent highest allocated epoch and latest grant. This is the sole authorized existing-domain reset. Never reset a normal allocation counter based on an unconfirmed or different barrier.
4. **FINISHING:** after confirmed matching reconciliation, validate the current RECOVERING pointer and the reconciled target allocation domain. Perform the approved FinishRecovery exact-token CAS, advancing pointer revision, returning to NORMAL with owner absent, preserving recovery generation, complete committed descriptor and operation identity. Confirm the matching result; no ordinary admission has yet reopened.
5. **NORMAL:** only after confirmation of the exact matching NORMAL pointer and reconciled target allocation domain may a leader-fenced etcd transaction reopen ordinary admission. Retain the completed recovery-operation identity and bound generation pair for idempotency. Subsequent grants use the new recovery generation, beginning at epoch 1. No writer becomes ACTIVE by virtue of this metadata transition.

Every state-changing CAS uses the exact observed token and a current bounded proof, at most one submission per invocation. Every etcd phase change is fenced by exact current recovery metadata and relevant catalog/leadership/allocation observations. On conflicts or uncertainty reconcile by fresh reads; another mutation requires a new validated invocation. An expired proof, unavailable ObjectStore, missing/corrupt authority, unexpected phase/identity, unreconciled allocation domain or counter exhaustion fails closed.

#### Idempotent resume and competing controllers

A successor Coordinator resumes the same durably authorized operation. A matching already-installed BeginRecovery barrier is confirmed without incrementing recovery generation again; a matching already-finished NORMAL pointer is confirmed without rewriting it. A matching operation with a still-closed etcd gate resumes the remaining reconciliation or reopening step. A different bound operation or stale source/target generation is rejected, not silently converted into another recovery.

Handle interruption after closing admission, after barrier application but before acknowledgment, before or after allocation reconciliation, after FinishRecovery but before acknowledgment, and after NORMAL pointer confirmation but before reopening admission. The post-barrier descriptor and exact operation binding govern reconciliation, not a pre-barrier observation or remembered local state.

#### Restore assumptions and boundaries

D04-H does not detect every out-of-band etcd rollback. In particular, an older restored allocation record in the same recovery generation can appear consistent with the installed owner while omitting higher previously allocated grants. D14 must establish explicit controlled restore admission/quiescence, cluster identity validation, and cross-shard metadata/tombstone/retention reconciliation before allowing ordinary operations on restored metadata. Do not assume that comparing an installed epoch to the allocation floor detects all rollbacks. Do not automatically recover a lost authoritative ObjectStore pointer. Destructive remote GC remains disabled.

Retain D04-H as one bounded PR with four coherent stages: extend the existing durable recovery record and ordinary admission gate with operational recovery phases; BeginRecovery and barrier reconciliation; post-barrier verification and allocation-domain reset; FinishRecovery and admission reopening. Use deterministic Rust tests for exact interleavings, stale high-epoch grants, replay, conflicting operations, leadership loss, allocation reset authorization, pointer/recovery exhaustion and all cross-store interruption boundaries, with real etcd/RustFS testing. No full restore workflow, backup administration, cluster-wide recovery orchestration or writer activation is authorized by D04-H.

### Cross-component correctness (D04-I)

**Architecture and bounded integration scope: approved.** Each preceding implementation PR owns its own executable component tests. D04-I composes completed components; it is not a catch-all fixup or qualification campaign.

Use a reusable integrated Rust fixture with real authenticated three-member etcd, actual pinned RustFS with scoped credentials, real Coordinator drivers, Publication Authority instances and externally authorized core writers. The control-plane/writer objects may run inside the test process. Reuse existing native service fixtures, bounded waits, deterministic fault injection and owned process/task cleanup. The fixture must exercise the actual persistence and document-mutation paths; a fake store cannot substitute for either real service. D05 owns full Search Node deployment, real incarnation enrollment and activation.

Organize executable suites by behavior: provisioning and interrupted initialization, writer handoff, concurrent publication and winner selection, publication reconciliation after lost acknowledgment and later generations, Coordinator failover and durable-operation resume, and recovery barriers. These are scenario families, not a prescribed count, execution ledger or certification inventory. A writer-handoff scenario prepares actual core document mutations, commits A, prepares another candidate, installs B, recovers the exact committed base, rejects A's stale candidate, publishes B's successor and independently verifies materialized document results.

Grant allocation linearizes at the successful fenced etcd transaction. Ownership installation, generation publication and recovery barriers linearize at successful exact-token ObjectStore CAS. The stores share no global revision or transaction. Exercise both legal serialization orders of competing operations and the approved temporal limitation; never assume lease expiry atomically revokes submitted ObjectStore work.

Supplement the native integration suites with a small bounded deterministic Rust state-space exploration using the actual pure transition functions and modeled admission/acknowledgment interleavings. Exercise allocation, installation, preparation, publication, BeginRecovery, FinishRecovery, acknowledgment loss and leadership changes. Assert after each explored step monotonic pointer revision and committed generation, increasing installed epoch within a recovery generation, preservation of committed data across nonpublication transitions, rejection of stale recovery-generation grants, no false commit confirmation and no ordinary publication during recovery. This is bounded executable reasoning, not an unrestricted formal proof or substitute for real-provider tests. Resolve any discovered safety counterexample before declaring D04 complete.

D04-I owns the integrated fixture, scenario suites, bounded model exploration and minimal runner/CI integration. Narrow corrections of integration defects are allowed only under the approved plan; a substantial component redesign or unresolved architectural issue requires a separate reviewed change. Keep provider, credential and retention STOP conditions intact. Standard Cargo outcomes, applicable coverage/static checks, real-service test outcomes and ordinary required CI determine acceptance.

## Implementation planning and Codegrinder execution

The [D04 implementation roadmap](D04-PUBLICATION-AUTHORITY-ROADMAP.md) is the canonical Codegrinder format-v2 execution roadmap. Its twelve stable logical PR identifiers (D04-A, B, C, P1, P2, D, E, F, G1, G2, H, I with the full D04- prefix) are not GitHub PR numbers. D04-ARCH is a separately reviewed prerequisite and is not an executable roadmap item. Execution began only after D04-ARCH merged. All implementation items began PENDING and are now marked DONE following verified merges. Sequential dependencies require confirmed merges before subsequent work.

Each item has one dominant responsibility, approximately three to five coherent implementation stages and one principal coding-agent session as sizing heuristics, not acceptance limits. Inspect fresh main, author an exact bounded plan from this approved architecture and the current implementation, resolve substantive design decisions before coding and split overlarge work before handoff. Do not accumulate old fixup instructions or ask the coding agent to invent an architecture. Use the existing detailed PR plan authoring guide and project-specific Codegrinder prompts. Codegrinder owns its workflow state, commits, branch publication and merge coordination; do not direct its coding agent to bypass the orchestrator. Manual merge mode preserves the maintainer's independent review/merge decision.

The roadmap lists executable standard local checks and explicit owner-delivered test runners. Codegrinder executes each Checks command in its own Bash invocation; no environment export or shell state from a previous command is assumed. The planner must read this architecture document explicitly, not just the parsed roadmap item. Roadmap/configuration and approved architecture decisions are operator-owned; the agent must not edit its own execution definition, mark a roadmap item complete, weaken a test or alter an approved design to pass a gate. Ordinary implementation documentation may be updated only within the item's allowed paths and existing approved contracts. Detailed plans must specify the real exact commands, supported configurations, bounded fixtures and failure handling; a runner listed as a deliverable must exist and actually execute its selected test suite before the owning PR can pass. Preserve the canonical required hosted `rust` aggregate context and all selected real-service, workspace, coverage and QA jobs. Require changed production crate line coverage of at least 85%, formatting, warnings-denied Clippy and docs, distinct feature regimes and required real-boundary tests per AGENTS.md, TESTING.md and QA_EXECUTION_POLICY.md. Coordinate roadmap Checks with the execution plan so identical mandatory campaigns are not needlessly repeated by agent and orchestrator: Codegrinder owns the listed terminal verification, publishing and independent review; the coding agent owns implementation, focused tests and any nonduplicative additional required gates explicitly assigned by the plan. Where a new feature graph differs from the ordinary all-feature graph, include the distinct default regime; do not repeat an equivalent one. No qualification ledger, manifest, test-certification hashes, evidence-only commits, custom markers or log validators. This does not prohibit ordinary product integrity metadata or Codegrinder's own workflow persistence.

At D04 planning time, the local RustFS harness was an infrastructure scaffold that could SKIP or only start/stop a service. D04-A owns a fail-closed, pinned real-RustFS test entry point that executes its Rust suite, propagates failures and cleans up owned resources. Later PRs extend the applicable entry points with their actual test targets; D04-P2 owns a combined etcd/RustFS entry point for cross-store scenarios, reused thereafter. Both entry points must support disposable local infrastructure and actual hosted RustFS service configuration, with only owned fixtures cleaned up. The combined runner starts/uses both required services in the same job/process test environment; separate passing etcd and RustFS jobs do not prove cross-store behavior. Resolve pinned vendored protoc before any Distributed Rust build in either runner/hosted job. Reuse existing CI aggregate and regression jobs; adding a separate job requires maintaining the aggregate dependency and fail-closed routing contract. Preserve existing real etcd and RustFS CI regressions and extend the relevant hosted routes, with native test discovery and real execution. Missing required infrastructure is a blocker, not a passing skip.

Scope remains D04 durable provisioning, installed ownership, publication and recovery primitives. D05 owns node lifecycle and activation; D06 ingestion; D13 operational orchestration; D14 full retention/GC/restore. Shared core/manifest changes remain coordinated through the integration roadmap. D04 is complete only after all twelve implementation PRs merge with required suites and CI passing; architecture approval alone does not establish FP-002 implementation or provider qualification.

## Final consistency review — approved decisions

The approved component design has a coherent serialization argument under qualified storage behavior, exclusive pointer credentials and controlled metadata restoration. etcd allocation/provisioning transitions and ObjectStore pointer transitions have distinct linearization points; the pointer never rolls back, data publication advances exactly one generation, and the prior confirmed descriptor is preserved before that advancement. Retain-all removes the reclamation race until D14. At the architecture-review stage, provider qualification, implementation and actual integration remained pending; the subsequent D04 implementation and bounded qualification are summarized in the closeout.

The maintainer approved all three cross-component decisions CR-1 through CR-3. The binding requirements are incorporated in the owning sections above and the execution roadmap. The following decision summaries record the rationale and ownership; they are not a separate acceptance ledger.

### CR-1 — Durable initial allocation and admission domains

D04-D permits a first allocation in an explicitly initialized empty domain, and D04-H operates the recovery gate initialized during provisioning. A missing allocation record plus an ownerless pointer is not proof that no epoch was ever allocated: a grant may have been allocated but never installed. Likewise, a missing recovery record must not be treated as an open gate for an initialized shard. Ordinary loss of these records must fail closed rather than silently reuse an epoch or bypass recovery.

**Approved resolution:** D04-P1 owns the minimal canonical initial shapes/keys of the per-shard allocation and recovery-control records, and the bounded leader-fenced metadata operation that establishes them alongside the confirmed initialization progress bit. D04-P2 requires each shard's confirmed initial QPUB pointer, explicit recovery generation 1 empty allocation domain (both epoch/grant absent) and explicit generation-1 NORMAL recovery gate (no operation) before setting progress/finalizing Provisioned. Before a shard's bit is set, create/confirm the two exact initial records through guarded absence/exact-value comparisons; after the bit is set, absence/inconsistency blocks provisioning. No grant issuance or operational recovery is introduced early. Ensure the progress bit and initial domains cannot contradict each other on a committed transaction; use bounded per-shard transactions, not one transaction for all 1024 shards. D04-D never treats a missing record as a fresh allocation domain; D04-H alone resets an existing domain, and ordinary D/E/G2 operations check the explicit NORMAL gate bound to the pointer/allocation generation. D04-P1/P2/D plans own tests for partial initialization, lost metadata, never-installed high epochs, wrong generation and failover. D04-H extends the initial recovery record with the operational phases and guards. Do not authorize normal operation against restored metadata; D14 still owns controlled restore.

This makes first allocation and later recovery use explicit, durable state instead of interpreting missing metadata as authorization. The two provisioning PRs own the initial record shapes and transaction changes; the twelve-PR decomposition is unchanged.

### CR-2 — Recovery operation identity and replay

Only one latest recovery-control record is retained. If an arbitrary caller-supplied RecoveryOperationId may be rebound to a later source/target pair, the latest record alone cannot establish the promise that an old operation ID is never reused. A retry identified only by an ID is insufficient.

**Approved resolution:** make the per-shard RecoveryOperationId deterministic and nonzero: encode the source recovery generation u64 followed by its exact checked successor target u64 in big-endian order. Its full identity is scoped by LogicalShardId, analogous to GrantId. This identifies the unique legal recovery barrier from a particular source generation, without a permanent operation-ID history or RNG. The trusted privileged control plane still explicitly authorizes beginning that operation. A cluster-wide administrative operation/correlation ID, if needed, belongs to D14 and is distinct. Every recovery call binds the exact source/target pair and validates the derived ID; no replay against the latest source merely because a supplied ID is old. An already-finished operation with the same completed record can be observed without rewriting the pointer, and a later operation supersedes the older request. D04-C owns the identity representation and pure validation, D04-H owns durable authorization/resume and stale/reused-operation tests. No rollback or automatic recovery.

### CR-3 — Read-only historical confirmation and prior uncertain attempts

D04-G2 new publication admission requires current ownership and exact expected revision, whereas historical confirmation must work after takeover or subsequent generations. A duplicate request whose original CAS may have applied cannot safely be classified as a rejected publication simply because fresh admission now fails or a repeated CAS conflicts.

**Approved resolution:** expose a separate transport-independent read-only reconcile_publication operation. Its exact request identity includes shard, candidate generation, PublicationId and the complete original request/intent binding. The original authenticated node/incarnation may reconcile only its own intent; the trusted Coordinator/Authority may reconcile for a successor or authorized recovery path. Do not expose arbitrary history to a stale node or accept a caller-supplied owner as proof. If the original incarnation can no longer authenticate, the trusted recovery path owns confirmation; D06 owns client batch-result authorization. Historical confirmation requires validated CURRENT or required preserved history plus the exact bound intent, independent of current grant eligibility. Before returning a definitive nonapplication outcome for a previously uncertain attempt, use the exact revision and generation progression plus required history to exclude any earlier commit and fence the submitted old CAS. An unchanged original revision does not exclude an in-flight CAS; missing/unreadable required metadata or an unverifiable result is not a confirmed abort. Same identity with different request bytes is conflict, never confirmation of the different request. Reconciliation never creates history from an unconfirmed candidate, retries a CAS, grants admission or reactivates a writer. D04-G1 implements the read-only outcome logic and exact metadata matching; D04-G2 binds authorization and tests stale/replayed admissions, prior ambiguity, later commits and inaccessible history.

### Remaining detailed-plan and empirical boundaries

With these three decisions approved, the design does not require further global choices merely to define exact Rust signatures, numeric codec tags/byte offsets, bounded transaction encoding, fixture wiring and typed error variants. Settle those in each owning plan against fresh main before coding; the planner must stop if an actual design contradiction or scope expansion arises. D04-A/B real-provider behavior, runtime credential/enrolment mechanisms, D14 full GC/restore proofs and D04-I bounded/real integration were not established by the architecture review alone. The later merged implementation provides the bounded D04 evidence recorded in the closeout; runtime credential delivery/enrolment and full GC/restore remain later obligations.

## Architecture review and closure

The maintainer and architecture reviewer own design choices. Review the current implementation before finalizing contracts. For each unresolved decision, agree on the concrete approach, reconcile contradictions across the design register and identify the implementation PR that owns the necessary tests. Decisions that depend on actual provider semantics must have an explicit failure/STOP boundary; the empirical tests themselves belong to D04-A or D04-B.

The architecture and roadmap, including CR-1 through CR-3, were approved and reconciled in merged D04-ARCH ([PR #153](https://github.com/yduchesne/quervant/pull/153)). Its approval alone did not qualify FP-002 or close IG-02, IG-05, GC-002 or DR-002. The twelve subsequent D04 PRs are merged; consult the [closeout](D04-CLOSEOUT.md) for their distinct runtime and evidence boundaries. D05 requires its own approved architecture and decomposition against fresh main.

Follow the [authoring guide](../DETAILED_PR_PLAN_AUTHORING_GUIDE.md) and the executable-test policy. No separate certification artifacts are required.
