# 06 — FP-002, GC-002 and DR-002 safety protocols

**Status:** architectural mechanisms approved; formal state-machine/model-checking and real-provider qualification **not yet complete**. These are normative constraints and STOP conditions, not claims of verified correctness.

## Common assumptions

- The authoritative per-shard publication pointer supports linearizable atomic conditional updates against an exact revision, with read-after-write reconciliation and no undetected ABA. The approved D04 storage design in [Publication Authority architecture](D04-PUBLICATION-AUTHORITY.md#storage-conditional-update-semantics-d04-a) distinguishes content digests, opaque provider storage tokens and a checked monotonic logical pointer revision. Required provider behavior remains unverified until D04-A passes its executable real-service tests.
- ObjectStore immutable dependency writes are durable/visible before pointer publication.
- etcd provides linearizable transactions, revisioned durable metadata, leases and leader-fenced control-plane writes; etcd and ObjectStore do **not** share a transaction.
- All authoritative pointer writes pass through a trusted Publication Authority boundary with enforced storage credentials; Search Nodes cannot directly overwrite the pointer.
- A provider's conditional PUT alone does not validate application fields. Publication Authority must validate legal transitions against the latest pointer and retry conflicts by revalidation; no generic client may overwrite a current pointer with an arbitrary higher number.
- Safety claims are relative to qualified storage behavior, non-compromised credentials and bounded/terminated publication attempts as required by GC. Catastrophic permanent ObjectStore loss is outside the recoverability guarantee.

## FP-002 — Writer publication fencing

Authority record (logical; see the approved [D04 pointer representation](D04-PUBLICATION-AUTHORITY.md#sole-pointer-and-generation-representation-d04-c--d04-f)):
```text
(logical_shard_id, revision, recovery_generation, recovery_operation_id?,
 pointer_state, installed_owner?(node_id, incarnation, epoch, grant_id),
 committed?(generation, manifest_descriptor, publication_id, intent_descriptor))
```
Initial revision and recovery generation are 1, state NORMAL, owner and committed generation absent. Every successful state-changing transition increments the checked pointer revision exactly once; no-op operations do not rewrite the pointer. Provider storage tokens are separate observations.
- `InstallOwner`: NORMAL; exact shard/recovery generation and revision, validated outstanding grant; new epoch strictly greater than installed epoch, if present; preserve committed descriptor.
- `PublishGeneration`: NORMAL; exact recovery generation, full installed owner identity, base generation and revision; immutable dependencies and retention protection verified; advance committed generation by exactly one (first generation 1), preserve the prior confirmed committed descriptor in immutable history before CAS, and bind publication and immutable intent identity.
- `BeginRecovery`: NORMAL; authorized recovery operation and exact revision; increment recovery generation, enter RECOVERING, bind operation, clear installed owner and preserve committed descriptor.
- `FinishRecovery`: RECOVERING; same recovery operation, validated reconciliation; enter NORMAL, retain operation identity, preserve committed descriptor and recovery generation, leave owner absent.
- A normal grant or publication **cannot** advance or reduce recovery generation. InstallOwner and PublishGeneration are prohibited while RECOVERING. Pointer revision and committed generation never reset; owner epoch is scoped to recovery generation.

[D04-P1/P2](D04-PUBLICATION-AUTHORITY.md#durable-catalog-provisioning-and-authority-initialization-d04-p1--d04-p2) establishes durable catalog provisioning admission before strict pointer creation; all expected initial pointers and explicit generation-1 allocation and NORMAL recovery records must be confirmed before ordinary grants/publication. Establish the two metadata domains with the progress bit in a bounded guarded transaction. Missing confirmed authority or metadata fails closed, even when ownerless; no implicit recreation/reset.

D04-D implements durable writer-grant allocation as a metadata-only operation. `allocate_writer_grant` reads `pointer_key(shard)` read-only, requires a fresh pinned catalog/control snapshot and a `Provisioned` shard whose complete progress bitmap confirms the exact frozen schema/routing, and requires the exact managed desired writer, Enabled/live profile and durable/live incarnation. The existing allocation and generation-1 NORMAL recovery records must be present, unleased and generation-consistent with the pointer (later generations remain inadmissible until D04-H). An installed owner at the same epoch must match the latest allocation; an uninstalled higher allocated epoch is legal. An exact latest grant for the current writer replays with no write; otherwise the checked successor of the durable high-water mark is written with the latest grant in one replacement of the same kind-7 key. The dedicated grant transaction admits one unleased `Put` to that key and compares the exact observed catalog meta, term, state, leader lease, confirmed progress, target node epoch/live, allocation and gate. Verified compare-false is `Conflict`; a submitted transaction with a lost, malformed or expired acknowledgment is `AmbiguousWrite` and is never retried within the invocation. Allocation never installs an owner, writes QPUB, publishes, resets a domain or activates a writer, and it is not one atomic transaction with the ObjectStore: D04-E must freshly validate the grant at installation.

D04-P2 implements the missing pointer-creation operation. `Coordinator::initialize_provisioning_shard` requires a fresh leader-fenced `Commit` progress plan (exact bound `Provisioning` operation, unset shard bit) and a qualified `ConditionalObjectStore` before it submits at most one strict create of the canonical `pointer_key(shard)` with exactly the `PublicationPointer::initial(shard)` bytes. An exact existing pointer is accepted without a write. After `Ok`, `Conflict` or `OutcomeUnknown`, one fresh bounded versioned read must show the exact initial image before the existing guarded P1 progress transaction runs. Conflict with an absent pointer fails; unknown with absent/unreadable stays ambiguous; noninitial, foreign, malformed or oversized authority fails closed and is never overwritten. A set bit or `Provisioned` lifecycle never authorizes recreation, domain reset or a false finish. This is not a cross-store transaction: the ObjectStore create and the etcd progress commit have separate linearization points, so a crash may leave the pointer with an unset bit for a successor to reconcile, while a set bit without its exact pointer or domains is inconsistent and blocks further progress. Grants, owner installation, generation publication, writer activation and out-of-band rollback remain D04-D/E/G/H/I and D14 responsibilities.

etcd serializes allocation of grants to specific shard, node incarnation and assignment revision, using one durable allocation high-water mark and latest grant per shard and recovery generation. See [approved D04-D allocation architecture](D04-PUBLICATION-AUTHORITY.md#durable-grant-allocation-and-installation-d04-d--d04-e). Ordinary allocation, installation and publication require the existing explicit NORMAL recovery gate matching the pointer and allocation generation; D04-H extends that gate with FENCING, RECONCILING and FINISHING phases that reject all three ordinary admissions while a recovery barrier is in progress. A grant is not a bearer credential or installed authority; supersession blocks new admission but does not atomically revoke a previously submitted ObjectStore operation. Publication Authority serializes installed ownership through the pointer. A delayed lower-epoch grant cannot overwrite an installed higher epoch. After a recovery barrier, old-recovery-generation grants cannot install or publish, even if their numeric owner epoch is higher.

The approved [D04-E operational installation contract](D04-PUBLICATION-AUTHORITY.md#operational-ownership-installation-d04-e-approved) admits installation only through the Coordinator/Authority boundary, with fresh pinned etcd validation of the exact latest grant and one exact-token CAS per invocation. Conflicts and uncertain outcomes require read-only reconciliation and fresh admission before another CAS. A previously admitted installation may serialize during grant supersession or leader failover until a higher installed epoch or recovery barrier fences it. Successful or idempotent installation is not node activation.

**Crucial temporal guarantee:** etcd lease expiry alone does not atomically revoke already installed ObjectStore authority. Before successor installation an old writer might still publish; after successor installation it cannot. Writers are required to fail closed on lease uncertainty. Do not advertise instantaneous lease-based revocation.

D04-G2 implements the [D04-G1/G2 publication protocol](D04-PUBLICATION-AUTHORITY.md#fenced-publication-durable-reconciliation-and-immutable-protection-d04-g1--d04-g2) as `Coordinator::publish_generation`. The operation requires independently verified dependencies, a sealed node/incarnation caller, exact base/revision, generation-1 `NORMAL` gate and current-grant admission, immutable Authority-created intents, preserve-before-advance history, and at most one exact-token CAS per invocation. CURRENT or a preserved confirmed history record plus the exact bound intent establishes a particular commit; a higher generation or intent existence alone does not. The candidate generation is independently re-materialized through core verification on the canonical shard `data` prefix before any metadata create or CAS, and only the originally observed pointer token is used. A separate authorized read-only `reconcile_publication` binds the complete original request/intent, permits only the original authenticated node/incarnation to inspect its own result (or the trusted Coordinator/Authority recovery path through `recover_publication`), and requires no current write admission, leadership or grant eligibility. A stale admission or new conflict cannot by itself resolve a prior unknown outcome, and historical confirmation does not reactivate a writer.

Publication caller issuance is closed in this build: D05 owns durable incarnation enrolment, so the crate exposes the pure enrolment seam and no configured enrolment source, public writer RPC or service wiring. D04-H implements the privileged per-shard recovery-generation protocol as `Coordinator::recover_generation`: a crate-issued `RecoveryAuthorization` for an authenticated `PublicationAuthority` principal plus the live Coordinator leader session closes admission, installs the exact Begin barrier, verifies the post-barrier committed generation through core, resets only the existing allocation domain, finishes the barrier and reopens admission. Ordinary failover never advances recovery generation; a successor resumes the same durable operation. D04-I activation and D14 retention/GC remain unimplemented; a publication that observes a non-`NORMAL` pointer or a closed gate record fails before any write.

**Recovery-controller race:** recovery operation ID is durably bound to barrier; etcd-fenced leadership controls recovery actions; successors may resume same operation. Only privileged authority may invoke BeginRecovery. After installing barrier, re-read pointer to recover any publication serialized before it.

**Open proof/implementation gates:** exact conditional-update token semantics, exclusive authority credentials, delayed stale client with latest ETag, crash between validation and CAS, and restoration when higher uninstalled grants exist. If any path can submit an arbitrary pointer image using valid storage credentials, this fencing model is unsound.

## GC-002 — Retention, publication and deletion

Generation states: `PROTECTED → RETIRING → GC_CLAIMED → COLLECTED`. Pins are individually lease-identified, not an unsafe in-memory count. `AcquirePin` and `ClaimForGC` serialize against the same etcd revision: pin wins and claim fails, or claim wins and pin fails.

Publication attempt states: `PREPARING → PROTECTED → PUBLISHING → COMMITTED | ABORTED`; an unresolved/ambiguous attempt remains protected. A protected intent references an immutable dependency manifest (not necessarily every object in etcd). D04 uses generation/digest-addressed immutable manifests and shard-scoped content-addressed dependencies, with all remote objects, intents and history retained and all ordinary deletion/claims disabled. D14 must specify safe staged-object protection/cleanup for this layout, including fencing old retain-all-only publishers before enabling reclamation.

In D04, the explicit no-deletion/no-claim retain-all protection mode and durable intent precede publication; this is not the full GC-002 protocol. Before D14 enables destructive reclamation, `RegisterIntent` must prove no dependency is already claimed and atomically establish protection before publication is allowed. `ClaimForGC` must prevent new intents from referencing claimed objects. The publication authority checks intent validity and reference protection before CAS. GC claims are durable, collector-epoch fenced and idempotently resumed. Marking walks all authoritative committed manifests, retained snapshots and protected intents; ObjectStore listing cannot establish authoritative reachability.

**Safety property:** at deletion time an object is neither reachable from any protected generation nor publishably referenceable by any active intent. An object selected for deletion cannot acquire a new authorized reference. A grace period or repeated listing alone is not a proof.

**Open proof/implementation gates:** define the exact atomic conflict key for intent registration vs object/group claim; prove no TOCTOU gap between manifest dependency validation and protected registration; handle merges reusing old segments; prevent in-flight uploads into a GC-claimed namespace; prove expired intents cannot still publish; make stale collector deletion-set isolation enforceable. Until closed, remote destructive GC stays disabled.

## DR-002 — Catastrophic metadata restoration

The implemented [D04-H recovery primitives](D04-PUBLICATION-AUTHORITY.md#recovery-generation-barriers-d04-h) establish a durable privileged per-shard recovery record with exact source/checked-successor-target generation and deterministic shard-scoped operation identity (big-endian generation pair). Close ordinary admission before BeginRecovery, confirm the exact barrier, verify post-barrier committed state, reconcile the allocation domain to the new generation with no allocated owner epoch/grant, confirm FinishRecovery and only then reopen admission through a fenced etcd transaction. Successor Coordinators resume the same operation. Ordinary failover does not advance recovery generation. These primitives do not detect all out-of-band etcd rollback, do not reconstruct or repair a lost authoritative pointer, and do not implement backup administration or cluster-wide restore orchestration: D14 must establish controlled restore quiescence/admission and full metadata reconciliation before resuming ordinary operations.

Cluster recovery states: `NORMAL → RECOVERY_REQUIRED → FENCING → RECONCILING → VALIDATING → NORMAL`; failures enter `QUARANTINED`. Restore does not silently create a new cluster or trust stale node readiness.

1. Restore etcd quorum and validate immutable cluster identity; stop ordinary grant issuance and mutation admission.
2. Establish a single fenced recovery operation ID.
3. For each shard, install an ObjectStore `BeginRecovery` barrier advancing the recovery generation. Reconcile ambiguous CAS outcomes.
4. Read **post-barrier** committed generation and manifest digest; verify immutable dependencies.
5. Reconcile routing/index definitions, allocation floors, pending operations, retention and durable deletion tombstones; quarantine inconsistencies.
6. `FinishRecovery`, reestablish placement and new-generation ownership grants, bootstrap readers, then allow writers to become ACTIVE.
7. Keep destructive GC disabled until retention reconstruction is complete.

An old grant from a prior recovery generation cannot install after the barrier, regardless of its owner epoch. A publication serialized before the barrier is legitimate and must be discovered by the post-barrier read. No new writer may activate before its shard has passed reconciliation. Unrecoverable ObjectStore state blocks recovery; ambiguous deleted-index identity is quarantined rather than resurrected.

**Open proof/implementation gates:** restoring etcd with a stale recovery operation, concurrent recovery controllers, partially installed per-shard barriers, index deletion tombstone durability, stale snapshot leases, recovery interrupted repeatedly, and authorization of BeginRecovery. A disaster-recovery procedure may require administrative quiescence; ordinary Coordinator failover must remain automatic.

## Failure-interleaving test register

| Race | Expected outcome |
|---|---|
| Two owner installations | One serialized pointer order; stale loser cannot overwrite |
| Publish vs owner takeover | Commit before takeover or rejection after takeover |
| Old high-epoch grant vs recovery barrier | Cannot install after barrier |
| Old writer with latest pointer revision | Cannot bypass transition validation |
| Crash after successful CAS before acknowledgment | Recover pointer, preserve durable commit |
| Concurrent recovery controllers | One authorized operation; successor resumes idempotently |
| Pin vs GC claim | Exactly one wins |
| Intent registration vs GC claim | Protection wins or publication rejected |
| GC worker crash after claim | Claimed set resumes idempotently |
| Stale GC worker after leadership change | Cannot delete outside authorized claim |
| etcd rollback after deletion | Tombstone/recovery evidence prevents resurrection |
| ObjectStore unavailable during recovery | Block without write activation |
| Unknown publication result during GC | Keep dependencies protected |
| Snapshot retry on missing generation | Typed failure, no generation substitution |

## Completion gates

The [D04-ARCH final consistency review](D04-PUBLICATION-AUTHORITY.md#final-consistency-review--approved-decisions) resolves CR-1 through CR-3: explicit initial fencing domains, deterministic recovery identity replay and authorized read-only historical confirmation. The approved [D04-I integration strategy](D04-PUBLICATION-AUTHORITY.md#cross-component-correctness-d04-i) composes the preceding independently tested components on real etcd and RustFS with actual core writers, plus bounded deterministic Rust state exploration. Component tests remain owned by the PR introducing the behavior; no separate qualification ledger or custom execution validator.

Before distributed writer publication: demonstrate qualified real ObjectStore CAS, privilege enforcement, deterministic stale-leader/writer races, monotonic recovery generation and unambiguous durable acknowledgments.

Before destructive remote GC: demonstrate a precise cross-store deletion-barrier proof and adversarial tests of all publishing paths; otherwise retain garbage.

Before disaster-recovery enablement: demonstrate stale-grant fencing, tombstone reconciliation, interrupted barrier recovery and quarantine behavior.

Do not delegate design of missing serialization or proof details to a low-reasoning coding agent. An unresolved proof obligation is a STOP condition, not an invitation to weaken the invariant.

## D04-A conditional-update implementation boundary

D04-A implements the provider-neutral `ConditionalObjectStore` extension in `quervant-objectstore`: coherent versioned reads, strict create-if-absent and exact-token compare-and-swap with confirmed, conflict, rejected and unknown write outcomes. The `conditional_versioned_update` capability is distinct from the older digest-based `conditional_replace` capability, defaults to false and must be enabled only by an explicitly qualified configuration. Existing immutable `ObjectStore` behavior and standalone core publication remain unchanged.

The provider-neutral contract and fake tests are executable, `crates/quervant-objectstore/tests/d04_s3_wire.rs` exercises the production S3 adapter against a bounded scripted loopback endpoint, and `tests/rustfs/run-d04.sh` selects the real pinned-RustFS suite fail-closed. The wire fixture is an adapter-boundary regression check, not provider qualification, and the ordinary roadmap coverage gate is met without it being ignored. Passing the real pinned-RustFS suite is required before any D04 runtime relies on the stronger capability. D04-A does not establish provider IAM isolation (D04-B), the logical pointer codec or revision progression (D04-C), out-of-band rollback resistance, or publication reconciliation (D04-G), and it does not mark FP-002, GC-002 or DR-002 complete.
