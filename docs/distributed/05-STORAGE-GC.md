# 05 — ObjectStore durability, publication and retention

**Status:** D3 approved direction, FP-002/GC-002 required before destructive operations.

## Storage authority

ObjectStore is authoritative for each logical shard's immutable committed generations and installed ownership. Search Node materialization and caches are disposable. Shard namespaces are isolated by cluster/index/shard identity; content sharing is shard-scoped for v0.2. Core's existing segment/manifest formats and cold bootstrap should be reused, not reimplemented by distributed services.

**Exactly one authoritative committed-generation pointer per shard.** The approved [D04 pointer architecture](D04-PUBLICATION-AUTHORITY.md#sole-pointer-and-generation-representation-d04-c--d04-f) replaces standalone remote CURRENT with one distributed authority/CURRENT in each logical shard namespace. Standalone core CURRENT v1 remains unchanged. A disposable local CURRENT may materialize a verified snapshot but is not a remote authority. The exact codec and core adapter contract must be settled before coding.

## Publication authority boundary

The approved [core preparation boundary](D04-PUBLICATION-AUTHORITY.md#core-preparation-verification-and-local-materialization-d04-f-approved) separates the externally authorized writer from standalone RemoteIndexWriter. The external writer prepares at most one candidate from an explicit validated base, cannot write remote CURRENT, and requires exact authoritative confirmation before reuse. Publication Authority independently verifies the manifest and dependencies; local materialization uses the existing core layout and CURRENT v1, never as a second remote authority.

Only a leader-fenced Publication Authority may validate and perform ownership installation, generation publication, and recovery-barrier transitions. Writers upload immutable dependencies and submit typed publication requests; the Authority independently verifies and creates the protected immutable intent; they cannot bypass validation with direct pointer overwrite. Every transition is an exact-revision conditional update against a qualified linearizable ObjectStore pointer. Re-read and reconcile ambiguous CAS results; no blind retry or premature `DURABLE`.

The approved [D04 storage security architecture](D04-PUBLICATION-AUTHORITY.md#credential-and-service-isolation-d04-b) separates authority and immutable-data prefixes and independently scoped Administrator, Publication Authority, Writer and Reader principals. Direct Writer uploads require provider-enforced atomic create-if-absent privileges; neither Writer nor Reader credentials can modify the pointer or overwrite/delete immutable dependencies. Normal application deletion is disabled pending D14. Actual provider enforcement is a D04-B prerequisite, not an assumed feature of S3 compatibility.

D04-B qualifies that enforcement only for the pinned single-instance RustFS 1.0.7 fixture: three independently attached identity policies (Publication Authority, Writer, Reader), provider-checked create-only `If-None-Match: *` conditions on permitted writes, a required absent `x-amz-copy-source`, no delete, listing, version, tagging, ACL, bucket-policy, IAM, STS or admin grants, and raw signed S3 copy/multipart/delete/conditional-header/encoded-path probes whose targets are independently re-read with root credentials. Those probes include Authority CopyObject and Writer/Reader creation attempts against absent metadata, full-canonical-key batch deletion, stale and unconditional multipart completion for intent/history and CURRENT, and encoded/traversal variants built from the full segment filename; fixture identities and IAM secrets are OS-random and response bodies/headers are bounded to 1 MiB. That qualification is test-fixture evidence for the canonical authority/data prefixes; it does not implement remote GC, credential rotation, a credential broker, multi-node RustFS behavior or production IAM management, and it does not discharge GC-002 or D14. D04-C/F/G/I retain production key, grant/publication and credential ownership.

Pointer fields include qualified logical shard identity, recovery generation and operation, lifecycle, optional installed owner (node, incarnation, epoch, grant), optional committed generation (manifest descriptor, publication identity and immutable intent descriptor), and logical pointer revision. The provider storage version token is a separate observation, not an encoded pointer field. Owner change increases epoch within a recovery generation; ordinary generation commit preserves owner and recovery generation; recovery barrier advances recovery generation and invalidates old-incarnation grants. These are **protocol checks**, not semantics automatically supplied by a generic S3 conditional PUT. See [FP-002](06-SAFETY-PROTOCOLS.md#fp-002--writer-publication-fencing).

The approved [D04-G1/G2 reconciliation contract](D04-PUBLICATION-AUTHORITY.md#fenced-publication-durable-reconciliation-and-immutable-protection-d04-g1--d04-g2) adds Authority-only create-once intent and generation-indexed history records. Preserve the exact previously committed descriptor before advancing to its successor; CURRENT remains the only current authority. The current descriptor or preserved confirmed history plus the exact intent identifies a durable operation, not an arbitrary uploaded manifest. D04 retains all data and metadata; D14 must establish the compatible publication protection/upgrade barrier before enabling deletion.

## Object lifecycle and retention

Logical classifications: STAGED → COMMITTED/RETAINED → GC_ELIGIBLE → DELETED. Shared immutable objects are reachable from potentially many manifests; do not infer object liveness from a single generation. Current authoritative generation, explicitly retained historical generations, active distributed snapshots, unresolved authorized publication intents and recovery state protect their dependencies.

Snapshot retention uses durable generation records and lease-bound pins with an atomic pin-vs-GC-claim barrier. Retention must survive Search Node failure and Coordinator restart; local reader pins alone are insufficient. Expired cursor use fails explicitly. Enforce snapshot count/lifetime/bytes limits with admission errors rather than silent revocation.

Publication intents must declare/protect dependency manifests **before** authoritative publication. The approved D04 immutable manifest namespace distinguishes legitimate competing candidates by generation and content digest without promotion or renaming; segments and sidecars remain shard-scoped and content-addressed. No destructive remote GC is enabled by D04. D14 must settle attempt protection and safe reclamation for this layout before enabling GC; the current naming decision is not a waiver of GC-002. A collector cannot treat an object as orphaned merely because the current committed manifest does not reference it. Failed/ambiguous publications require reconciliation; cleanup needs a proof that no authorized publisher can reference the staged objects.

## GC-002 policy

Two-stage conservative mark/claim and sweep. Pin acquisition, publication-intent registration and GC claims must serialize on compatible shard-level retention state. The collector claims eligible generation/object groups durably, verifies current authoritative pointer and protected manifests, then deletes only proven unreachable objects. Claims survive collector crashes; stale collectors cannot extend their deletion sets. Storage listing is candidate discovery, never proof of committed state.

**Mandatory safety invariant:** no successful publication may introduce a reference to an object after it becomes GC-claimed. Every publishing path—including merge, import, initial provisioning, writer takeover and restore—must participate. A time grace period, two scans, or an etcd snapshot alone does not establish this invariant. If proof or provider qualification is incomplete, disable destructive remote GC and conservatively retain objects.

## Failure behavior

ObjectStore unavailable: existing fully verified local snapshots may remain readable under retention contract; no new durable publication or cold bootstrap. etcd unavailable: destructive GC suspended. Missing object/digest mismatch: fail snapshot materialization and report integrity failure. Interrupted GC: idempotent resume. Publication-pointer CAS conflicts: reconcile exact pointer. Local cache eviction is independent of remote GC.

## Acceptance

Publication crash pre/post CAS, ownership transfer with unresolved intent, snapshot pin vs GC claim, intent registration vs GC claim, shared immutable objects, stale collector, partial deletion, corrupted object, inconsistent listing, etcd restore, remote outage, expired cursor and reader failure with retained snapshot. Real RustFS/S3-compatible conditional-update qualification is mandatory.
