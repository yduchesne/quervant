# D02 — Distributed index catalog, identities and immutable routing topology

**Binding detailed implementation and qualification plan for a low-reasoning coding agent.**
**Repository:** `yduchesne/quervant`
**Planning date:** 2026-12-04
**Work package:** D02 in `docs/distributed/ROADMAP.md`, not GitHub PR number 2.
**Authorized branch:** `dev/distributed-d02-catalog-topology`, created from verified post-D01 `main`.
**Toolchain:** Rust **1.98.1**, exclusively; no other compiler acceptance dimension.
**Planning assumption:** the maintainer has authorized planning as though D01, including F1/F2, is merged. At inspection, PR #148 was still open; its actual merge SHA was not known. This is NOT authorization to merge #148, stack on its unmerged branch, or bypass hosted qualification. P0 requires the real accepted merge.
**Disposition at authoring:** DESIGN ONLY; implementation, local execution, hosted execution and independent acceptance have not occurred.

## 0. Binding execution contract

> **Continuous execution authorization:** Once the maintainer instructs you to execute this plan, execute all prescribed stages and routine checkpoints without asking for reconfirmation. Continue automatically after successful preflight, stage completion, applicable AUTO-RESOLVE decisions and ordinary verification. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents it. Record the obstacle and continue all demonstrably independent safe authorized work. Do not reinterpret an informational checkpoint as a request for approval.

This document makes the substantive choices. The coding agent implements them; it does not design an alternate persistence, routing, authorization, retry, deployment, dependency, or lifecycle protocol. Use the decision matrix in §13 before acting on exceptions. Unknown conditions not exactly covered by that matrix are HARD STOP for dependent work; they never constitute discretion to improvise. Follow the most restrictive applicable row. No weakening of tests, thresholds, proof obligations or policy. A failed mandatory gate remains failed/blocked until legitimately resolved. Preserve all attempts and evidence.

**First action: synchronize and verify the merged D01 baseline (§10.1).** Then construct the counterexample inventory (§3 and §10.2), implement the QA admission extension before executable etcd acceptance is added, and follow the staged sequence. Run focused checks while implementing. Do not repeatedly run terminal QA on unfinished candidates. Freeze one complete candidate, then execute the affected-package verification and actual etcd acceptance in §11. Hosted CI owns broad workspace and selected RustFS/benchmark-regression checks. No local workspace sweep, RustFS suite, benchmarks, timing study, profiler, comparative run or production infrastructure provisioning is authorized. The only actual service under D02 local acceptance is an isolated, disposable etcd test fixture.

Do not merge, mark the work package DONE, release, edit rulesets/branch protection, change existing PR #148, or start D03. Open one PR against main after local work is qualified (or accurately report a blocked draft). Source/architecture acceptance is a separate reviewer gate.

## 1. Current source, authority and bounded planning decisions

### 1.1 Inspected baseline identities

At authoring, GitHub reported:

| Item | Observed identity |
|---|---|
| Actual `main` / PR #148 base | `42cee207737f6c6f3680e90615fbda71bfaa93a3` (PRE-D01 prerequisites merged) |
| D01-F2 locally qualified source | `741da1151ced6190dbf49176ea1bf399abdd64ac` |
| D01-F2 tested tree (reported) | `882a3f7096ab38797fab03100e25a245b9fb6fc1` |
| D01 accepted review head / planning source | `b78133fae198719eb44af60aa6c5cece801aa26c` |
| PR #148 at inspection | open, unmerged; F2 source accepted in independent source review; hosted completion must be checked at P0 |
| D01 hosted run under review | `47469221263` (do not assume final conclusion from planning snapshot) |
| D02 runtime at inspected D01 head | absent; no `catalog` module, etcd adapter, etcd test roster or catalog authority |

Read the actual post-merge `main` and inspect its exact source before execution. P0 must verify #148 merged, F2 implementation and tests preserved, selected hosted gates accepted, and all authoring facts still applicable. A merge/squash producing source-equivalent inputs is acceptable under M02 with proof, not by comparing abbreviated commit IDs. Never invent the actual merge commit SHA. Do not treat historical D01 QA reports as evidence for D02.

Normative source and design: `AGENTS.md`; `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (especially §§3A–3G, 17–20, 27, 29–30, 37–40); `docs/TESTING.md`; `docs/QA_EXECUTION_POLICY.md`; `docs/RUST_TOOLCHAIN.md`; `docs/ARCHITECTURE.md`; `docs/ROADMAP.md`; `docs/distributed/{README,ROADMAP,W0-CONTRACT-REVIEW,01-TOPOLOGY-PLACEMENT,04-AVAILABILITY-OPERATIONS,05-STORAGE-GC,06-SAFETY-PROTOCOLS,09-SERVICE-PROTOCOLS,10-CROSS-INDEX-FOUNDATION}.md`; `docs/INTEGRATION_ROADMAP.md`. D01/F1/F2 plans and receipts are preserved history; this plan owns the new D02 delta only.

### 1.2 Current implemented facts and reuse

| Existing implementation | Verified source boundary | D02 rule |
|---|---|---|
| Standalone core schema, field types/cardinality/flags/postings detail | `crates/quervant-core/src/contract/{schema,document,value}.rs`: `Schema::new`, `Schema::fields`, `primary_timestamp`, `FieldDefinition`, `FieldOptions`, `PostingsDetail`, `DocumentKey::new/as_str` (1..1024 UTF-8 bytes) | Reuse, never implement another core schema validator or normalize document keys. |
| Analyzer identity and canonical descriptor | `analysis/registry.rs`: `AnalyzerRegistry::builtin`, `SchemaAnalyzerBindings::resolve`, `AnalyzerDefinition::fingerprint`; `segment/schema.rs`: `CodecSchema::from_contract/encode/decode`, dense fields, descriptor v1/v2, `FieldBinding` | Persist the existing canonical descriptor, bind exact analyzer id/version/fingerprint; do not invent independent field tags, analyzer semantics or core format. |
| Bounded core decoding | `segment/limits.rs`: `SegmentLimits::{new,with_max_decoded_entries,with_max_single_allocation,with_max_section_decode_bytes}` | Use bounded decoder; catalog limits are additional outer constraints, not changes to core limits. |
| D01 transport security and contracts | `quervant-distributed/src/rpc/{tls,client,server,codec}.rs`, `service/**`, `proto/internal/v1/control.proto` | Preserve exactly; reuse `ClientTlsMaterial::new` and crate-private `client_tls_config` for etcd client TLS construction. Do not expose catalog via D01 control RPC. |
| D01 foundation and dependencies | `crates/quervant-distributed/Cargo.toml`: exact Tonic/tonic-prost 0.14.9, Prost 0.14.4, Tokio 1.53.3, SHA2 0.11.0, tracing, vendored protoc 3.2.0, rcgen/tempfile dev; workspace resolver 3, edition 2024 | Extend Distributed only. No new core/objectstore dependency. Reuse pinned versions. |
| Existing storage/publication/readers | core `index/current.rs`, `remote/publication.rs`, `segment/manifest.rs`, PIT/query contracts identified in W0 | No reads/writes to shard objects, no new pointer, no storage generation/ownership claim. D04/D05/D14 remain owners. |
| Current QA | `tests/qa/classify.py` admits only DOCS/RPC/BENCHMARK/FULL, `check_gate.py` literal job table, `.github/workflows/ci.yml` scope/workspace/RustFS/adapter/Python/aggregator | Add mandatory etcd real-boundary job, with exact admission policy (§8); preserve all existing gates. |

### 1.3 Scope decisions made by this plan (maintainer approval of plan authorizes these, not the coding agent)

- D02 provides a trusted embedded Rust catalog API backed by **real etcd v3**. No new network service on Quervant, no public HTTP/gRPC admin API, no D01 capability IDs, no pretending metadata is shard readiness. etcd is the only durable authority for catalog metadata; local memory is never authoritative.
- One logical Quervant cluster per fixed namespace in a configured etcd cluster. Use independent immutable logical `ClusterId`, `IndexId`, and qualified `LogicalShardId`. Persist and check the physical etcd cluster identity too. Allocate index IDs monotonically in a transaction; permanent tombstones and operation receipts are never reclaimed in D02. Disaster restore protection beyond native-cluster mismatch is D14, not implied by an ID counter.
- Catalog metadata is per-record KV data; no giant read/overwrite of the whole catalog. One small revision/allocation record serializes mutations, not reads or future placement/shard data. Atomic transactions maintain the name index, entry, schema history and immutable operation receipt. Bounded explicit MVCC views and keyset pages avoid unbounded scans; no watch/cache until D03. No implicit retry on compare failure or ambiguous mutation.
- Catalog creation and deletion in D02 are **metadata-only, never-provisioned**. D02 can enter `Creating`, `DeletingUnprovisioned`, `Deleted`; no `Provisioning`/`Active`/readiness transition, physical side effect, or generic finalizer for provisioned indexes. Rename and schema replacement allowed only in `Creating`. Later work must explicitly extend lifecycle and ownership/fencing; no evidence from D02 authorizes actual shard deletion. This conservative specialization is required to keep D04/D13/D14 safety boundaries intact.
- Initial routing uses exact SHA-256 over `DocumentKey::as_str().as_bytes()`, first 8 digest bytes as unsigned big-endian, modulo fixed shard count. Routing version 1; no custom routing keys or re-sharding. Ascending numeric index ID is the deterministic cross-index tie order within one cluster; D08/D10 consume it later.
- Catalog stores core canonical schema bytes and SHA-256 digest, uses only pinned built-in analyzer definitions. Schema version/history changes are allowed only before provisioning, never silently change an existing committed generation. Query/operator capability set is intentionally empty/unimplemented; metadata is not executable query authorization. D08 reserves a typed selector/resolver seam with an explicit authorization input, no implementation in D02.
- Trusted operator provisions etcd with explicit CA, mTLS and etcd RBAC. No root credentials in ordinary catalog access, no ambient credentials/passwords, no plaintext production endpoint. A single explicitly configured endpoint is sufficient for D02; multi-member failover/elections, auth lifecycle and multi-tenant authorization are separate work. No automatic bootstrap on `open` or missing data.
- Dependency choice: exact `etcd-client =0.20.0`, `default-features=false`, features `["raw-channel"]`, using the existing Tonic TLS channel. This is the inspected upstream v0.20.0 API, not a custom etcd protocol or a new TLS stack. The crate's own codegen requires `PROTOC`; prescribe the existing vendored 3.2.0 executable from Cargo's resolved host package, explicitly exported for Distributed builds (§9.2). Do not install arbitrary system protoc, fork upstream, or introduce an alternate library. This is a **new explicit build prerequisite for Distributed/workspace commands**, not standalone core. Local/CI proof of pinned library resolution and API compatibility is mandatory before using it; missing/incompatible sources trigger M05/M06.
- Real acceptance uses one actual **etcd v3.6.17** process (Linux x86_64 qualification host) per isolated fixture, official release archive SHA-256 pinned in §9.3, with actual persistent data dir, TLS/etcd RBAC, restart, concurrent clients and deterministic tests. No Docker dependency or external live cluster; no RustFS interaction. Single-member process durability is not quorum/HA proof. D03 later qualifies real multi-member failover. No invented digest, no floating etcd version.
- QA routing: retain four existing scopes, explicitly classify all D02 catalog/harness paths conservatively FULL (current unknown-path fallback already does this); require new `etcd-catalog` job for RPC **and** FULL, since shared Distributed manifest/lib/TLS changes admitted by RPC can affect the adapter. BENCHMARK-only and DOCS omit etcd. Keep all existing selection rules. Do not add a new scope just to avoid FULL on this PR; the QA policy changes themselves require FULL.

## 2. Scope, files and ownership

### 2.1 Exact allowed paths

Relative to repo root. New source files listed are the only new production modules. Private helper names may vary only where expressly mechanical under M04; no duplicate implementation.

```
Cargo.lock
crates/quervant-distributed/Cargo.toml
crates/quervant-distributed/src/lib.rs
crates/quervant-distributed/src/catalog/mod.rs
crates/quervant-distributed/src/catalog/types.rs
crates/quervant-distributed/src/catalog/schema.rs
crates/quervant-distributed/src/catalog/codec.rs
crates/quervant-distributed/src/catalog/kv.rs
crates/quervant-distributed/src/catalog/etcd.rs
crates/quervant-distributed/src/catalog/store.rs
crates/quervant-distributed/src/catalog/selection.rs
crates/quervant-distributed/src/catalog/tests.rs
crates/quervant-distributed/tests/catalog_contract.rs
crates/quervant-distributed/tests/catalog_etcd.rs
crates/quervant-distributed/tests/catalog/fixture.rs
crates/quervant-distributed/tests/catalog/pki.rs
tests/etcd/protoc-path.py
tests/etcd/install-fixture.sh
tests/etcd/run.sh
tests/qa/check_gate.py
tests/qa/test_gate.py
tests/qa/test_classifier.py
tests/qa/test_workflow.py
.github/workflows/ci.yml
README.md
docs/QA_EXECUTION_POLICY.md
docs/TESTING.md
docs/distributed/D02-CATALOG-TOPOLOGY.md
docs/distributed/ROADMAP.md
docs/distributed/01-TOPOLOGY-PLACEMENT.md
docs/distributed/04-AVAILABILITY-OPERATIONS.md
docs/distributed/09-SERVICE-PROTOCOLS.md
docs/distributed/10-CROSS-INDEX-FOUNDATION.md
docs/INTEGRATION_ROADMAP.md
docs/pr-artifacts/d02-catalog-topology/*.md
```

`src/lib.rs` only add `pub mod catalog;` and accurate status/doc sentence. `Cargo.toml` only prescribed dependency; root lock solver-produced additions. The classifier implementation `tests/qa/classify.py` **does not need modification**: catalog paths and tests/etcd paths are already OTHER and thus FULL; add regression proofs to `test_classifier.py`. The policy extension is the new job admission and fail-closed aggregator table. If exact current classifier unexpectedly admits these paths under a scope that does not run etcd, STOP M19; do not silently broaden or redesign classifier. `docs` changes narrow cross-links/ownership/contract status; do not rewrite prior approved designs or historical receipts. Evidence Markdown under D02 only.

### 2.2 Frozen paths

All other files, especially `crates/quervant-core/**`, `crates/quervant-objectstore/**`, `crates/quervant-distributed/src/{rpc,service}/**`, D01 build.rs and proto, D01 test harness/tests, D01/F1/F2 artifacts, root `Cargo.toml`, `.cargo/**`, `rust-toolchain.toml`, `install.sh`, `tests/toolchain/**`, all `benchmarks/**` and standalone adapter lockfiles, comparative workflow, `tests/rustfs/**`, other QA scripts and policy thresholds. No changes to existing lint/coverage exclusions. Do not add features to core, `unsafe`, a second storage engine, a schema serializer that replaces core, or a public raw KV client escape hatch.

### 2.3 Cross-component impact

| Component / boundary | Change | Protected invariant / verification |
|---|---|---|
| Catalog values and etcd keys | New versioned strict envelope and domain record codec | Canonical bytes, corruption/version refusal, cross-key agreement; U06–U12/R06 |
| Identity/routing | Typed IDs, fixed shard map, byte exact key hash | Same key same shard across rename/restart/node changes; no reuse; U01–U05/R01–R04 |
| Catalog service API | Explicit bootstrap/open/view, lookup, page, schema versions, mutation receipt and conditional operations | All-or-none name/index/schema/receipt, no accidental recreation, no post-provision mutation; U13–U25/R01–R08 |
| Adapter / actual etcd | Bounded linearizable Range and Txn, mTLS + RBAC, pinned identity, timeout, no hidden retry | Real process, persistent restart, race, denied operations, compaction, outage; U26–U30/R01–R10 |
| D01 RPC and service | None, except reuse of TLS builder | Existing N01–N19/F1/F2 regression via local package + hosted workspace |
| Core schema/analysis | Reused public validated contract and codec | Standalone graphs byte-identical; literal typed roundtrips, reduced postings detail, analyzer mismatch; U06–U09 |
| Storage / shard lifecycle | None | No ObjectStore, directory, CURRENT, lease, installed authority or READY claim. D04/D05/D14 own these. |
| D08 selection | Reserve explicit typed authorization-dependent interface only | No implementation, no expansion or implicit visibility, no public query API; U31 |
| QA admission / aggregation | Add real etcd job and proofs | Correct selected/skipped table, no bypass/duplicate triggers; Q01–Q06/H01–H03 |

No on-disk core format or data migration; new etcd namespace format v1 only. No compatibility claim for unknown future formats. Retire/rewrite catalog data only under a separate explicit migration/recovery plan. Never delete catalog data as rollback. A code rollback leaves records intact; an older binary without D02 cannot provide catalog operations. Operational rollback means stop new catalog operations, preserve metadata and hand off to maintainer; no forced bootstrap or database reset.

## 3. Falsifiable invariants, state transitions and proof obligations

| ID | Invariant | Positive and adversarial oracle |
|---|---|---|
| I01 | Logical cluster identity is distinct from physical etcd ID; opening is read-only, missing/wrong metadata never initializes; bootstrap only explicit empty-namespace CAS. | U01,U13,U14,R01,R07,R09: exact namespace/value, empty/wrong/orphan/concurrent bootstrap, restored different native identity refused. |
| I02 | Index identity is allocated once, monotonic, independent of name/schema. Tombstones never disappear/reuse; name binding unique and transactional. | U02,U15–U21,R02–R05: rename, duplicate name races, delete/recreate same name, exact ID/order, stale writer refusal. |
| I03 | Qualified shard identity includes cluster/index/shard. Routing fixed and versioned; byte-exact key, no normalization or placement dependency. | U03–U05,R02,R04: independent SHA fixtures, composed/decomposed UTF-8, same shard number under different index IDs, boundaries. |
| I04 | Core schema semantics and analyzer identities preserved; immutable per-version canonical descriptors and fingerprints. | U06–U09,U19,R02,R06: order-independent core descriptor, reduced detail, invalid schema/normalizer, mismatch, corrupt/missing descriptor, history at pinned revision. |
| I05 | One etcd transaction commits all catalog mutation records and durable operation receipt or none. Guard observed revisions and expected entry version. | U15–U23,R03,R04,R05,R08: literal compare/put/delete lists, failed compare leaves all bytes unchanged, concurrent operations, restart and replay. |
| I06 | Explicit metadata-only lifecycle; cannot advertise readiness, mutate after deletion or remove a name before final metadata tombstone. | U18–U21,R02,R04: Creating -> DeletingUnprovisioned -> Deleted; no physical operations; name reserved until final. |
| I07 | A view binds exactly one logical catalog version and physical MVCC revision. Every dependent read uses that revision, never latest fallback; page/lookup cannot substitute recreated ID. | U24–U25,R02,R06,R08: held old view across rename/update/delete, exact historical pages and schemas, compaction error. |
| I08 | Persisted bytes/keys are bounded, strict versioned, self-checking and canonical; bad keys, leases, inconsistent associations and unsupported formats fail closed. | U10–U12,U24–U26,R06: literal vectors, truncation, extra bytes, incorrect digest/key, cross-record mismatch, malformed count/limit and unknown version. |
| I09 | Explicit mTLS endpoint, validated native ID, bounded no-retry calls, least-privilege etcd RBAC; local/pre-send failure distinguished from uncertain mutation result. | U26–U30,R07–R10: wrong CA/DNS/client, reader/outsider refusal, outage, timeout, no fabricated commit, durable receipt reconciliation. |
| I10 | No standalone/core/storage regression or change to D01 wire/runtime. Required QA job cannot be omitted for RPC/FULL, skipped job cannot count as success. | U31, QA01–QA10, Q01–Q06, H01–H03; full actual selected regressions, exact source identities, package coverage. |

### 3.1 State and visibility model

Cluster: `Absent` (no namespace keys) -> **explicit** bootstrap transaction -> `Initialized` (meta v1, sequence 0, next index 1). Open never writes. Missing meta plus any namespace records is corruption/quarantine. Wrong logical/native identity, unsupported format or malformed record: fail closed. No restore operation, reinitialization, reset or deletion of meta.

Index: `Absent -> Creating -> DeletingUnprovisioned -> Deleted`. `Creating` supports rename and replace schema. A mutation receipt is historical evidence of one committed metadata command; it is NOT current readiness, durable shard publication or proof of current entry state. `Deleted` is terminal and query-ineligible forever for that ID. Name may be reused by a *new* ID after finalization only. The `DeletingUnprovisioned` name remains bound. No generic transition API, no external setters on lifecycle. Later D03/D04/D13 must explicitly change the stored format/transition implementation as appropriate, not use `finish_delete_unprovisioned` to skip physical safety.

Read view: admitted at one linearizable exact meta read, immutable `(logical cluster id, expected physical etcd id, mvcc_revision R, catalog_version C)`. No local cache. Every dependent Range uses `revision=R` and validates response identity/record revisions. A historical revision is an etcd metadata selection, not a retention pin or snapshot of committed shard generations. Compacted view is explicitly expired; no auto refresh, no implicit name resolution against current state.

Mutation: validate complete input -> read fresh view/meta -> read receipt for op ID at R -> exact replay or conflict if receipt exists -> read all needed validated records at R -> validate semantic preconditions -> construct one immutable bounded comparison/write list -> submit one etcd Txn -> validated successful compare means committed receipt; false compare means conflict/no writes; timeout/status/malformed confirmation after submission means unknown outcome -> caller explicitly resubmits **same operation ID and same semantic command** or reads receipt in a fresh view. No automatic loop or new ID, no request retry after ambiguous result. All mutations of catalog-owned records must compare the meta read revision; therefore concurrent catalog mutations cannot both commit against the same allocation/version state. Existing receipt must be checked before current-entry lifecycle/expected-version checks to support replay after later rename/deletion.

### 3.2 Failure behavior and authority

| Failure | Result | Durable effect / recovery |
|---|---|---|
| Invalid ID/name/shape/schema, unsupported routing or lifecycle | typed local validation/incompatibility | no Txn; no changes |
| Duplicate name, stale entry version, invalid lifecycle, absent entry | exact domain failure before Txn | no partial write |
| Same op ID, different valid command | OperationConflict | no changes, immutable original receipt |
| Concurrent Txn compare false | Conflict | none by this invocation; explicit caller may retry exact command, not automatic |
| Transport fails before any write submitted | Deadline/Unavailable/PermissionDenied as applicable | no mutation RPC from this invocation |
| Write Txn has been invoked and reply lost/timed out/malformed/untrusted | AmbiguousWrite(op_id); bootstrap has BootstrapAmbiguous | may have committed; do not report success or failure as definite, no automatic retry; check exact immutable receipt using same identity |
| Linearizable read failure, compacted view | typed unavailable/deadline/expired | no stale cache, no re-resolution |
| Key/value corruption, foreign identity, unexpected lease or unknown format | CorruptMetadata/WrongCluster/UnsupportedFormat | no write or partial success; quarantine for operator |
| Allocation/version arithmetic overflow or limits | LimitExceeded | no partial allocation, never wrap/saturate to reused ID |
| Process crash/restart | existing persistent etcd data remains authoritative | open existing expected cluster, exact replay; no process-local IDs, no reinit |
| Client cancellation after Txn invoked | caller has no outcome; same op ID required | dropping future not proof of rollback; no detached task or automatic replay |
| etcd access denied | pre-write read PermissionDenied; post-submission failure conservative AmbiguousWrite | test verifies no unauthorized change; caller must not assume post-send denial is proof unless protocol proven |
| Backend quota/large response | bounded failure, no destructive maintenance | do not compact/delete automatically; operator action outside D02 |
| Physical restore/cluster switch | detect native ID mismatch and refuse open/read | DR-002 catastrophic rollback with same identity is NOT solved. D14 must quarantine and reconcile; no D02 production DR claim. |

No shard/object I/O, durable shard publication, cross-shard transaction, query retry, watch/election/lease ownership or GC in D02. They are N/A for D02 verification, not skipped obligations. The authority model assumes a correctly provisioned etcd cluster, unique trusted credentials and exclusive use of the prescribed catalog transaction path by its writer processes. Arbitrary root tampering or a malicious/rollback-restored etcd with indistinguishable identity cannot be solved by a hash or local comparison; document residual risk and later owners. Fail closed on observed corruption; do not claim cryptographic protection against malicious etcd admins.

### 3.3 Oracles and pre-implementation gate

Before editing production code, create D02 case inventory in external evidence. For each I01–I10 map exact files, test IDs and plausible incorrect implementation. Write independent expected record/transaction/key/digest fixtures and invalid cases. Test a strict scripted KV boundary that records calls and returns independently authored observations; it must not reproduce the production mutation algorithm as its oracle. At least one negative per high-risk path (stale compare, replay different command, missing schema, deleted-name substitution, prefix bootstrap orphan, transport ambiguous, snapshot compacted, duplicate name). Real etcd tests establish actual atomicity, TLS, authz, persistence and MVCC; fake cannot establish those. Fixed literal and finite enumerated tests suffice; no random/fuzz dependency. For deterministic small matrix loops use explicit listed variants and fixed bounds; no unbounded fuzzing. Record unanticipated contract ambiguity and apply M19 before editing dependent logic.

## 4. Domain types, routing and core schema reuse

### 4.1 Public domain types (`catalog/types.rs`)

Private fields, validated constructors, read-only getters; no `Default` for identity, version, receipt or authority. Derive `Clone/Copy/Eq/Ord/Hash` where appropriate; no raw mutable fields. `CatalogError` fixed enum with fixed short Display and std Error, no inner raw errors/credentials/record values. `Debug` for data may expose nonsecret metadata only within trusted caller; no debug of TLS keys, raw etcd errors or untrusted payload text. No code emits raw bytes in tracing. IDs typed separately:

| Type | Representation / rule |
|---|---|
| `ClusterId` | `[u8;16]`, reject all zero; parse exactly 32 lowercase hex ASCII; display exactly 32 lowercase hex. Operator supplied, never autogenerated by catalog. |
| `IndexId` | nonzero `u64`, allocated by meta.next_index only; canonical text exactly 16 lowercase hex (big-endian numeric order). Public `new(u64)`/parse for references cannot allocate a record. `Ord` ascending u64. |
| `OperationId` | `[u8;16]`, nonzero, 32 lowercase hex; caller generated/retained before mutation; opaque correlation/idempotency key, separate from index and D01 request IDs. |
| `LogicalShardId` | `(ClusterId, IndexId, u32 shard_id)`; constructor via validated `RoutingTopology::shard(cid, index, n)` ensuring `n < count`. No node ID, epoch or placement fields. |
| `IndexName` | ASCII 1..63 bytes; first `[a-z0-9]`, rest `[a-z0-9_-]`; case-sensitive exact lowercase, no folding/trimming/slash/path escape/Unicode. No reserved wildcard name. |
| `CatalogVersion` | `u64` logical sequence, zero only fresh meta/view; increment checked by every successful metadata mutation, not etcd global revision. |
| `EntryVersion` | nonzero `u64`, exact catalog version of last successful entry mutation. Used as optimistic precondition; independent of schema version. |
| `SchemaVersion` | `u64` 1..=1024, initial1, checked +1 for actual replacement; no reuse/rollback of version; cap is initial operational policy, not core format ceiling. |
| `RoutingTopology` | shard_count `u32` 1..=1024, hash enum `Sha256FirstU64BeModuloV1` tag1, routing_version u64 exactly1. Immutable in D02. |
| `IndexLifecycle` | stable tags `Creating=1`, `DeletingUnprovisioned=2`, `Deleted=3`; all other tags incompatible/corrupt (no unknown-success fallback). |
| `CatalogView` | immutable logical and physical cluster identity, positive `i64` etcd MVCC revision, logical catalog version; private construction by successful read; getters only. |
| `IndexMetadata` | cid, index id, exact name, lifecycle, entry_version, current schema version+SHA, routing topology. No effective query capabilities, readiness, placement or shard generation. |
| `CatalogEntry` | metadata plus validated `SchemaDescriptor` (current). Historical `get_schema` returns descriptor bound to index/version, no storage generation. |
| `CatalogPage` | view, <=32 validated entries sorted ascending IndexId, `next_after: Option<IndexId>`; includes Deleted records (trusted admin inventory). |
| `MutationReceipt` | historical result per §5.2; read-only, exact replay equality, not a current-entry response. |

Errors (not D01 wire errors; no numeric assignments on RPC): `InvalidInput`, `LimitExceeded`, `UnsupportedFormat`, `IncompatibleSchema`, `CorruptMetadata`, `WrongCluster`, `NotInitialized`, `AlreadyInitialized`, `NotFound`, `NameConflict`, `StaleEntry`, `InvalidLifecycle`, `OperationConflict`, `Conflict`, `SnapshotExpired`, `Deadline`, `Unavailable`, `PermissionDenied`, `AmbiguousWrite(OperationId)`, `BootstrapAmbiguous`. Fixed messages correspond to names; `AmbiguousWrite` retains only validated op ID, no raw backend errors. Invalid persisted bytes map CorruptMetadata, well-framed unsupported version UnsupportedFormat, recognized schema incompatible with current approved registry IncompatibleSchema; no raw core errors in public formatting. A structurally invalid caller input maps InvalidInput or LimitExceeded, not corruption. D02 does not extend `service::ErrorCode` or D01 proto.

### 4.2 Routing algorithm and frozen reference vectors

`RoutingTopology::new(count)` rejects 0/1025/u32::MAX, stores hash=1/routing_version=1. Decode validates exact version/hash, never clamps. `route(&self, cid, index_id, &DocumentKey) -> LogicalShardId`:

```rust,ignore
let digest = sha2::Sha256::digest(key.as_str().as_bytes());
let first: [u8; 8] = digest[..8].try_into().expect("fixed SHA-256 output");
let n = u64::from_be_bytes(first);
let shard = u32::try_from(n % u64::from(self.shard_count)).expect("validated shard count");
// constructor binds cid, index_id, shard; no other inputs
```

No hashing index/name/shard count/cluster ID into key; identical keys on different indexes with same count can select same shard number but have distinct qualified identities. No lowercase, trimming, normalization or analyzer use. DocumentKey already validates 1..1024 bytes, includes valid UTF-8; use exact bytes even if control characters. Routing must never depend on node placement, process hash seed, etcd revision, or schema. A requested shard enumeration is `0..count` ascending; derive on demand, do not persist separate mutable shard rows in D02. No hash or routing version change operation. A future migration must create a new reviewed contract. For cross-index result order, `IndexId::Ord` compares numeric ascending (fixed-width hex lexicographic and big-endian byte order equivalent); future comparator sorts requested keys, then index ID then byte-exact DocumentKey (shard not ahead of key). D02 tests identity and ordering only, not query/cursor execution.

| Key literal (UTF-8) | First 8 SHA-256 bytes (hex) | Shard N=1 | N=3 | N=16 | N=1024 |
|---|---|---:|---:|---:|---:|
| `a` | `ca978112ca1bbdca` | 0 | 1 | 10 | 458 |
| `abc` | `ba7816bf8f01cfea` | 0 | 0 | 10 | 1002 |
| `quervant` | `3987454e0a7bc9f8` | 0 | 0 | 8 | 504 |
| `A` | `559aead08264d579` | 0 | 0 | 9 | 377 |
| ` a ` | `cbf7f30004f3667c` | 0 | 2 | 12 | 636 |
| U+00E9 | `4a99557e4033c353` | 0 | 0 | 3 | 851 |
| U+0065 U+0301 | `bf12767b0f2a56b2` | 0 | 0 | 2 | 690 |
| 1024 ASCII `x` bytes | `49abd65bbf7f7e40` | 0 | 1 | 0 | 576 |

These literal fixtures were computed independently with Python hashlib at plan authoring. The Rust test must use the table values, not call the production route or a copy of it for expected values. Test repeated calls, rename/schema update and restart.

### 4.3 SchemaDescriptor (`catalog/schema.rs`)

Use `quervant_core::contract::schema::Schema` as the trusted API input. Do not accept caller-supplied serialized schema bytes as a mutation input. `SchemaDescriptor::from_schema(&Schema) -> CatalogResult<Self>` owns canonical `Vec<u8>`, `[u8;32]` SHA-256 and decoded `Schema` (or canonical `CodecSchema` plus an exact reconstruction getter). Private fields; equality is canonical bytes; SHA is not a substitute for byte equality. Use these exact bounds:

- 1..=128 fields; field name 1..=128 UTF-8 bytes, no NUL; preserve byte order and spelling; primary timestamp validated by core. Names are not etcd path components. No case folding.
- Optional analyzer/normalizer ID 1..=64 ASCII bytes. Only `AnalyzerRegistry::builtin()`; no registry injection, external analyzer installation, dynamic configuration, or arbitrary code. Require explicit analyzer on indexed Text, explicit normalizer on indexed Keyword (D02 conservative admission; avoids implicit analyzer fallback); nonindexed lexical fields may omit it. Reuse core validation, do not silently fill defaults. Use `SchemaAnalyzerBindings::resolve(schema, &registry)` then `CodecSchema::from_contract(schema, &bindings)` then `codec.encode()`. Core already resolves Keyword normalizer compatibility and pins id/version/both pipelines/domain-data fingerprint.
- Descriptor bytes 1..=32,768. Reject over-bound before persisting. Hash exactly `Sha256::digest(&bytes)`; no domain prefix for the **core descriptor fingerprint**. This is catalog identity of the core descriptor, not a new on-disk segment format. Do not claim a future shard manifest is compatible until D05 verifies its actual schema.
- On read, check descriptor length and digest before decode. Use `SegmentLimits::new().with_max_decoded_entries(128).with_max_single_allocation(1_048_576).with_max_section_decode_bytes(1_048_576)`; verify resolved source semantics at P0. Do not use default unbounded-by-catalog entry limits. Accept core descriptor versions 1 and 2 (existing v1 default/v2 reduced postings detail); other version => UnsupportedFormat. Malformed => CorruptMetadata. Decode with `CodecSchema::decode`.
- Reconstruct `FieldDefinition` for each decoded field using actual `name`, `field_type`, `cardinality`, `options`, `postings_detail`, analyzer/normalizer IDs (if present); translate primary timestamp field ID back to exact field name via `codec.field(id)`. Call `Schema::new`; then validate the above admission bounds, resolve built-in registry, reconstruct canonical `CodecSchema` and encode. Require exact original bytes and exact fingerprint. Compare persisted binding id/version/fingerprint to the resolved core descriptor; same name/version but different fingerprint is `IncompatibleSchema`, never silently reinterpret. A structurally valid but noncanonical ordering/duplicate/unsupported field combination is `CorruptMetadata`. Do not hash Debug, serialize Rust enum discriminants, change core schema tags, or reimplement analyzer fingerprints. Both index and search pipelines are included in core AnalyzerDefinition fingerprint; preserve it exactly.
- Create/replace compares exact canonical bytes; equal replacement is `InvalidInput` (no meaningless version increment). Schema record immutable per version; old bytes stay addressable even after replacement or tombstone. D02 does not perform compatible schema migration on provisioned indexes or store document data. Field addition/removal/type/analyzer changes are accepted only in `Creating`, where no shard data can exist under D02. Future code must not call this operation after provisioning.

Test fixtures: schema A contains `title` Text Single indexed+stored with analyzer `standard`; `tag` Keyword Multi indexed+columnar with normalizer `keyword`; `ts` Timestamp Single indexed+columnar primary timestamp; `n` I64 Single stored+columnar. Schema B changes `n` to U64 and `title` to `PostingsDetail::DocsAndFreqs`; all else same. Reverse declaration order => exact same bytes/fingerprint as A; B differs. Validate v1/v2 by checking core descriptor initial u16 little-endian (do not change core codec endian). Construct all 11 core FieldType variants in legal combinations, both cardinalities, legal postings details and explicit invalid combinations. For a simple independent vector, one field `n`, I64 Single, stored-only (`indexed=false, stored=true, columnar=false`), no timestamp, no bindings, Positions: see literal byte/digest appendix. Test corrupted fingerprint, binding version and fingerprint mutation (recompute catalog envelope hash in fixture only), unsupported descriptor version, truncation/extra bytes, field-count/size boundaries, missing/invalid analyzer. Reopen uses same validation path as create. Never make incompatible old data readable by choosing a different registry.

## 5. Persisted catalog format and atomic transaction model

### 5.1 Namespace and record keys

Use one fixed logical cluster namespace `/quervant/v1/` per etcd deployment. Catalog prefix `P = b"/quervant/v1/catalog/"`. Exact key constructors return owned bytes from typed IDs/names; no raw prefix accepted through public API. Keys and values are durable, lease=0. All catalog records are versioned envelopes (§5.2). No separate per-shard record, watch state, placement, lease, publication intent or ObjectStore pointer.

| Key (relative to P) | Meaning | Lifetime |
|---|---|---|
| `meta` | one immutable cluster binding plus mutable allocator/catalog sequence | create-only bootstrap, then CAS replacement on every successful metadata mutation; never delete |
| `indexes/<index-id-16-lowerhex>` | one index record, current lifecycle/name/schema reference/routing | first create at allocated ID, mutate only prescribed transitions; never delete |
| `names/<exact-lowercase-index-name>` | unique name -> index ID | create only if absent; rename or final tombstone deletes exact old key atomically; no lease |
| `schemas/<index-id-16-lowerhex>/<schema-version-16-lowerhex>` | immutable descriptor record | create once, never overwrite/delete |
| `ops/<operation-id-32-lowerhex>` | immutable committed mutation receipt | create once, never overwrite/delete |

`meta` is the serialization guard for **all** catalog-owned mutations. It contains logical ClusterId, physical etcd cluster ID, next unallocated IndexId (nonzero), logical catalog version (starts 0). New index ID is current next; advance using checked add; if no next representable value, refuse create (do not allocate u64::MAX and wrap). All mutations increment logical catalog version exactly once; bootstrap starts 0. Index `entry_version` equals the resulting catalog version on create/change. Independent etcd global MVCC revision is not a catalog version (other namespaces/auth/maintenance may advance it). Persisted records include logical ClusterId and own key identity; verify both when decoding. Exact name key bytes must agree with decoded name and index record's current name. Immutable schema/receipt/name values are written once per key lifetime; require KV.version=1 for immutable schema/receipt/current name mapping (name key recreated after deletion has version1). Index row version >=1; meta KV.version must equal `catalog_version + 1` when representable as i64 (limit catalog_version <= i64::MAX-1). All records require positive create_revision/mod_revision/version; create<=mod<=view revision; lease=0. Meta also requires `next_index>=1`; every existing index/receipt ID must be < next_index and entry/receipt version <= view catalog version. Use checked conversions; invalid persisted relation => CorruptMetadata. Verify expected logical and native cluster IDs, not just a valid prefix.

No permanent global count cap; bounds are per value/page/operation, etcd backend quota applies. Tombstone/schema/receipt retention grows with lifecycle activity; no automatic pruning, compaction or storage GC. The D02 metadata authority is a small control-plane serialization point, not a high-throughput data-plane write path. D13/D14 own retention/restore/maintenance sizing and proof. On quota refusal fail, do not delete old records or lower limits.

### 5.2 Exact record envelope and body encoding (`catalog/codec.rs`)

The catalog codec is private, new version 1, separate from core format and RPC protobuf. Do not add serde or JSON schema dependencies. Use simple bounded binary record helpers (`write_u8/u16/u32/u64`, `read_exact`, `read_u*`, length-prefixed slice). All catalog multibyte integers **big-endian**, no native endianness. Core descriptor is opaque canonical little-endian bytes from core; do not reinterpret/re-encode with catalog endian. No variable-length integer, map serialization, float, native enum discriminant or arbitrary string conversion. All envelope fields exact:

```
magic            [u8;4] = b"QCAT"
format_version   u16 BE = 1
record_kind      u8     = table below
reserved         u8     = 0
body_len         u32 BE
body             exactly body_len bytes
checksum         [u8;32] = SHA256(b"quervant-catalog-record-v1\0" || magic..body)
```

Total record length <=65,536; header12 + body + checksum32, checked arithmetic; exact length required, no trailing bytes. Read magic/version before interpreting body; wrong magic/reserved/unknown type/wrong expected kind/bad length/hash/truncated/extra => CorruptMetadata; recognized magic unsupported version => UnsupportedFormat (do not interpret new body). Check total bound before any heap copy; lengths checked against remaining bytes and declared per-field maxima before allocation. Use `try_from`, `checked_add`, slices via `get` or checked cursor; no unchecked read, panics on adversarial bytes, allocation from attacker count or saturation. `Vec::try_reserve` optional for small bounded allocations; no new unsafe. Implement one shared encode/decode per kind; private helper `decode_checked(key, bytes, ...)` or typed callers validate key/body identity exactly. Encode deterministic and decode must consume exact bytes. Re-encode equality for schema and all catalog records (reject noncanonical encodings); no alternate order. Hash integrity detects accidental corruption, not adversarial administrator authenticity.

`cid` means logical ClusterId raw 16 bytes, `id` means nonzero u64 BE, `op` raw 16 bytes. Name enc = `u8 length` followed by exact validated ASCII (1..63), no NUL terminator. `sha` 32 bytes. Lifecycles use §4.1 tags. `kind` below stable tags.

| Kind | Body fields in exact order |
|---:|---|
| 1 Meta | `cid, native_etcd_id:u64, next_index:u64, catalog_version:u64` |
| 2 Index | `cid, id, name, lifecycle:u8, entry_version:u64, schema_version:u64, schema_sha[32], shard_count:u32, hash_tag:u16=1, routing_version:u64=1` |
| 3 Name | `cid, name, id` |
| 4 Schema | `cid, id, schema_version:u64, descriptor_len:u32, core_descriptor_bytes, schema_sha[32]` |
| 5 Receipt | `cid, op, command_kind:u8, command_sha[32], catalog_version:u64, id, resulting_name, resulting_lifecycle:u8, resulting_schema_version:u64, resulting_schema_sha[32]` |

Receipt `entry_version` getter is its catalog_version (no duplicate field). `MutationReceipt` result contains these exact historical fields; no dependence on current entry/name/schema. For a valid committed operation result, create/rename/replace schema state Creating, begin_delete state DeletingUnprovisioned, finish_delete state Deleted. Validate receipt kind/lifecycle pairing, positive version and index allocation, and cluster/key identity. Replay returns exact receipt even after later mutations; `get_receipt(view,op)` returns `Option<MutationReceipt>`, absent => None, not definite rollback if a lost acknowledgment might still be in flight. Do not validate receipt against current lifecycle or current name (historical identity), but require corresponding index ID record exists at the same view and has entry_version >= receipt version; receipt schema_version <= current schema_version. If current index later has same schema version then hash must agree; optional older schema validation uses immutable record read (required in `get_schema`, not for every receipt). Do not substitute current record as historical success.

Literal independent codec vectors in Appendix A. Unit tests check exact bytes/checksum, wrong version/reserved/kind, truncated header/body/checksum, wrong body length, extra suffix, wrong hash, zero IDs, invalid lifecycle/hash/routing tags, over-limit name/descriptor, schema SHA mismatch, invalid UTF-8, trailing body bytes, wrong key/body cluster/name/id/version. Test `decode` at every truncation of one representative valid bounded record (<=256 bytes); no panic and no partial result. Test unsupported formats separately from corruption. No custom crypto (existing sha2). `Command` digest is independent domain separator and never a security credential.

### 5.3 Public trusted Rust API (`catalog/mod.rs`, `store.rs`, `selection.rs`)

Public surface, with validated types and `CatalogResult<T> = Result<T, CatalogError>`. Use `async fn` inherent methods; no public backend abstraction. Names below binding; harmless argument ownership variations (borrow vs owned) only under M04 if required for lifetimes, not changed semantics. `EtcdCatalog` owns one private `Catalog<EtcdKv>`; `&mut self` for operations serializes one in-flight call per instance; multiple explicitly created independent instances for concurrency. Do not derive Clone of client handle or expose raw etcd KV methods. A trusted embedding application may obtain its own credentials and independent handles; this is not a tenant API.

```rust,ignore
impl EtcdCatalog {
    // Connect/configure, then read/validate existing meta. No auto-bootstrap.
    pub async fn open(config: EtcdCatalogConfig) -> CatalogResult<Self>;
    // Explicit privileged one-time bootstrap, with namespace-empty atomic compare.
    pub async fn bootstrap_new(config: EtcdCatalogConfig) -> CatalogResult<Self>;
    pub async fn view(&mut self) -> CatalogResult<CatalogView>;
    pub async fn get_by_id(&mut self, view: &CatalogView, id: IndexId)
        -> CatalogResult<Option<CatalogEntry>>;
    pub async fn get_by_name(&mut self, view: &CatalogView, name: &IndexName)
        -> CatalogResult<Option<CatalogEntry>>;
    pub async fn list_page(&mut self, view: &CatalogView, after: Option<IndexId>, limit: u32)
        -> CatalogResult<CatalogPage>;
    pub async fn get_schema(&mut self, view: &CatalogView, id: IndexId, version: SchemaVersion)
        -> CatalogResult<Option<SchemaDescriptor>>;
    pub async fn get_receipt(&mut self, view: &CatalogView, op: OperationId)
        -> CatalogResult<Option<MutationReceipt>>;
    pub async fn create(&mut self, op: OperationId, name: IndexName,
        schema: &Schema, shard_count: u32) -> CatalogResult<MutationReceipt>;
    pub async fn rename(&mut self, op: OperationId, id: IndexId,
        expected: EntryVersion, new_name: IndexName) -> CatalogResult<MutationReceipt>;
    pub async fn replace_schema(&mut self, op: OperationId, id: IndexId,
        expected: EntryVersion, schema: &Schema) -> CatalogResult<MutationReceipt>;
    pub async fn begin_delete_unprovisioned(&mut self, op: OperationId, id: IndexId,
        expected: EntryVersion) -> CatalogResult<MutationReceipt>;
    pub async fn finish_delete_unprovisioned(&mut self, op: OperationId, id: IndexId,
        expected: EntryVersion) -> CatalogResult<MutationReceipt>;
}
```

`EtcdCatalogConfig::new(endpoint, tls: ClientTlsMaterial, cluster_id: ClusterId, expected_native_etcd_id: u64)` validates explicit HTTPS endpoint, nonzero native ID, private bounded fields/redacted Debug, no role/tenant strings from D01. Accept only `https://` + authority with explicit port (DNS name or IP; bracket IPv6 per URI if actual Tonic accepts), no userinfo (`@`), whitespace, query, path except optional root `/`, fragment or ambient credentials. Maximum endpoint bytes 1024. TLS expected DNS via existing material constructor, explicit CA identity, no native roots. Normalize only optional terminal `/` (remove), never silently change scheme/host/port. Parse authority with existing Tonic Endpoint/URI validation; use structural checks plus actual Endpoint parsing, not new URL dependency. Config is a trusted operator object, not remote request input. `Debug` only fixed redacted fields/limits, not raw endpoint or PEM. Native etcd ID must be operator obtained from a separate trusted provisioning record/endpoint status; never learn expected identity from whatever responds and persist it as authorization. The real fixture obtains ID from its own root-authorized readiness read after verifying process/CA.

**Reserve index-set interface:** `selection.rs` provides `IndexSelector::{Id(IndexId), Name(IndexName)}` and a private-field `IndexSetRequest` constructor validating 1..=32 explicit selectors (reject exact duplicate enum values; alias duplicates resolved/rejected by D08, not this implementation). No wildcards or expansion. Define a public trait with associated authorization scope, no implementation in D02:

```rust,ignore
pub trait IndexSetResolver {
    type AuthorizedScope: Sync;
    fn resolve_index_set<'a>(&'a mut self, view: &'a CatalogView,
        request: &'a IndexSetRequest, scope: &'a Self::AuthorizedScope)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = CatalogResult<CatalogSelection>> + Send + 'a>>;
}
```

`CatalogSelection` is a typed reserved result descriptor: same CatalogView, sorted nonempty explicit selected `IndexId` + entry/schema/routing versions/fingerprints (reuse `IndexMetadata`, no duplicate record schema). It may expose read-only getters and a validated constructor only enforcing shape (1..32, increasing unique IDs, same cluster, entry version <= view version, not Deleted/Deleting; **not** an authorization grant or active proof). Do not return it from catalog methods, implement `IndexSetResolver` for `EtcdCatalog`, implement wildcard/list-based authorization, return fake success/error stubs or advertise an operator capability. D08 owns actual authorized scope, alias policy, availability, selector fingerprint, selection and revalidation. Documentation must explicitly mark this interface reserved and subject to D08 reviewed evolution before execution. No user-query source admission in D02.

### 5.4 Command digest and replay contract

Private enum `Command` variants in store.rs. Canonical digest computed only after caller input and schema descriptor validated, before reading receipt. Prefix `b"quervant-catalog-command-v1\0"`, then cluster raw16, op raw16, command_kind u8, then exact body below (catalog BE rules and Name encoding). Hash with sha2; no Debug or serde. OperationId included even though key already includes it; never reuse it for a distinct operation. For schema bytes include u32 length then exact canonical core descriptor bytes (not merely fingerprint). Caller owns persistent op ID across transport interruption. On retry, same op ID plus semantic command yields same digest (schema declaration order irrelevant); changed expected version/name/shape/descriptor/kind gives different digest.

| Command tag | Body after prefix/cid/op/tag |
|---:|---|
| 1 Create | name, shard_count:u32, descriptor_len:u32, descriptor bytes |
| 2 Rename | id:u64, expected_entry_version:u64, new_name |
| 3 ReplaceSchema | id, expected_entry_version, descriptor_len, descriptor bytes |
| 4 BeginDeleteUnprovisioned | id, expected_entry_version |
| 5 FinishDeleteUnprovisioned | id, expected_entry_version |

Check exact receipt kind and digest (even if receipt ID matches). If already committed, return stored receipt with no new writes and no fresh version/allocation. If mismatch => OperationConflict. Before checking receipt validate syntactic/semantic caller schema, not current state. Do not generate new operation ID inside library, and do not retry automatically. If same op on different cluster it is distinct (namespaced and digest cid bound), and open/config prevents cross-cluster use. Receipt key collision with invalid envelope/foreign identity => CorruptMetadata, not overwrite. Command replay after same name reused resolves old ID through historical receipt, never new name. Mutations operate by ID with expected version, not by name lookup; create only uses name as uniqueness precondition.

## 6. Catalog persistence algorithm (`catalog/kv.rs`, `catalog/store.rs`)

### 6.1 Narrow external KV seam

Private trait `Kv` (crate-private or private, not exported) with two operations only. Use explicit owned request structures and borrowed self future type `Pin<Box<dyn Future<Output=Result<...>> + Send + 'a>>`; no new async-trait dependency. `Catalog<K: Kv>` uses it; public `EtcdCatalog` thin owner of `Catalog<EtcdKv>`, all logic here, no alternative production backend. Avoid exposing Tonic, etcd-client, generated messages or wire error types from catalog domain. Fake only at this boundary; tests of domain operations call the same production generic store methods.

```
RangeSpec { start: Vec<u8>, end: Option<Vec<u8>>, revision: Option<i64>, limit: i64 }
KvPair { key: Vec<u8>, value: Vec<u8>, create_revision:i64, mod_revision:i64,
         version:i64, lease:i64 }
RangeReply { native_cluster_id:u64, revision:i64, pairs:Vec<KvPair>, more:bool }
CompareSpec = VersionEq(key, i64) | ModRevisionEq(key,i64) |
              ValueEq(key, bytes) | PrefixVersionZero(prefix)
WriteSpec = Put(key, bytes) | DeleteExact(key)
TxnSpec { compares: Vec<CompareSpec>, success: Vec<WriteSpec> } // failure is empty
TxnReply { native_cluster_id:u64, revision:i64, succeeded:bool }
KvFailure = Deadline | Unavailable | PermissionDenied | Compacted | InvalidResponse
```

Backend method returns only sanitized typed `KvFailure`, never raw response in error. Store distinguishes range failure versus submitted mutation. For mutation, once invoking `Kv::txn` after final pre-send checks, **any** backend failure/malformed response/identity mismatch/expiry after response becomes AmbiguousWrite(op) or BootstrapAmbiguous. A verified response `succeeded=false` means no writes: `Conflict` (bootstrap map to Conflict and operator open/check; do not retry automatically). Only verified `succeeded=true`, valid native ID and positive header revision strictly greater than read R, and deadline not expired may return receipt. No `op_responses()` usage required for writes (upstream unwraps missing oneof); transaction success and header are authoritative for the prescribed writes. If response is malformed before dispatch (local invalid plan), STOP instead of constructing invalid request. Range responses validate headers, native ID, pair count, bounds, exact key/range membership, ordering, no duplicate, positive revisions/lease zero, no inconsistent `more`. Never retain partial decoded page if later validation fails. `more` exact `false` for single-key Range; no zero/unbounded limit. Check after all awaits.

Limits: 10 seconds absolute per public catalog operation (including all calls and bounded validation), 3 seconds connect; `Instant` monotonic checked; exact `now >= deadline` failure. New `Deadline` per distinct call, not per internal Range/Txn. No automatic app retries, background tasks, cache, watch, sleeps or loops other than bounded page verification. Per instance one call at a time (`&mut`); no per-operation spawning, pool or arbitrary endpoint list. One Range <=33 records, each <=65,536 bytes; set Tonic/etcd KV decode limit 4 MiB (bounded enough for 33 max plus headers), encode limit 512 KiB; explicitly constrain ordinary record reads to one, page size<=32. Real server default request cap 1.5 MiB suffices for <512 KiB Txn. Internal Txn at most 16 comparisons + 8 writes (exact rows below use fewer), <=256 KiB of key/value input aggregate, maximum key length 256. Reject impossible internal plan shape rather than silently split Txn. `meta` read and scope verification occur before each mutation; latest read is linearizable default, never `.with_serializable()`. Each `Range` at positive pinned revision uses `.with_revision(R)`. Page reads verify each row using <=2 additional exact gets; one page <= 1+1+32*2 calls plus validation (finite); deadline failure returns no partial page. No timeout extension because page is large.

### 6.2 Etcd adapter (`catalog/etcd.rs`)

Use inspected upstream `etcd-client` v0.20.0 `Client::from_channel`, `ConnectOptions`, `KvClient::{max_decoding_message_size,max_encoding_message_size,get,txn}`, `GetOptions::{with_range,with_prefix,with_limit,with_revision}`, `Compare::{version,mod_revision,value,with_prefix}`, `CompareOp::Equal`, `Txn::new().when(...).and_then(...).or_else(vec![])`, `TxnOp::{put,delete}`, response `header()/revision()/cluster_id()/kvs()/more()/succeeded()`. Verify exact installed source and required method signatures (M04 mechanical only). Use `Client::from_channel` on existing Tonic Endpoint:

```rust,ignore
let endpoint = tonic::transport::Endpoint::from_shared(config.endpoint.clone())?
    .tls_config(config.tls.client_tls_config())?
    .connect_timeout(Duration::from_secs(3))
    .timeout(Duration::from_secs(10))
    .buffer_size(8).concurrency_limit(8)
    .initial_stream_window_size(65_536u32)
    .initial_connection_window_size(262_144u32)
    .http2_adaptive_window(false);
let channel = strict_await(connect_deadline, endpoint.connect()).await?;
let client = etcd_client::Client::from_channel(channel,
    Some(etcd_client::ConnectOptions::new().with_require_leader(true)
        .with_auto_token_refresh(false))).await?;
let kv = client.kv_client().max_decoding_message_size(4*1024*1024)
    .max_encoding_message_size(512*1024);
```

This is illustrative signature-level code using the verified actual methods; all `?` map to sanitized errors. Bound `from_channel` by same connect deadline, verify `refresh_token` has no credentials and no network retry in pinned source (inspected caller.rs bypasses retry when refresh disabled or no credentials). Do not use `Client::connect` balancing, TLS default roots, password auth, `.with_user`, refresh/retry, plaintext fallback or alternate Tonic dependency. Production has only explicit mTLS connection; etcd's configured auth/CN and RBAC enforce access to catalog keys. D01's fingerprint binding is **not** etcd's identity model: etcd uses CA-issued client CN + RBAC. Distinct dedicated CA/credentials, no reuse of D01 peer roles as etcd permission. Trusted operator must ensure certificate issuance and scope, server auth enabled, exact physical/logical binding and endpoint pinned to the intended cluster. No production check pretending to prove arbitrary server RBAC configuration from a successful read; real fixture verifies enforcement. Do not accept a root token from environment or store secrets in catalog. Auth provisioning is deployment responsibility, not a product RPC. Tonic may manage physical reconnect; no application transaction replay configured. Do not allow endpoint/credentials to change on an existing handle. Unexpected native ID on a read means WrongCluster before mutation; write acknowledgment with wrong native ID is ambiguous. Server identity switching concurrently with an operation is outside supported configuration; D14 handles restore fencing/quarantine.

Use one strict deadline helper as in D01-F1 (do not modify or duplicate its reader logic; private catalog helper for own error type): check `Instant::now() >= deadline` before polling, `timeout_at`, check after ready result (also when ready error). Check immediately before publishing read results and before invoking Txn, and after response before success. If deadline expires after invoking Txn, return ambiguity, not definite Deadline. Cancellation of the async future owns/drops local call; no detached retries; operator uses same op ID. Do not assume timeout cancels a committed etcd transaction. For initial open/bootstrap: connect deadline separate from operation deadline; record both. Every backend call takes the same public operation deadline (pass through or wrap at store call site), no new 10s timer per call. Tonic configured timeout is outer transport guard, not replacement for strict local budget.

Range mapping: `GetOptions::new().with_limit(spec.limit)`, `with_range(end)` if present, `with_revision(R)` if Some. Always default linearizable; for exact read limit=1; `GetResponse.header` required, header native ID nonzero, revision >0; convert `kvs` to bounded owned data (validate length/count before clone). For range page use lexicographic ascending keys, default etcd key ordering; validate strict order, do not rely on a second sort to conceal inconsistency. Response `more` must be false for exact read; for page if true require returned count == request limit (else InvalidResponse); no `count`-based allocation. For point read missing and more=false -> absent. For bootstrap prefix probe at most one record; raw presence check even if record corrupt, don't deserialize unknown paths. Prefix end is lexicographic successor of fixed ASCII prefix (increment final slash `/` to `0`, not Unicode conversion); for index range use prefix successor as end. For boot `PrefixVersionZero` map `Compare::version(prefix, Equal,0).with_prefix()` (pinned server source `server/etcdserver/txn/txn.go` evaluates absent range against zero and every existing KV version>0; real test mandatory). Every other compare exact key; `TxnOp::put(...,None)` no lease, prev_kv etc off; `TxnOp::delete(key,None)` exact, no range/prefix delete. No nested transactions or failure writes. Prevalidate size/count with checked sums. Reject nonpositive R/invalid bounds before API call.

Error mapping before write: transport or unknown server status => Unavailable; local strict expiry or gRPC DeadlineExceeded => Deadline; gRPC PermissionDenied/Unauthenticated => PermissionDenied; historical read gRPC OutOfRange with pinned etcd exact compaction error `etcdserver: mvcc: required revision has been compacted` => Compacted/SnapshotExpired; future-revision error or other OutOfRange is not successful refresh (InvalidResponse or Unavailable, fixed typed). Verify exact pinned error text in etcd `api/v3rpc/rpctypes/error.go`/installed source; if different text in approved release only M04 mechanical exact classification with evidence, no loose substring that conflates unrelated status. No raw message retained or logged. Invalid header/count/key identity => InvalidResponse/CorruptMetadata as appropriate; native mismatch => WrongCluster. For write results any backend failure incl denied after invocation is conservative AmbiguousWrite, never silently retry. Real tests verify no change for actual denied operations; local type does not assert proof of no commit. Record bounded diagnostics only if needed: fixed operation kind/outcome, no etcd values, endpoint, name, schema, credentials or raw gRPC messages. No global tracing subscriber.

### 6.3 Bootstrap and current view

`bootstrap_new` is distinct from `open`. Operator confirms namespace is genuinely new and uses separately scoped bootstrap credential with `/quervant/v1/` readwrite permission. After successful bootstrap, discard that privileged handle and open a separate handle using the ordinary scoped writer or reader credential for subsequent operations; do not use the bootstrap credential as the normal service identity. Library never calls it from another method. Connect to explicit expected physical native ID. Use a linearizable prefix probe of `/quervant/v1/` with limit1 and exact successor; validate header identity; if any record exists, read exact catalog meta at same revision: valid expected meta => AlreadyInitialized (do not return success from bootstrap); missing/inconsistent => CorruptMetadata or WrongCluster; **no Txn**. If empty, compare prefix version==0 in one actual Txn and put exactly P+`meta` with logical ID/expected native ID/next_index=1/catalog_version=0. Failure branch empty. Verify success header rev>probe rev and native ID. Then `open` using the existing connected handle and validate fresh meta; if confirming read fails after commit, return BootstrapAmbiguous, no cleanup/reinit. `open` never creates anything. On missing meta, bounded linearizable/historical probe of *catalog prefix* at the same read revision, within ordinary scoped permissions; if any record present => CorruptMetadata (orphan state); else NotInitialized. Only explicit bootstrap may check parent namespace. A normal handle cannot infer that an empty namespace is a fresh cluster (loss/restore indistinguishable without operator); return NotInitialized, never auto-create. Bootstrap prefix compare prevents concurrent bootstrap/orphan insertion between read and write. No repair/delete of orphan keys. Bootstrap `Conflict` due concurrent prefix change is non-success; operator may `open` expected cluster to inspect, not resubmit with alternate ID.

`open` returns an already validated connected handle only after latest meta passes checks. All public read/mutation operations revalidate fresh/pinned meta as specified; do not rely on `open` alone. `view` calls `read_meta_latest(deadline)` once exact P/meta at revision None; if found validate kind, checksum, key, identity, native header, KV metadata, seq+1, next id. Build private `CatalogView { cluster_id, native_id, revision=header.revision, catalog_version=meta.catalog_version }`; retain `MetaRead` { view, meta bytes, meta mod_revision, next_index } privately for mutations. For a public method with supplied view, verify local config matches view CID/native ID and revision positive, then read meta at exact view.revision; validate same logical seq and identities. Use same deadline for entire method. If compacted, fail SnapshotExpired. If absent at selected revision => CorruptMetadata, never NotInitialized from a previously admitted view. Validate all associated pairs at the same revision, including name and schema references; no current/latest substitution. Views can be reused across trusted handles for same bound cluster, but no serialization or durable external cursors; compaction may invalidate them. No query/shard retention implied.

### 6.4 Read algorithms (all exact pinned R)

- `get_by_id`: validate view/meta. Range exact P/indexes/id. Missing with id >= next_index -> None (not allocated). Missing for id < next_index -> CorruptMetadata (IDs contiguous and never deleted). Decode record/key; ensure id<next, entry_version <= view.catalog_version, routing fixed. If lifecycle Creating or DeletingUnprovisioned, read exact P/names/record.name and require matching cid/name/id. If Deleted, optionally read name key at R: absent valid, existing mapping with different ID valid (name reused), mapping to same deleted ID => CorruptMetadata; if existing decode valid, id<next, do not recursively read another entry merely for tombstone inventory. Read exact current schema key; require exists, version/id/cid/digest exact and core compatibility; return fully validated `CatalogEntry` including descriptor. Missing/corrupt dependency never yields entry success.
- `get_by_name`: validate view/meta, read exact name binding. Absent -> None. Decode and ensure id<next. Read corresponding index exact at R and validate cid/id/name match, lifecycle not Deleted (Creating/Deleting returned as **metadata** only), current schema exact. Use internal `load_entry` with passed already-validated name record to avoid duplicate read; do not call public `get_by_id` with fresh view/deadline. A binding to missing/Deleted/wrong name => CorruptMetadata, never redirect to another ID. No case normalization. `DeletingUnprovisioned` still bound until final metadata deletion; no query admission exists.
- `get_schema`: validate view/meta, read index record at R and check bounds/identity; if unknown unallocated ID -> None; allocated missing => CorruptMetadata. If version>entry.current_schema_version -> None (not created at that view); otherwise exact schema key must exist; decode and verify fingerprint/canonical schema; if current version require digest equals index record. Older versions retained; tombstone may still expose metadata to trusted administrator. Do not substitute current bytes when old missing; no migration.
- `get_receipt`: validate view/meta, exact op key; absent -> None, present immutable v1 => validate all receipt checks incl index exists, entry_version/schema relation at R (do not re-resolve current name); return historical result. For mutation replay use same internal logic with existing MetaRead. Digest comparison independent of current name/lifecycle. No receipt sweep/list.
- `list_page`: validate `limit` 1..=32 before any I/O. Verify view/meta. Range of fixed `indexes/` prefix; start prefix if after=None; if Some(id) use `indexes/<16hex(id)>` plus byte `0x00` as exclusive lower bound (all valid keys exact fixed width, no valid suffix; reject malformed suffix returned). End prefix successor (`.../indexes0`), positive `limit+1` <=33, same R. Verify raw key format and increasing order, pair metadata, id<next, bounds for all returned pairs including lookahead; decode/validate returned first limit entries and associated name/schema at same R. Since allocated IDs are contiguous and never removed, require exact consecutive IDs: first expected 1 if no after else checked after+1; if after>=next_index-1 => expect empty, no overflow and no premature success; can return empty after validated meta without range only if after >= next_index-1 (no remaining valid allocated IDs). Require number of rows equals `min(limit+1, next_index-first_expected)` for supported catalog; missing middle/tail allocated ID => CorruptMetadata; `more` true iff additional beyond returned prefix (compare next_index relation) and returned count limit+1. Strict checks detect holes, unknown keys or duplicate. If n>limit, next_after is last **returned** ID, not lookahead; otherwise None. Return page with same view; page next uses exact same R and after. Includes tombstones, sorted by IndexId. No offset, filtering, total full scan, unbounded list or materialization. If an invalid lookahead record is returned, fail the page (validate its record envelope and key/version even if not returned; full name/schema only for returned rows). No successful partial page after deadline/corruption. Tests concatenate pages from one view; no gaps/duplicates across rename/create/delete.

### 6.5 Mutation algorithm: exact compare/write sets

Only five typed mutators. Create normalized `Command` and digest (§5.4) before I/O. Fresh MetaRead R/C; check receipt at R first (if found replay/mismatch as specified, no Txn), then validate current records, version, lifecycle. `read_entry_for_mutation` shares same `load_entry` path incl name binding and schema validation, retaining observed KV metadata for compares (name/index/current schema). Reject missing allocated index as corruption; unknown ID => NotFound. After receipt replay check and before constructing transaction, compute `C' = C.checked_add(1)` and ensure <= i64::MAX-1; create `EntryVersion(C')`. Create only: allocate meta.next_index and checked increment; otherwise next unchanged. Schema replacement checked `v+1 <=1024`. Use current exact meta bytes and mod_revision; guard all observed existing relevant records. No duplicate writes to same key. Every Txn has empty failure list. Use fixed order below for deterministic unit expectations (base common compares first, then operation-specific; writes meta, then entry, then others, receipt last). etcd atomic visibility, not order of client calls, is the correctness boundary.

**Common compares for all mutations** (always): `ModRevisionEq(meta, observed_meta_mod_revision)`, `ValueEq(meta, observed_meta_bytes)`, `VersionEq(op_key,0)`. Include exact entry mod revision and exact observed old name mod revision where current entry exists; current schema immutable record mod revision (checked) protects against concurrent out-of-band change at admission (all authorized mutations never mutate it). No blind writes. `VersionEq(absent_key,0)` for any new immutable record/name. Compare target old binding bytes as needed? exact mod revision plus valid observed bytes is sufficient under etcd MVCC; use `ModRevisionEq` for existing entry/name/schema, no extra duplicate value compares except meta as prescribed. `VersionEq(allocated_index_key,0)` and `VersionEq(schema_key,0)` before create. If allocated index/schema already exists when read at R, corruption (do not treat compare-false as legitimate conflict forever); read both exact absent keys at R prior to create. For rename/new schema also verify target absent at R before compare. If new schema version key already present while current version lower, corruption. Check expected version after validating current record and before lifecycle/name target checks; order: receipt -> index existence/corruption -> StaleEntry -> InvalidLifecycle -> command-specific invalid/no-op/name conflict/limit -> Txn. Allocation/seq overflow checked after semantic preconditions, before constructing writes. Never increment local counters on failed compare.

| Command | Read/semantic preconditions | Additional compares (in order after common) | Success writes after meta, entry |
|---|---|---|---|
| Create | name absent; if existing name binding valid and points to matching nondeleted entry => NameConflict (if malformed/orphan/tombstone mapping => CorruptMetadata); allocate next index; index and schema1 absent; valid schema/routing | `VersionEq(name,0)`, `VersionEq(index,0)`, `VersionEq(schema1,0)` | Put name binding, Put schema1, Put receipt |
| Rename | exact existing ID/version, Creating, new name differs; new name absent (valid existing mapping => NameConflict, malformed => CorruptMetadata) | `ModRevisionEq(index)`, `ModRevisionEq(old_name)`, `ModRevisionEq(current_schema)`, `VersionEq(new_name,0)` | DeleteExact old name, Put new name, Put receipt; index name updated only, schema/routing unchanged |
| ReplaceSchema | exact existing ID/version, Creating, canonical bytes differ; next schema version <=1024 and absent | `ModRevisionEq(index)`, `ModRevisionEq(name)`, `ModRevisionEq(current_schema)`, `VersionEq(new_schema,0)` | Put new schema, Put receipt; entry version and schema ref changed only; keep old schema |
| BeginDeleteUnprovisioned | exact existing ID/version, Creating | `ModRevisionEq(index)`, `ModRevisionEq(name)`, `ModRevisionEq(current_schema)` | Put receipt; entry -> DeletingUnprovisioned, name unchanged and reserved |
| FinishDeleteUnprovisioned | exact existing ID/version, DeletingUnprovisioned | `ModRevisionEq(index)`, `ModRevisionEq(name)`, `ModRevisionEq(current_schema)` | DeleteExact name, Put receipt; entry -> Deleted; keep ID/name/history/routing/schema |

Every mutation writes new meta and new entry with same `C'`, and receipt containing resulting fields/digest. For replay, zero writes. For create `entry_version=C'`, schema1/routing1/lifecycle Creating; `next_index` advanced exactly once. Name conflict check requires decode name and verify referenced entry at R (with core descriptor) before declaring legitimate conflict. On rename same name => InvalidInput, no receipt or increment; replacement equal descriptor => InvalidInput, no receipt or increment. New operations against Deleted or wrong Deleting state => InvalidLifecycle; exact historical op replay still succeeds. Name cannot be released by begin_delete; finish only after D02's special never-provisioned state, no generic active deletion. No normal `delete` API or entry physical delete.

Txn construction is pure private helper returning immutable `TxnSpec` and expected receipt; check count/key/value limits. No nested/failure operations. Send once under original operation deadline. If verified `succeeded=false`, Conflict, no new receipt/entry by this invocation; do not re-read/retry inside method, including same-op races. Caller explicitly may invoke same op after reading fresh view; identical receipt wins, differing input conflicts. `succeeded=true` with valid same native cluster and revision>R and time remaining => return local expected receipt (exact bytes committed by atomic Txn). No follow-up read required to report success (which could spuriously mask acknowledged commit), but actual tests independently read and verify. If reply invalid/lost/deadline after submit, AmbiguousWrite; no retry, no counter rollback, no repair. `get_receipt` missing in fresh view is only absence at that view, may require resubmission of exact op after uncertainty; the compare/receipt ensures no double commit. Tests must show old reader view before commit sees old name/index/schema/receipt, new view sees all new records with same mod_revision for writes; deletion absence visible atomically. No cross-store transaction.

## 7. Required test matrix (independent oracles)

### 7.1 Test implementation discipline

All ordinary tests nonignored, except `tests/catalog_etcd.rs` real-service cases explicitly `#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]`. They MUST execute in prescribed local instrumented and hosted selected real jobs; absence of env is failure when selected, not skip. D01's only ignored child entry remains unchanged and invoked by its parent tests. No test-only production bypass, no global mutable state, no mocks of `Catalog` itself. Unit tests use `ScriptKv` with finite queue of expected Range/Txn requests and literal responses; each call compares exact spec, consumes one script step, unexpected/extra/missing calls fail. Use `VecDeque`, test-owned per-case data; no replica algorithm in fake. For literal expected transaction values use independent byte fixtures/decoded explicit values; do not call production mutation builder as expected oracle. For testing exact request bytes use Appendix A values plus test-local independent encoder for fixture input only (straight literal struct pack, not shared helper). Test mutations with invalid options that never invoke backend by empty script. For race/ambiguous script set literal second fresh view representing committed or uncommitted state, not fake automatic mutation. `assert_drained()` expected call list, compare ordered exact keys/guard versions/bytes and counts. Test deadline with paused Tokio time and gated `Pending`/ready reply at exact equality; no sleeps as proof. Test public contract compile and stable identifiers; test source audit no core dependency from Distributed back into core.

### 7.2 Unit/contract cases

Implement named tests `d02_u01_*` through `d02_u31_*` (one or more functions per row; register subcases in traceability). Every listed subcase mandatory, literal expected outcomes, not a broad test name alone. Tests under catalog/tests.rs or inline module where private access needed. `catalog_contract.rs` public-only type/API/routing/schema tests; no private constructors, raw etcd seam or real fixture requirement.

| ID | Required tests and independent discriminator |
|---|---|
| U01 | ClusterId/OperationId separate newtypes, 32 lowercase hex exact roundtrip; zero, upper-case, wrong length, nonhex rejected; IndexId 0 rejected, fixed 16hex and numeric/lex order 1,2,15,16,255,256,u64::MAX. Native etcd ID 0 invalid; logical ID is not native ID. |
| U02 | Name min1/max63 valid, 0/64 invalid, uppercase, slash, dot, whitespace, leading `-`/`_`, UTF-8, NUL rejected; no normalization. Qualified index/shard identity unequal across cluster/index even equal shard no. |
| U03 | Routing literal table §4.2 all keys/counts; deterministic across repeated calls, byte-exact case/space/Unicode composition; no document-key normalization; DocumentKey 1025 invalid by core. |
| U04 | Routing count1/1024 valid, zero/1025/MAX rejected; shard n=0/count-1 valid, n=count/MAX invalid; decoded hash/routing version unknown rejected; enumeration exact count and order. |
| U05 | Numeric cross-index tie order (1<16<256), separate IDs same key independent; no dependency on name/schema/placement, topology unchanged across metadata transitions in U17–U21. No query execution test claim. |
| U06 | Schema A reverse field order canonical exact; simple nonlexical literal vector/digest in Appendix A; all legal field types/cardinalities and options preserved; exact primary timestamp; core descriptor v1 and v2 B with reduced detail. |
| U07 | Missing/unknown analyzer/normalizer, wrong keyword tokenizer, indexed lexical field without explicit binding, illegal flags/postings/primary timestamp/duplicate rejected by catalog/core; field count1/128/129, name bounds, descriptor max/one-over (isolate codec bound if valid max not reachable with chosen field constraints). |
| U08 | Persisted descriptor length/hash check, core malformed/truncated/extra, unknown descriptor version, wrong field order/ID (core validation/re-encode), noncanonical enc; valid descriptor read reconstructs original semantics. |
| U09 | Same id/version changed persisted binding fingerprint with valid envelope hash rejected IncompatibleSchema; changed version or unapproved name never accepted; no registry injection. Core unchanged. |
| U10 | All five exact record kind encodings, meta and sample vectors Appendix A; exact key grammar and prefix successor; checksums and canonical byte order; typed valid values read. |
| U11 | Every truncation of one valid <=256-byte record, extra suffix, bad magic/version/reserved/kind/len/hash, over-record-size, invalid UTF-8/name, zero IDs, unsupported tags, wrong key/foreign cid; no panic/success. |
| U12 | KeyValue metadata invalid revision/lease/version, schema/receipt immutable version>1, meta seq+1 mismatch, id>=next, invalid entry version, wrong cross-record schema/name reference; fail CorruptMetadata/WrongCluster before writes. |
| U13 | Open missing meta+empty prefix -> NotInitialized, orphan -> CorruptMetadata, wrong physical/logical ID -> WrongCluster, valid -> view; exact no Txn. Bootstrap explicit empty -> literal prefix compare+single meta Put; no implicit call from open. |
| U14 | Bootstrap existing expected meta AlreadyInitialized, other logical identity WrongCluster, orphan/missing prefix failure; compare false -> Conflict no success, lost response -> BootstrapAmbiguous, post-success confirmation failure -> BootstrapAmbiguous. No deletes or alternate ID. |
| U15 | Create on C=0 next=1: exact meta/receipt/name/index/schema reads; literal compares and puts; result id1/C1/schema1/routing1/Creating; second valid different name id2; duplicate name valid mapping NameConflict, malformed mapping CorruptMetadata, no Txn. |
| U16 | Two scripted creates see same meta; first succeeds, second false compare -> Conflict/no internal retry. Fresh explicit second command (same op) on C1 allocates id2; verify no reused/extra allocation. Allocation next=u64::MAX and C=i64::MAX-1 limit errors, no Txn. |
| U17 | Rename Creating by ID/expected version: old binding deletion/new binding put same transaction, schema/routing unchanged, new entry version; same name InvalidInput, target existing NameConflict; stale version StaleEntry, unknown ID NotFound, missing allocated ID corruption. |
| U18 | Begin delete exact version -> DeletingUnprovisioned and name remains bound; create same name conflict; finish -> permanent Deleted and only name removed; ID still readable; new create same name new ID, old cannot resolve name. Creating direct finish and any new mutation after Deleted rejected; stale expected before lifecycle. |
| U19 | Replace schema A->B Creating: immutable new key v2, old v1 intact, hash/version updated, routing unchanged; same canonical schema InvalidInput; stale version rejected; version1024 limit; existing v+1 key corrupt, no overwrite; after begin/finish reject. |
| U20 | For each five commands, exact receipt replay after later changes (same bytes/receipt and no Txn), changed valid command/expected/kind => OperationConflict, same op different input never executes. Test exact digest literal create/rename vectors Appendix A and order-independent schema input. |
| U21 | Txn false for rename/schema/begin/finish -> Conflict no retry; compare set protects meta, index, binding, current schema, newly absent keys. No failure-branch writes; check exact command-specific success writes; never deletes index/schema/receipt/meta. |
| U22 | Simulated lost ack before/after commit: first Txn returns typed backend failure/timeout, AmbiguousWrite with op; second fresh scripted view with receipt returns exact historical result, no extra Txn; alternate uncommitted case resubmits same op once, commits one result. Verify absent receipt alone not claimed definite rollback. |
| U23 | Invalid/foreign/missing Txn header, success revision<=R, expired ready reply => AmbiguousWrite; false valid reply -> Conflict. Before send read failure/deadline -> typed nonambiguous and zero Txn. PermissionDenied on read vs post-submit ambiguity. No retries/fallback. |
| U24 | Held view R/C: name/index/schema/receipt read specs use R exactly; later changes do not substitute name or ID; old schema readable; wrong supplied view cluster/version, missing pinned meta, mismatched references => fail; compaction SnapshotExpired, never latest. |
| U25 | List limit0/33 invalid before I/O; empty, singleton, exact full/no lookahead, limit+1, multiple pages including Deleted; strict ascending contiguous IDs, cursor last returned not lookahead; after max no overflow; missing allocated ID, duplicate/unordered/out-of-range/key-suffix/invalid lookahead/more mismatch => failure; later per-record error no partial page. |
| U26 | Adapter mapping helpers: Range exact vs historical vs prefix options (verify actual requests using narrow mapping test/real read), key/response size/count bounds, no serializable, header/native mismatch, immutable record checks; Txn comparison/write order/limits, no prefix deletes/leases. No raw error text retained. |
| U27 | Strict absolute helper paused time: ready before success, already expired/equality no poll, ready/error at equality fails, multiple Range calls use same absolute deadline, successful read result withheld after expiry, post-Txn ready expiry ambiguity. |
| U28 | TLS config constructor: valid explicit endpoint+port/DNS, reject http/relative/userinfo/query/fragment/path/empty/oversized/wildcard DNS/native zero; Debug redacted no material; actual invalid CA/key not accepted by connect (R07). No insecure branch. |
| U29 | PermissionDenied, Unavailable, Deadline, exact compacted status vs future revision, invalid responses; fixed public error display and Debug no raw secrets, ambiguity only after invocation. No status string leaks. |
| U30 | Test scripted call counts and resource limits: <=33 pairs/page, max value/encoded bounds, no unbounded Range/Txn, no duplicate keys/writes, one invocation of Txn, caller cancellation drops owned future; no new task/replay. Invalid input fails before I/O. |
| U31 | Public contract: core `Schema`, `DocumentKey` reused, stable typed identity/order, public trusted API exists, selector request cardinality 1..32/duplicate reject, reserved resolver trait not implemented; no new D01 methods/capabilities or public raw KV; core wrapper regression unchanged. |

Do not claim all U rows executed based solely on one test name or coverage. For multi-subcase row trace exact subcases and actual command/test symbol. If a listed impossible bound (e.g. a 32,768-byte valid descriptor given other maxima) cannot be formed through admitted fields, test exact byte limit at private decoder seam plus prove actual representability bound; do not relax production limits or fake acceptance. Use M07 narrowly.

### 7.3 Real etcd acceptance cases (R01–R10)

Every R case runs the production `EtcdCatalog` against an actual separately spawned etcd v3.6.17 OS process on loopback HTTPS, with runtime-generated PKI, actual persisted MVCC data and enabled etcd RBAC. Use the owned fixture in §9.3/9.4. Raw root-authorized inspection/fault insertion is test-only and independent of the production catalog API; never use root for ordinary product operations. Test cases independently own a temp data directory and test cluster/credentials. Use deterministic fixtures `cid=[0x21;16]`, `op(n)=[n;16]` with n nonzero; actual native ID comes from the owned etcd process; explicit different CIDs/physical IDs for mismatch cases. Names `alpha`, `beta`, `gamma`, etc. Use schemas A/B from §4.3, route keys from §4.2. Use `d02_r01_*` ... `d02_r10_*`, exactly 10 parent tests (one per row, multiple fixed subcases), each `#[ignore = "requires owned real etcd v3.6.17 fixture; run tests/etcd/run.sh"]`. All ten selected and executed, serial `--test-threads=1`, no conditional skipping. Actual readiness, test operations and cleanup must be proven. Timeouts are generous correctness watchdogs, not performance thresholds.

| ID / exact test symbol prefix | Ordered scenario / required result |
|---|---|
| R01 `d02_r01_explicit_bootstrap_is_atomic_and_open_is_read_only` | Fresh authenticated empty fixture. `open` => NotInitialized; root exact/prefix inspection proves no catalog/parent keys were created. Two independent bootstrap handles same expected cluster+native id may start concurrently at a barrier. Exactly one returns initialized handle; other `AlreadyInitialized` or verified compare `Conflict` (no success); if `Conflict`, explicit `open` expected cluster succeeds. Read raw meta: one record only, valid canonical body CID, native ID, next1/C0, KV.version=1, lease0. Repeated bootstrap returns AlreadyInitialized; `open`/`view` twice leave meta bytes/modrev unchanged. Reader cannot initialize or write (§R07). No full reset. |
| R02 `d02_r02_catalog_lifecycle_routing_schema_history_and_names` | Bootstrap; create `alpha` op1 count16 A -> ID1/C1/entry1/schema1/Creating. View V1: exact ID/name and schema, route literal keys; independently read raw entry/name/schema/receipt, check four plus meta mod revision same, lease0, exact keys. Create `beta` op2 -> ID2/C2, same doc key may have same shard number but distinct qualified identity. Rename ID1 op3 expected1 -> gamma/C3, V1 still alpha, new view alpha absent gamma->ID1, unchanged route/schema. Replace schema op4 expected3 -> B/v2/C4; exact old A and new B both readable, V1 still A. Begin delete op5 expected4 -> DeletingUnprovisioned/C5, gamma still bound, create gamma new op => NameConflict, no meta increment. Finish op6 expected5 -> Deleted/C6, old name absent, tombstone by ID1 and both immutable schemas remain. Create gamma op7 -> ID3/C7, fresh ID, no substitution of V1 or ID1. Verify all receipts and immutable original record keys, next4, no other metadata records, no shard/placement/publication keys. No-op, stale, illegal lifecycle cases fail unchanged. |
| R03 `d02_r03_concurrent_create_never_duplicates_name_or_id` | Fresh boot. Two separately connected writer handles and barrier (Tokio barrier or join of futures; no shared lock in app). Simultaneously create same name alpha with distinct op IDs A/B. Exactly one committed result, other NameConflict or Conflict; after fresh view raw inventory exactly one index/name/schema/receipt and C1/next2. Explicit repeat winning op => same receipt, no increment. Losing op same name => NameConflict if no receipt. Then concurrent create beta/gamma with two distinct op IDs; both may succeed if sequentially admitted, or one Conflict; if Conflict only explicitly retry *that same command and op ID once* after both returned; no other concurrent activity. Final IDs 1,2,3 exactly (order of beta/gamma may vary), C3/next4, three receipts, no orphan names/schema/IDs. Check actual per-transaction KV mod revisions from root independent reads and raw prefix inventory. No time-only race assertion; valid serialized outcome set fixed. |
| R04 `d02_r04_conflicting_entry_mutations_and_name_reservations` | Create alpha(ID1), beta(ID2), retain expected version for each. Two clients rename same ID1 from same expected version to different valid names gamma/delta; exactly one result, other StaleEntry or Conflict; no double rename or orphan binding. Fresh read winner name, entry version, old name absent. Explicit retry loser with same stale expected/op => StaleEntry (no receipt). Two clients attempt claim same unused target name from two different IDs using current exact versions; exactly one success, other NameConflict or Conflict. Inspect both entries and names; no duplicate binding. Then sequential begin_delete winner name and attempt conflicting create/rename to that name => NameConflict; finish releases only exact binding; new ID can claim name. No physical delete/ownership change. |
| R05 `d02_r05_receipts_replay_exactly_and_detect_changed_commands` | Fresh boot. Commit each of five commands with distinct operation IDs in lifecycle sequence; deliberately discard one successful result in test, then use independent fresh client to call exact same op/command and require original stored receipt (create replay even after rename/deletion, schema replay after later state; begin/finish same). At every replay compare meta bytes/modrev, entry/name/schema/receipt inventory unchanged. Changed valid name/schema/expected version/kind for existing op => OperationConflict, including after deletion and recreation. Test same-op concurrent identical create: one committed, other identical receipt or Conflict; explicit retry same op yields same ID, no duplicate. This real test proves durable replay, NOT actual network lost acknowledgment; scripted U22 proves classification for ambiguous response. No retries by product. |
| R06 `d02_r06_pinned_pages_compaction_and_corruption_fail_closed` | Create four entries, one tombstone, retain V with C/R; list limit2 pages sorted IDs and exact lookahead cursor, no gaps, same view. Create another/rename/update from fresh view; old V pages and exact old schema/name/receipt unchanged. Root `etcdctl compact <V.revision+1>` only after current revision known >= target and V.revision < target; read V now => SnapshotExpired (exact pinned etcd compaction status), never latest; fresh view succeeds. Next, on isolated owned fixture(s) inject with root `put/delete` (test only) one missing current schema, malformed schema envelope or hash, name pointing to wrong/tombstone ID, missing allocated index row, key/body identity mismatch; each gets CorruptMetadata/IncompatibleSchema as prescribed, no successful partial page or mutation. For each injected corruption start fresh independent fixture/subcase (or isolate distinct fresh catalog and stop using it immediately); record only redacted mutation category and unchanged meta bytes after attempted operation. No repair or auto-reset. |
| R07 `d02_r07_actual_mtls_rbac_and_wrong_identity_rejection` | Actual fixture config as §9.4. Valid writer/reader open; reader `get/list` permitted, create/rename attempted with reader cert cannot change etcd (expect post-submit AmbiguousWrite if it reaches denied Txn; if read denial before submit PermissionDenied; real expected reader has read permission, so create on free name reaches denied Txn). Raw independent root inventory unchanged; no receipt. Outsider with CA-valid cert but no granted catalog role: open/Range PermissionDenied, no writes. Root or scoped fixture checks writer cannot access `/quervant/v1/other/protected` using raw writer client, and reader cannot put catalog key; actual RBAC enabled. Client missing cert (raw TLS-only test), wrong CA, wrong DNS SAN, untrusted client cert fail handshake/connect (no product plaintext path); raw invalid status not promoted. Wrong logical cid / nonzero wrong native ID in production config => WrongCluster on read. Explicit `http://` config rejected locally. After denied attempts valid writer works and no denied metadata persisted. Record actual network/process/cert fixture facts, no raw credential bytes. |
| R08 `d02_r08_abrupt_restart_preserves_catalog_and_replay` | Create alpha count16 A, rename, replace B, create beta, tombstone beta; retain raw meta+key byte inventory, record native ID, etcd PID and committed receipts, route mapping and view revision. Kill exact owned etcd child abruptly after acknowledged transactions; wait/reap before restart, same data dir/initial cluster identity and endpoint/PKI, no wipe/restore/force-new-cluster, fresh owned PID. Actual mTLS auth still enabled (reader and outsider checks); fresh production handles open same logical/native IDs. Verify exact meta/entry/name/schema/receipt bytes, IDs, versions, tombstone, route, next allocation; exact operation replay no increment. Old view remains usable if not compacted (test disables auto-compaction; require same exact data). Create new index gets next ID, not reused. Distinguish actual process crash from objectstore or quorum claims. |
| R09 `d02_r09_orphans_and_foreign_etcd_cannot_be_bootstrapped_over` | Fresh fixture A: root creates an unrelated `/quervant/v1/other/protected` record before explicit bootstrap. Bootstrap must refuse (CorruptMetadata/no meta), existing record unchanged. Separate fresh fixture B: root creates orphan catalog key without meta, `open` and `bootstrap_new` refuse; raw bytes unchanged. Separate initialized fixture C with cid X and actual native ID; config cid Y fails, wrong expected native ID fails; bootstrap not run implicitly. Separate fresh fixture D with different actual native etcd ID but copy of valid meta/catalog bytes from C using root (fixture-only simulation of foreign restored namespace); `open` with expected old native ID fails on response mismatch; `open` with D native ID but stored C physical ID fails; no product write, copied data unchanged. Do not use real restore or claim protection against rollback with identical identity. |
| R10 `d02_r10_unavailable_backend_never_returns_cached_success` | Fresh boot/create; retain admitted view and original inventory, stop/reap owned etcd; attempt fresh `view`, get on prior view, create and replace/rename on existing connected handle. Bound each by one absolute <=10s logical budget (external test watchdog 12s + scheduler margin); read errors Unavailable/Deadline, no local cached data; mutation whose fresh meta read cannot complete fails nonambiguous before submission, never fabricates receipt. Do not deliberately allow multi-second test to run without bound. Restart same data directory; fresh open, compare old committed inventory and verify none of attempted op IDs persisted; authorized fresh command succeeds. This does not establish after-send network-loss or multi-member quorum recovery. U22/U23/U27 cover ambiguity/cancellation independent of process outage. |

For each real parent test, verify actual `etcd` version, child PID not parent, explicit owned loopback address, native ID, actual TLS/RBAC credentials role (not contents), actual process state/reap, exact test assertions and final outcome. If timing-sensitive barrier not reached, M10 only; do not increase deadlines, switch to mocks, disable auth or skip scenario. Real concurrency proves outcomes are linearizable, not that all possible interleavings were explored; deterministic scripted compare-false tests cover prescribed branches. Do not intentionally race unauthenticated external systems.

## 8. Mandatory QA policy extension before D02 service admission

The PRE-D01-QA classifier and aggregator are already implemented in source. Their current `RPC` path allowlist covers `src/lib.rs`, Distributed manifest and `rpc/service` shared paths; it does not cover `src/catalog/**`/`tests/catalog*`/`tests/etcd/**`. D02 introduces a new actual service boundary; it cannot be hidden behind ordinary workspace tests. Make the following minimal extension before integrating new production adapter. Do not modify `.github/workflows/comparative-adapters.yml`, workflow triggers, RustFS image/roster, benchmark build/scripts, existing test commands, coverage floors or required check context. Do not create another automatic workflow.

### 8.1 Exact classification and selection policy

No change to `classify.py`, four scope enum values, `lock_is_additive` or conservative fallback. D02 catalog/harness paths are `OTHER` -> `FULL` via existing classifier; require tests to establish exact result and no omission. Any QA/CI script change is FULL. D02 current PR necessarily FULL irrespective of lock proof. Future `RPC` changes to shared Distributed root/manifest/build/RPC can affect etcd client (TLS, features) so choose conservative **real etcd for RPC as well as FULL**. Benchmark-only scope still compiles Distributed as part of workspace but no etcd real suite selected; any mixed unknown/core/catalog change => FULL. DOCS-only still no Rust/service jobs. Existing lock exception remains unchanged; no attempt to force RPC.

| Scope | scope | workspace | etcd-catalog (NEW) | rustfs | benchmark-adapter-contract | python-benchmark-framework | rust aggregator |
|---|---|---|---|---|---|---|---|
| DOCS | success | skipped | skipped | skipped | skipped | skipped | success |
| RPC | success | success | success | skipped | skipped | skipped | success |
| BENCHMARK | success | success | skipped | skipped | success | success | success |
| FULL | success | success | success | success | success | success | success |

`tests/qa/check_gate.py` exact changes: add `"etcd-catalog"` to `JOB_ORDER` immediately after `"workspace"`; `DEPENDENT_JOBS = JOB_ORDER[1:]` remains. Add literal `"etcd-catalog": False/True/False/True` to each `SELECTION` row. Keep fail-closed `evaluate`: unknown/missing jobs, malformed/unknown outputs, selected failure/cancelled/skipped, omitted job unexpectedly run => fail. `scope.outputs` exactly one scope value. No bypass, no continue-on-error, no boolean coercion. Required context remains `rust`.

### 8.2 Exact workflow changes

Add one `etcd-catalog` job after `workspace`, before `rustfs`, with `needs: scope`, guard below, Ubuntu runner, full-depth checkout with `persist-credentials: false`, Rust 1.98.1 with clippy/rustfmt/llvm-tools-preview (same existing setup action), Python 3.12, vendored protoc setup and official owned etcd fixture script. Do not run broad workspace tests in this job; run only real catalog integration suite with ordinary locked `cargo test` (not another workspace coverage). `workspace` still runs normal default tests once and all-feature coverage once, plus existing docs/format/lint etc. Actual real etcd cases intentionally ignored in ordinary workspace runs, executed only by explicit real job and local real coverage group. Workspace coverage still must satisfy original workspace and Distributed >=85% floors; local combined coverage additionally covers real adapter paths. If a floor cannot be met, fix actual missing behavior tests and requalify, never change floors/exclusions or secretly skip tests. No optional `if env` inside real test.

Prescribed YAML fragments (use same indentation, existing shell conventions):

```yaml
  etcd-catalog:
    needs: scope
    if: ${{ needs.scope.result == 'success' && (needs.scope.outputs.scope == 'RPC' || needs.scope.outputs.scope == 'FULL') }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          persist-credentials: false
      - uses: dtolnay/rust-toolchain@master
        with:
          toolchain: 1.98.1
          components: clippy, rustfmt, llvm-tools-preview
      - uses: actions/setup-python@v5
        with:
          python-version: '3.12'
      - name: Resolve pinned vendored protoc for Distributed
        shell: bash
        run: |
          set -euo pipefail
          cargo fetch --locked
          protoc_path="$(python3 tests/etcd/protoc-path.py)"
          printf 'PROTOC=%s\n' "$protoc_path" >> "$GITHUB_ENV"
      - name: D02 catalog acceptance (real authenticated etcd)
        shell: bash
        run: bash tests/etcd/run.sh
      - name: Lockfile must not drift
        run: git diff --exit-code -- Cargo.lock ':(glob)**/Cargo.lock'
```

Add the exact `Resolve pinned vendored protoc for Distributed` setup step to **workspace** as well, immediately after existing Rust/Python setup and before repository toolchain and installer checks. Keep every current workspace command/condition unchanged. RustFS builds only objectstore/core (no Distributed graph) and adapter projects use standalone manifests; no new setup in those jobs unless P0 proves a Distributed build is actually invoked (M19 review). New catalog test job uses fixture script and exact commands, no network service container, no background external automation. Hosted `rust` aggregator `needs` becomes `[scope, workspace, etcd-catalog, rustfs, benchmark-adapter-contract, python-benchmark-framework]`; existing `if: always()` and `toJSON(needs)`/`check_gate.py` invocation unchanged. Required `rust` context remains sole aggregate, no ruleset modification. Do not add feature branch push trigger or duplicate CI dispatch. `FULL` selected hosted RustFS/benchmark regression is not D02 local obligation.

### 8.3 QA acceptance tests (QA01–QA10)

Preserve all existing QA tests; update only expected roster and selection assertions affected by new job, do not delete tests or make expected results depend exclusively on production table. Add independent literal expected scope/job rows and new real-path cases. Read actual test helpers; use their existing temp Git fixture functions, not a second classifier. These tests run locally before adding executable adapter and again once final QA source frozen; hosted `scope` runs same canonical unittest suite.

| ID | Test obligation |
|---|---|
| QA01 | New tracked `crates/quervant-distributed/src/catalog/store.rs`, `tests/catalog_etcd.rs`, `tests/catalog/fixture.rs`, `tests/etcd/run.sh`, `tests/etcd/protoc-path.py` each produce FULL/OTHER_PATHS with verified delta; test added/modified/deleted relevant files. No path prefix accident. |
| QA02 | `src/catalog/**` + `src/rpc/**` + docs still FULL; D02 QA/CI path change still FULL; root lock/manifest plus catalog paths FULL even if lock would be additive RPC. Unknown path, mode/type change and unverified delta keep conservative FULL. |
| QA03 | Existing pure RPC and eligible additive lock remain RPC; DOCS and BENCHMARK-only unchanged. Do not reclassify to skip mandatory job. |
| QA04 | `check_gate` independent literal table for all four scopes incl new job. Happy rows pass; explicit expected job result table not generated solely from `SELECTION`. Existing scope/rustfs/adapter/Python cases retained. |
| QA05 | RPC/FULL selected etcd failure/cancelled/skipped => GateError; missing etcd => GateError for all scopes; unknown extra job => GateError. Test actual fixed reason names if existing tests check them. |
| QA06 | DOCS/BENCHMARK omitted etcd unexpectedly success/failure/cancelled => fail; skipped allowed only when omitted; malformed result/unknown outputs => fail. |
| QA07 | `test_workflow.py` roster exactly includes etcd-catalog once in expected order; guard exact and `needs: scope`; Rust 1.98.1 only; explicit `run: bash tests/etcd/run.sh`; lock drift check; no optional env/continue-on-error/duplicate run. |
| QA08 | Workspace and etcd job contain exact protoc prep once each, before Rust build steps; workspace ordinary/all-feature coverage commands and existing floors intact; no real etcd run inside workspace. No RustFS or benchmark test duplication. |
| QA09 | `rust` needs new job exactly once, `always()`, aggregator calls `check_gate`, no product test. Existing trigger schedule, main push/PR, comparative workflow unchanged. Test all original guards incl RustFS roster repetitions and benchmark conditional build/scripts. |
| QA10 | Actual whole D02 PR synthetic merge classification (§11.5) returns FULL with complete path delta; classifier runs actual docs/diff checks; aggregator truth table tested, final hosted selection observed on actual merge SHA. No fake scope outputs. |

If existing tests enumerate `JOB_ORDER`, `DEPENDENT_JOBS` or exact job blocks, update literal expected inventory and add cases, not production-derived expected truth table alone. `check_gate.py` and workflow are the only production QA changes; `classify.py` byte-identical. `docs/QA_EXECUTION_POLICY.md` update table, exact guards/roster, codegen and real-job ownership; maintain FULL fallback. This is the mandatory extension anticipated by the policy's D02 handoff, not a new general QA redesign.

## 9. Dependencies, deterministic code generation and real service fixture

### 9.1 Dependency admission and audit

P0 inspect actual D01 merged `Cargo.toml`/lock and actual dependency source. Selected direct addition, in `crates/quervant-distributed/Cargo.toml` `[dependencies]` only:

```toml
etcd-client = { version = "=0.20.0", default-features = false, features = ["raw-channel"] }
```

No new direct `tonic`, `tokio`, `prost`, `serde`, `uuid`, TLS/crypto or async-trait dependency; retain exact D01 versions. `etcd-client` v0.20.0 upstream manifest at release tag `v0.20.0` has Tonic/Prost/tonic-prost `0.14`, Tokio `1`, tokio-stream `0.1`, MIT OR Apache-2.0; raw-channel supported, no credentials retry when disabled; its build.rs uses `tonic_prost_build` and system `PROTOC` lookup. Confirm actual resolved crate package sources, features, API signatures and build.rs match this plan, not floating docs. If chosen exact release or API/feature combination unavailable or incompatible, M05/M06 STOP; do not select an older/newer release, alternate etcd adapter or dependency fork. New dependencies authorized only as solver-produced transitives of this direct addition, all crates.io registry source, license-compatible and audited. One intentional resolution using actual manifest update then `cargo metadata --format-version 1 --manifest-path crates/quervant-distributed/Cargo.toml` (without `--locked` only this once), all later build/test metadata locked. If first resolution fails network and no lock changed, repeat exact command once under M09; otherwise reconcile partial lock state and STOP if ambiguous. No `cargo update`, manual lock edits, alternate registry/Git dependencies or unlocked subsequent qualification.

Verify parsed old/new Cargo.lock: all pre-existing package key/version/source/checksum identities retained; zero removed/version-changed/checksum-changed. Existing package dependency-list changes allowed only additive feature activation or textual disambiguation preserving exact old resolved edges, with proof; no existing core/objectstore standalone resolved feature behavior changes. Record complete package/edge diff, actual etcd-client, Tonic/Prost/sha2/build dependency versions and feature tree; no second incompatible Tonic/Prost TLS runtime allowed. D01 transport behavior unchanged; if feature unification affects D01, run affected package and hosted normal regressions, no weakening. Standalone `cargo tree --locked -p quervant-core --edges normal,build` and all-features, objectstore analogous graphs and core root/manifests byte-identical to BASE (compare graph text, not just lock records). If new dependency changes graph of standalone core/objectstore -> M05 hard stop (no core feature changes).

Audit all added records/license and applicable RustSec findings against actual versions/source and feature reachability. Use existing local `cargo audit` if available or same explicit read-only advisory database evaluation method D01 used; record exact advisory DB commit/date, tool and results. New relevant security/license blocker => M05; no arbitrary update. D01 recorded two pre-existing advisories (`time 0.3.45`, `url 2.5.8`); verify whether still applicable, do not reclassify merely because D02 adds dependency. If new feature/use exposes affected path, STOP with evidence. Maintain `#![forbid(unsafe_code)]` for own source; no project unsafe; third-party internals subject to dependency review (not a claim dependency has no unsafe). Confirm no ambient credentials, no enabled TLS roots/alternate TLS provider from features. `etcd-client` external library codegen does not change Quervant wire schema; `build.rs` D01 unchanged.

### 9.2 Explicit vendored PROTOC setup (no new compiler installation)

This plan intentionally preserves the existing `protoc-bin-vendored=3.2.0` dependency and Rust toolchain. Upstream etcd-client's dependency build script cannot inherit a variable set inside Quervant's build.rs, so shell/CI must export `PROTOC` **before** invoking a Distributed/workspace build. Implement `tests/etcd/protoc-path.py` as a dependency-free Python 3.12 script, no shell eval, no network download itself:

1. Verify `rustc -vV` host triple from exact active 1.98.1. Select exact host package using finite map below (host, not target). Reject unsupported host, never guess system executable. Linux x86_64 is mandatory local/hosted qualification platform; other mapped hosts are build setup only, not tested qualification claims.
2. Read `cargo metadata --locked --format-version 1` JSON (caller already ran `cargo fetch --locked`). Find exactly one `packages[]` entry name==selected and version==`3.2.0`, source `registry+...` matching resolved Cargo.lock; use `Path(manifest_path).parent / "bin" / ("protoc.exe" if Windows else "protoc")`. Check regular existing executable, canonical absolute path, no newline/control in path, not repository-created fake. The expected asset directory and executable basename must match pinned crate source; inspect actual `protoc-bin-vendored` host selection at P0. `cargo metadata` without `--no-deps` needed; never parse Cargo registry cache by glob or choose newest version. Use `subprocess.run([...], check=True, capture_output=True, text=True)` bounded timeout 60s; metadata output parsed, diagnostics fixed/sanitized. On success output **only** one absolute path + newline to stdout; all errors stderr and nonzero, no fallback. `protoc --version` must report `libprotoc 31.1` (as recorded by D01 for pinned vendor release); if another platform legitimately packages a different version, M05 rather than waive version. Preserve path/version/provenance in evidence, not binary contents. Check actual supported host names from lock.

| rustc host prefix / OS | selected package suffix |
|---|---|
| x86_64-*-linux-* | linux-x86_64 |
| i686/i586-*-linux-* | linux-x86_32 |
| aarch64-*-linux-* | linux-aarch_64 |
| powerpc64le-*-linux-* | linux-ppcle_64 |
| s390x-*-linux-* | linux-s390_64 |
| x86_64-apple-darwin | macos-x86_64 |
| aarch64-apple-darwin | macos-aarch_64 |
| x86_64/i686-*-windows-* | win32 |

If exact pinned vendor source maps fewer hosts, support only confirmed subset; do not claim unsupported ones. The mandatory Linux x86_64 path must work. No installation of arbitrary system `protoc`, no writing to Cargo registry, no global environment changes or `.cargo/config`, no compiler pin changes. For local build from repo root:

```bash
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)" || exit 1
export PROTOC
"$PROTOC" --version
cargo build --locked -p quervant-distributed
```

After the one authorized dependency resolution step, fetch exact lock before script. All local Distributed/workspace verification commands run with same explicitly resolved `PROTOC`. Hosted workspace and new etcd job use `GITHUB_ENV` step (§8). Standalone core/objectstore do not require this env; prove their isolated dependency graphs still no etcd. Document build prerequisite in README and D02 doc; do not hide a requirement in a failed default build. Existing `install.sh` toolchain policy stays unchanged. This plan chooses a build setup step rather than vendoring/forking third-party source; later tooling improvements can review installation separately. If metadata script finds missing package, wrong version, no executable, or upstream codegen cannot use env, stop under M05/M06, not substitute PATH or fork. Validate script with actual Linux host, output exactly one path, bad host/missing package logic by small deterministic script tests if needed within same file (no extra testing framework).

### 9.3 Real etcd fixture acquisition (`tests/etcd/install-fixture.sh`, `run.sh`)

Use official pinned **etcd v3.6.17 linux-amd64** release (security/patch release November 2026) on Linux x86_64, verified published GitHub asset metadata:

- Archive: `https://github.com/etcd-io/etcd/releases/download/v3.6.17/etcd-v3.6.17-linux-amd64.tar.gz`
- Archive SHA-256: `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`
- Published asset size: 25,282,039 bytes. Official `SHA256SUMS` asset available at same release; metadata digest for that asset `c768418f1a12752107a69901fbbba1c431bf63241f34e7a5d00e4385d430329e`. P0 verify exact release asset, checksum and version; if any disagreement, M09/M19 STOP, never trust newly downloaded hash in place of pinned one.

`install-fixture.sh <owned-empty-destination>` accepts exactly one explicit absolute destination created by caller in owned temp/evidence dir. No implicit install global paths, system etcd or Docker. Check Linux x86_64 (`uname -s`, `uname -m`), regular owned destination not symlink, empty for install, `curl`, `sha256sum`, `tar` available. `set -euo pipefail`; use fixed URL, `curl --fail --location --proto '=https' --connect-timeout 10 --max-time 120 --output ...` (no arbitrary input URL, no silently falling back registry/mirror). Verify byte size and SHA with literal pinned digest (`printf '%s  %s\n' "$sha" "$archive" | sha256sum --check --strict`); only extract exact two known paths `etcd-v3.6.17-linux-amd64/etcd` and `/etcdctl` under destination; reject unexpected link/unsafe path, verify regular non-symlink files. Because archive is pinned, no need to extract entire archive or arbitrary members. Verify both executable `--version` outputs exact v3.6.17 (version field `3.6.17`, allow other build metadata); record versions and archive hash. No alternate version. Keep archive/binaries out of Git. A reusable local artifact may be used only after validating original archive hash and re-extracting verified exact executables in owned directory, not trusting existing PATH. On failed download external 429/5xx or network timeout M09 permits one exact retry in owned temp (record failed attempt); integrity failure no retry with another asset. No binary installation outside owned fixture.

`tests/etcd/run.sh` is authoritative hosted ordinary real acceptance entry. It creates unique `mktemp -d` under `$RUNNER_TEMP` or `${TMPDIR:-/tmp}`, installs fixture once, sets trap to remove **only owned fixture download directory after child tests have returned**, sets `QUERVANT_D02_ETCD_BIN`, `QUERVANT_D02_ETCDCTL_BIN` to exact absolute extracted binaries, and `QUERVANT_D02_REAL_ETCD=1` (explicit opt-in; no external service URL). Ensures `PROTOC` from §9.2 (if not already exported, run exact script and export; verify if present equals resolved vendor path), checks toolchain, executes exactly:

```bash
cargo test --locked -p quervant-distributed --test catalog_etcd -- --ignored --test-threads=1 --nocapture
```

Require exact 10 executed parent tests (no zero-test exit, no other ignored selection), actual result, nonzero exit propagates. Script must not hide libtest status through pipe; output contains stable per-case sanitized receipt line and libtest summary; test registration audit in §11. For local instrumented qualification use same install script/absolute env, run coverage-specific command in §11.3 instead of running this ordinary suite again. Local focused real tests use exact `--test catalog_etcd d02_rXX_ -- --ignored --test-threads=1 --nocapture` after fixture prerequisites, one targeted filter with known nonzero count. No RustFS or Docker. Do not use environment from an existing deployed cluster; test harness constructs endpoint/PKI/data directory itself. Verify `QUERVANT_D02_REAL_ETCD` exact 1 and paths; absent/mismatch => fail when explicitly invoked, never return silently. Ignore flags are selection mechanism only, not a waiver. No root service credentials or binary assets in repo.

### 9.4 Actual etcd process and PKI harness (`tests/catalog/fixture.rs`, `pki.rs`)

Reuse patterns and existing dev dependencies from D01 (rcgen/tempfile/Tokio), not D01's client identity policy or process entry point. New helper module only compiled by catalog_etcd integration binary; no test dependency added. Make every fixture a unique `tempfile::TempDir` with private owned PKI and data subdirectory. Generate CA with rcgen, separate server cert with SAN `localhost` and `127.0.0.1` and serverAuth, client certs clientAuth with exact CNs `root`, `d02-bootstrap`, `d02-writer`, `d02-reader`, `d02-outsider`; one separate untrusted CA/client for rejection. Explicit validity window covers actual test date, no external certs. Use rcgen APIs already used in `tests/rpc/pki.rs`; inspect those exact functions for creation/PEM writing, avoid rewriting them. Use distinct keys, test-only root certificate; no PEM/key contents in Debug, panic or evidence, file permissions private on supported Linux host (`0600` private key, owned temp dir), no ambient root password. CA-issued CN is etcd RBAC username, not D01 leaf hash. All clients verify server CA and DNS `localhost` (explicit expected DNS; etcdctl uses IP SAN in cert). Server cert appropriate for TLS endpoint. Test missing/wrong cert/CA/DNS uses raw Tonic test channel only to construct disallowed client; production config never has plaintext/missing identity variant.

Allocate two distinct loopback TCP ports by binding `127.0.0.1:0` listeners, obtain ports, release immediately before spawning exact etcd binary. No static ports/remote endpoints. Use a single actual member name `d02`, unique token per temp fixture (temp basename ASCII sanitized, no secret), explicit data dir. Spawn `tokio::process::Command`, no shell, `.kill_on_drop(true)`, capture stderr via bounded drain task and stdout null/bounded (never unbounded collect). Record actual PID and loopback address; no log secrets. Prescribed server args (use exact paths and dynamic ports):

```text
--name=d02
--data-dir=<owned fixture>/data
--listen-client-urls=https://127.0.0.1:<client_port>
--advertise-client-urls=https://127.0.0.1:<client_port>
--listen-peer-urls=http://127.0.0.1:<peer_port>
--initial-advertise-peer-urls=http://127.0.0.1:<peer_port>
--initial-cluster=d02=http://127.0.0.1:<peer_port>
--initial-cluster-state=new
--initial-cluster-token=<unique fixture token>
--cert-file=<server.pem>
--key-file=<server-key.pem>
--trusted-ca-file=<ca.pem>
--client-cert-auth=true
--auto-compaction-retention=0
--max-request-bytes=1572864
--max-txn-ops=128
--log-level=warn
```

Single-member peer listener is loopback HTTP **only inside isolated test fixture**; no remote peer traffic or production deployment, no claim of peer TLS/HA qualification. Client listener HTTPS only. Do not run `--force-new-cluster`, `--unsafe-no-fsync`, disable auth, reuse another process, wipe a data dir on restart or accept actual production endpoint. P0/fixture preflight verify flags against exact binary `--help` and actual version; M04 mechanical flag spelling only if same semantics. If any requirement cannot be met, stop. Explicit environment cleanup: remove inherited `ETCD_*` and `ETCDCTL_*` variables from spawned process (iterate keys, `env_remove`), no ambient creds/URLs/config; all arguments explicit. Keep PATH only for normal process environment but absolute binaries. Logs bounded 128 KiB per child/command, overflow detected and reported; drain remainder to avoid pipe deadlock. Do not retain unbounded raw capture. Test watchdog for startup <=20s overall (attempt real root mTLS connection and linearizable Range/Status, poll with bounded per-attempt timeout and check child alive); actual valid response with nonzero native ID and correct CA/endpoint is readiness proof, not a sleep. A port collision proven by owned child exit/address-in-use before any successful operations permits one retry with fresh ports and fresh owned empty data dir (M10). No attaching to another running service. If startup fails for another reason, retain fixed diagnostic and STOP affected real gate.

Before enabling auth, use fixture root mTLS `etcdctl` with explicit `--endpoints=https://127.0.0.1:<port> --cacert=<ca> --cert=<root> --key=<rootkey> --dial-timeout=3s --command-timeout=5s`; every subprocess bounded overall 8s, capture exit/stdout/stderr bounded and require success for setup. These are **fixture-only** admin commands:

```text
user add root --no-password
user grant-role root root
role add d02-bootstrap-role
role grant-permission d02-bootstrap-role --prefix=true readwrite /quervant/v1/
user add d02-bootstrap --no-password
user grant-role d02-bootstrap d02-bootstrap-role
role add d02-writer-role
role grant-permission d02-writer-role --prefix=true readwrite /quervant/v1/catalog/
user add d02-writer --no-password
user grant-role d02-writer d02-writer-role
role add d02-reader-role
role grant-permission d02-reader-role --prefix=true read /quervant/v1/catalog/
user add d02-reader --no-password
user grant-role d02-reader d02-reader-role
user add d02-outsider --no-password
auth enable
```

Root role behavior/etcdctl CLI exact flags verify pinned source/binary (official RBAC v3.6 docs describe no-password CN authentication). If root role must be explicitly created on pinned version before grant, exact documented `role add root` is the only preauthorized setup adaptation (M04) with actual source/CLI evidence; don't assign root to ordinary roles or use passwords. Ensure auth enabled before any product operation; root auth status or actual outsider denied/reader read/writer scope checks prove real auth. Generate root-only sentinel `/quervant/v1/other/protected` **only after normal bootstrap** when R07 tests prefix denial; otherwise namespace starts genuinely empty. For R09 explicitly insert before bootstrap. Root's raw Range/put/delete/compact allowed only in isolated fixture per R cases; no production root access. Acquire actual native ID from root-authorized linearizable exact Range header (using test-only direct `etcd-client` channel with explicit TLS, or `endpoint status` verified exact field); ensure nonzero, actual member version `3.6.17`, and matching native ID on all responses. Store expected logical CID and physical ID out-of-band in test fixture; config never infers expected ID from untrusted server. For tests with independent handles use actual writer/reader TLS material cloned by creating new trusted config (new owned PEM bytes per handle, not log). Raw inspection uses pinned client APIs with root, test helper independent of catalog encoding for key checks and byte comparisons; use literal keys and expected values/digests.

Process lifecycle: explicit `stop`/`crash` consumes exact owned `Child`, `start_kill`/`kill().await` then `wait` under 8s watchdog, verify exit/reaped PID matches original, join bounded capture task. For restart, preserve data dir/PKI/ports/member name/token and args, spawn new child PID, verify real ready header native ID remains same, auth survives, no new initialization; do **not** run setup auth commands again. `--initial-cluster-state=new` is initial args; for existing data dir etcd ignores bootstrap settings, verify pinned behavior; if exact source mandates `existing` on restart, M04 only that flag change with same persisted state. No `--force-new-cluster`. Require previous child reaped before new bind. Test cleanup even on failures using ownership guards (best effort `start_kill` on Drop plus awaited cleanup in normal test path; if panic prevents normal cleanup, report test failure and explicitly reap owned child where possible; no PASS until proof). Never kill unrelated process/port, never remove non-owned data directories. Keep test logs sanitized; no credentials, raw schema values or full etcd status payload in committed evidence. All R test process watchdogs bound startup/commands/operations/teardown; no fixed sleep as acceptance. Use overall per-case watchdog where needed, record actual failure. Reuse one fixture for ordered subcases where state is valid, fresh fixture for deliberate corrupt cases. Actual process count can exceed ten due restarts/subcases; record actual counts and PIDs, not fabricated fixed number.

## 10. Ordered implementation stages and verification scheduling

### 10.1 P0 — FIRST ACTION: synchronize, establish actual merged baseline and prerequisites

Before any implementation edits or tests:

```bash
set -euo pipefail
git rev-parse --show-toplevel
git status --porcelain=v1
# If nonempty: M01 STOP; never stash/reset/overwrite user work.
git fetch origin main --prune
git switch main
git pull --ff-only origin main
BASE="$(git rev-parse HEAD)"
test "$BASE" = "$(git rev-parse origin/main)"
# Verify PR #148 via authenticated gh or GitHub read-only API, not assumed history.
gh pr view 148 --repo yduchesne/quervant --json state,mergedAt,mergeCommit,headRefOid,baseRefName,statusCheckRollup
```

Verify D01 actually MERGED into main; real merge commit ancestor of BASE (squash/rebase source-equivalence proof M02); actual merged D01 source/test/contract files equivalent to accepted F2 revision `741da115...` / accepted head `b78133fa...` except authorized evidence-only changes. Verify #148 final selected hosted scope/required `rust` PASS at corresponding accepted head/merge source, not stale F1 run; if not merged/qualified, M01 hard stop before D02 source. No D01 rework or merge authorization. If main moved beyond merge, inspect exact diff; only evidence/docs unrelated to design under M02 accepted after proof, any changed executable/contract/QA/toolchain dependency inputs affecting plan => M19. Record actual full BASE SHA/tree, predecessor PR state/merge SHA/run, source-equivalence proof. Inspect all current authority files named §1; verify current source/API/path facts and no existing D02 implementation or conflicting owner. `git ls-remote origin refs/heads/dev/distributed-d02-catalog-topology`, `gh pr list --head dev/distributed-d02-catalog-topology` (or equivalent read-only API). If branch absent locally/remotely and no PR, create `git switch -c dev/distributed-d02-catalog-topology "$BASE"`; no new branch if existing owned same D02 continuation, M03 exact resume only, otherwise STOP. Do not create duplicate PR or change existing #148 state. No rebase of unrelated work. Keep branch from real main.

Verify exact Rust 1.98.1 (`rustc --version`, `cargo --version`, `rustup show active-toolchain`, `python3 tests/toolchain/check_policy.py`), available pinned components, Python 3.12, cargo-llvm-cov, local Linux x86_64, loopback, curl/sha256sum/tar, disk space (no broad cleanup; only owned temporary build artifacts). Check available memory/storage for existing workspace build dependencies; no new toolchain or arbitrary install. Use unique external EVIDENCE absolute path outside repo, owned target/profile directory for terminal candidate. Capture baseline graphs **before dependency edit**:

```bash
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/core-default-before.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/core-all-before.txt"
cargo tree --locked -p quervant-objectstore --edges normal,build > "$EVIDENCE/objectstore-default-before.txt"
cargo tree --locked -p quervant-objectstore --all-features --edges normal,build > "$EVIDENCE/objectstore-all-before.txt"
cargo tree --locked -p quervant-distributed --edges normal,build > "$EVIDENCE/distributed-before.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/distributed-features-before.txt"
cargo metadata --locked --format-version 1 > "$EVIDENCE/metadata-before.json"
```

Record actual D01 test inventory from source/accepted receipts (F2 133 library +17 contract +32 process executed, 1 ignored harness at inspected revision; verify actual merged inventory, do not assume if baseline differs). No repeat of full D01 baseline tests because accepted prior evidence and final package regression required; focused baseline check only if concrete failure investigation requires it. Confirm current `docs/QA_EXECUTION_POLICY.md` and actual QA scripts/workflow as in §8; check exact scope guard/test helpers. Verify core schema/registry/descriptor/routing source and existing D01 TLS methods. No need to inspect/re-run unrelated perf/benchmark suites; current core/storage APIs relevant to separation reviewed and frozen.

Verify external selected release/library facts: exact etcd-client 0.20.0 crate source (registry metadata/upstream tag), direct/feature API and build.rs as §9; resolved library source after dependency resolution P3 must confirm `raw-channel`, `KvClient` bounds, exact GetOptions/Compare/Txn APIs, `KeyValue` metadata accessors, response header native ID/revision, default linearizable reads, retry disabled, actual `Compare::with_prefix`, no plaintext fallback. Verify etcd v3.6.17 official release checksum/size/API and server prefix compare semantics from pinned source, compaction status, mTLS CN/RBAC, restart behavior. Verify Tokio timeout inner-first behavior already proven D01-F1, use strict helper. Verify core decoder bounds/field bindings and canonical encoding. Record source URLs/actual local package paths and semantic observations, not copied assumptions. If sources unavailable or mismatch, M05/M06/M19. No live etcd endpoint required for pure P1/P2; provision owned fixture before P5/P6 real work. Missing isolated real binary network dependency => DEFER AND CONTINUE deterministic source/test work, no acceptance until actual R cases execute.

### 10.2 P1 — correctness-first gate and independent fixtures (no production edits yet)

Read §3/§4/§5/§6/§7. In external evidence create case inventory (I01–I10, U01–U31, R01–R10, QA01–QA10), concrete counterexamples and expected literal transaction/record/routing fixtures. Verify Appendix A vectors with independent script/hash (do not use production codec). Record exact affected API/module, failure behavior, resource limits, mandatory tests, scope and non-goals. Challenge: duplicate names race, lost ack duplicate allocation, wrong native ID, bootstrap orphan, reused name old view, schema mismatch with correct checksum, stale metadata version, tombstone not physically deleted, range compaction, unprovisioned finalizer misuse, hidden real-job omission. If known contradiction or missing decision, match M row; unknown -> M19 affected STOP. Do not redesign to resolve ambiguity. This gate is informational after PASS; continue automatically. Write failing targeted oracle where practical before production changes, preserve actual failure; missing code compile is not a semantic red claim. No terminal suite yet.

### 10.3 P2 — QA admission first; P3 — dependency/build and types/codec

P2: implement §8 exact QA extension (job roster, aggregator, tests, policy), `protoc-path.py`/fixture script interfaces as prescribed. It is acceptable that job calls real test script not yet implemented during local stage; don't push or declare ready until full inventory complete. Run only QA deterministic suite:

```bash
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
```

Require actual nonzero tests and all pass. Inspect diff no existing gates weakened. Do not run full workspace. P3: add exact dependency, one intentional lock resolution (§9.1), audit graph/licence/advisory, resolve vendored PROTOC (§9.2), verify actual APIs, `cargo check --locked -p quervant-distributed --all-targets --all-features` once after codegen wired (may be incremental compilation as necessary, not final). Implement `types.rs`, routing, `schema.rs`, `codec.rs`, module exports and selector seam. Add U01–U12/U31 cases and public contract tests; run focused `cargo test --locked -p quervant-distributed --lib catalog::` (once modules compile, nonzero count) or exact subfamily filters; `cargo test --locked -p quervant-distributed --test catalog_contract` once after tests implemented. Verify literal vectors and schema core reuse; no full package coverage yet. Preserve failures and narrow fixes under M04/M07/M08. No new production etcd service until QA roster is in place. Do not freeze partial candidate.

### 10.4 P4 — KV seam, store/read/mutation and independent scripted tests

Implement §6.1, §6.3–6.5 with private `Catalog<K>`, exact store logic, shared record validation, deadline/ambiguity, public wrapper shape; `selection.rs` reserved only. Fake external KV scripts in `catalog/tests.rs`, no fake product catalog. Implement all U13–U25/U27/U30 cases using exact request/reply oracle and literal values. Test red/green high-risk scenarios (e.g., omitted receipt or version guard, wrong revision, duplicate name, failure branch write). Execute focused `cargo test --locked -p quervant-distributed --lib catalog::` after changes, inspect selected test count and each required case. It is permitted to use exact filters by `d02_uNN` as rows completed; don't run old D01 full suite at every step. Correct narrow implementation bugs under M08, no alternate protocol. Before real adapter, verify all mutation comparison/write lists, replay semantics and strict bound. No unsupported lifecycle variant. Continue automatically on success.

### 10.5 P5 — production etcd adapter and real harness

Implement §6.2 `etcd.rs` on resolved upstream APIs, TLS config and bounded response mapping; U26–U29. Verify no hidden retry and no public raw backend, etcd errors sanitized. Complete fixture scripts and real test harness §9.3/9.4. Install pinned binary into owned external dir and export exact `QUERVANT_D02_*`/`PROTOC`; check actual readiness/PKI/auth/namespace. Run targeted real R01 before other scenarios to establish actual empty bootstrap, prefix transaction, auth and process boundary; then targeted R07 for RBAC/negative TLS, R02 for metadata vertical slice, R08 restart, R03/R04 concurrency as relevant. Execute remaining real cases once individually as implemented or in small relevant filter groups, record actual selected tests. No repeated full real suite during partial work. If a specific safety-critical R prerequisite fails, fix exact bounded defect or STOP under matrix; independent safe unit/docs work may continue. This is required local real etcd, not full cluster release. R10 may use actual endpoint outage; no external production endpoint. Confirm script and harness cleanup. Do not modify D01 `rpc` test harness.

### 10.6 P6 — close inventory, documentation and readiness admission

Finish every U/R/QA case, all assertions and expected proof, verify exact file scope/protected inputs, dependency and core graphs, docs changes (§12). Run focused tests affected by latest edits, including representative R01/R02/R07/R08 after adapter/store final changes, and QA suite if touched. All mandatory cases have actual test bodies, no TODO/ignored non-real tests/unimplemented stubs, no empty filters. Review source/traceability against invariants and negative tests. Record untested residual risks (§14.3). No broad verification before readiness.

**Terminal readiness predicate (all true):**

1. All P0–P6 source/dependency/QA/implementation/test inventory complete and verified; no open I/U/R/QA behavior/fixture gap, no unresolved semantic exception; actual R fixture and PROTOC proven ready.
2. Relevant focused tests on current code passed, including actual mTLS/RBAC/transaction/restart representative R cases; exact selected counts nonzero. Required assertions present and meaningful, no test that merely formats an error or constructs a fake result while claiming production exercise.
3. Final exact source/test/manifest/lock/build/QA/workflow/docs-contract candidate reviewed, formatted, committed with stable identity `TESTED_D02` (one implementation commit or bounded incremental commits before push), clean tracked diff after commit. No evidence-only report claimed yet. All input-affecting changes after freeze invalidate relevant terminal evidence. No missing new test body deferred to reviewer.
4. Required toolchain/protoc/coverage/QA Python, real etcd version/PKI/process/loopback, disk and credentials for local work available; exact external blockers recorded. Hosted access may be independently blocked after local acceptance, but never label final ready until hosted selected gates pass.

If false, continue dependent implementation/focused diagnosis (or scoped STOP), do not run terminal sweep to demonstrate progress. If true, freeze and execute §11 once in order, no discretionary reconfirmation. Preserve all command results including failures. If source/test/manifest/QA/workflow changes after freeze, correct under allowed matrix, new frozen candidate, repeat invalidated affected gates. No duplicate full ordinary suite when coverage already executes equivalent configuration. Evidence-only Markdown follow-up does not require repeat tests if exact proof §11.6; cheap classifier/doc checks required.

## 11. Exact terminal acceptance commands and gate ownership

All local commands execute from repository root with Rust 1.98.1, `--locked` on Cargo build/test/tree/metadata/report as applicable, `PROTOC` exact resolved vendor, unique external evidence and owned target/coverage profile paths. Record full command, cwd, UTC start/end, exit, source SHA/tree, environment/topology (no secrets), actual test selection/count/outcome, sanitized log path/hash. Use `set -euo pipefail`, capture full stdout/stderr without truncation (`tee` + actual exit code `PIPESTATUS[0]` or redirect; do not pipe through `tail` to lose evidence). Preserve each failed attempt. Do not run `--ignore-run-fail`, weaken assertions, or report compile-only as executed test. `TESTED_D02=$(git rev-parse HEAD)`, `git rev-parse "$TESTED_D02^{tree}"`, clean source. Use exact gate sequence Q01–Q06. If isolated gate blocked, record and continue independent safe gates under matrix, no readiness/acceptance claim with missing prerequisite.

### 11.1 Q01 — baseline, scope, lock and graph integrity (local terminal, cheap)

```bash
rustc --version
cargo --version
rustup show active-toolchain
python3 tests/toolchain/check_policy.py
"$PROTOC" --version
cargo metadata --locked --format-version 1 > "$EVIDENCE/metadata-after.json"
cargo tree --locked -p quervant-core --edges normal,build > "$EVIDENCE/core-default-after.txt"
cargo tree --locked -p quervant-core --all-features --edges normal,build > "$EVIDENCE/core-all-after.txt"
cargo tree --locked -p quervant-objectstore --edges normal,build > "$EVIDENCE/objectstore-default-after.txt"
cargo tree --locked -p quervant-objectstore --all-features --edges normal,build > "$EVIDENCE/objectstore-all-after.txt"
cargo tree --locked -p quervant-distributed --edges normal,build > "$EVIDENCE/distributed-after.txt"
cargo tree --locked -p quervant-distributed -e features > "$EVIDENCE/distributed-features-after.txt"
cmp "$EVIDENCE/core-default-before.txt" "$EVIDENCE/core-default-after.txt"
cmp "$EVIDENCE/core-all-before.txt" "$EVIDENCE/core-all-after.txt"
cmp "$EVIDENCE/objectstore-default-before.txt" "$EVIDENCE/objectstore-default-after.txt"
cmp "$EVIDENCE/objectstore-all-before.txt" "$EVIDENCE/objectstore-all-after.txt"
git diff --check "$BASE" "$TESTED_D02" --
git diff --name-status --no-renames "$BASE" "$TESTED_D02" --
git diff --exit-code "$BASE" "$TESTED_D02" -- crates/quervant-core crates/quervant-objectstore Cargo.toml .cargo rust-toolchain.toml install.sh tests/toolchain benchmarks tests/rustfs crates/quervant-distributed/src/rpc crates/quervant-distributed/src/service crates/quervant-distributed/build.rs crates/quervant-distributed/proto crates/quervant-distributed/tests/rpc crates/quervant-distributed/tests/rpc_contract.rs crates/quervant-distributed/tests/rpc_process.rs tests/qa/classify.py .github/workflows/comparative-adapters.yml docs/pr-artifacts/d01-service-rpc
```

Manually/script compare complete delta to allowlist §2; root lock parsed audit §9.1, standalone adapter locks frozen, no unexpected file/mode/symlink, no changes outside listed paths. Source-level audit no public raw etcd API, no new core/objects dependency, no D01 methods/caps/role change, no `unsafe`, no new lint/coverage exclusions, no actual query/storage/placement code. Check actual package features in metadata; Distributed declares no features and local default/all-feature package selection equivalent (D01 package plus new dependency no feature regimes). If not true, M19 stop for explicit scope decision rather than silently skip distinct regime. Hosted workspace still retains existing distinct core/objectstore default/all-features. Confirm no lock drift at end. PASS only exact graphs/protected paths/lock/provenance verified.

### 11.2 Q02 — affected Rust static gates and QA contract tests (local terminal)

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
```

Preserve all existing lint gates. No warnings allowances to hide source/test defects. If upstream third-party warning outside own source does not trigger own Clippy/Doc warning, record actual; otherwise M05/M08/M19, no patch dependency. QA test suite changed, therefore local QA deterministic suite mandatory (not full Rust workspace). Also verify fixture script `bash -n tests/etcd/{install-fixture,run}.sh`, `python3 -m py_compile` for changed Python scripts using temp `PYTHONPYCACHEPREFIX` outside repo or remove only owned pycache. Run actual protoc helper and verified fixture install; no compile-only fake. Actual local toolchain policy guard Q01; unchanged toolchain unit/installer contract tests hosted workspace owns, no need local duplicate. `tests/qa` all actual nonzero counts and selected assertions QA01–QA09. All docs links manually reviewed and classifier Q05 verifies.

### 11.3 Q03 — complete affected-package tests and merged real-etcd coverage (local terminal)

One terminal **coverage group**, two disjoint invocations on same immutable candidate/profile set: ordinary all-target tests (including D01 real RPC children; D02 real etcd parent registrations ignored in ordinary mode) and explicitly selected real catalog suite. This is required to include actual adapter real path in local coverage without running ordinary D01 tests twice or invoking D01 ignored child directly. Use fresh owned coverage target/profile directory for candidate; inspect installed cargo-llvm-cov version/help and use documented merged coverage `--no-report` semantics. `cargo llvm-cov clean --workspace` only within dedicated owned candidate target environment, never delete user/shared build dirs. Verify that both invocations use same target/profile path and no cleaning between; child D01 profile filename uniqueness unchanged. Real etcd processes external binaries are not Rust coverage targets; actual catalog client production module exercised by instrumented test binary. Prepare verified fixture binaries once in owned dir; export explicit env from §9.3. Then:

```bash
# With TESTED_D02 clean, unique owned coverage target directory, PROTOC set.
# Confirm cargo llvm-cov version and actual help before these documented calls.
cargo llvm-cov --version
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture
# Report only; no tests execute below. Use same accumulated profiles.
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/d02-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/d02-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/d02-coverage-lines.json"
```

`check_coverage.py` authoritative >=85% package floor from integer lines, no average or report manipulation. The no-report calls execute tests and do not apply threshold until report; exit code of each mandatory test execution must succeed, no `--ignore-run-fail`. Do not pass build-only `--all-features` to `report`. If installed `report` supports `--fail-under-lines 85` with appropriate package scope, optional redundant numeric check not necessary; required package checker is exact floor. Existing `--no-cfg-coverage` ensures actual normal code paths; no instrumentation-specific behavior. If documented flag spelling differs but same merge semantics proven, M04 narrow adaptation; if cannot merge valid same-source profiles or instrumented R cases, M13/M19, never substitute ordinary tests or lower coverage. If no valid coverage output, report BLOCKED not fake. No separate plain full affected-package run after this equivalent group. No RustFS, core/objectstore standalone test sweep, benchmarks or benchmark builds/scripts/Python benchmark suite locally.

Audit exact registered/executed counts for library, catalog_contract, catalog_etcd (ordinary 0 executed/10 ignored, explicit 10 executed/0 ignored), existing rpc_contract and rpc_process (D01 ignored child entry invoked by actual parents, all ordinary parent tests executed), any existing targets. Actual merged D01 accepted test inventory retained; new U/QA names and subcases exact nonzero. Verify all U/R test symbols executed on correct configuration, real child PIDs and process receipts, valid profiles; same-profile report lists every instrumentable production source file including catalog/store.rs, catalog/etcd.rs, catalog/codec.rs, schema/types, server/incoming D01 child coverage; declaration-only module absence justified per actual compiler (not arbitrary exclusions). Inspect changed line coverage incl Range/Txn, strict deadline/ambiguity, bootstrap guard, read/rename/schema/delete, invalid cases, routing, actual adapter. Require >=85% Distributed line coverage and actual required tests; high line coverage cannot waive missing semantic case. If coverage falls below floor or changed mandatory code unexercised, narrow behavior test additions under M08/M13, new freeze and affected rerun. Preserve all failure attempts. Report actual numerator/denominator/percent, actual normal/profile/test semantics, not compare as pure production percentage if report includes inline tests. Hosted workspace coverage separate ordinary profile set; do not report local merged profile as hosted result.

### 11.4 Q04 — correctness audit and evidence inventory (local terminal)

Map I01–I10 -> every U/R/QA row/subcase -> exact source/test symbol, topology, command receipt and PASS/FAIL/BLOCKED/NOT RUN/N/A. Inspect actual tests for independent expected bytes/keys/transactions, positive+negative assertions, not vacuous equality or only constructing errors. Review exact schema core reuse, command digest and immutable receipt compare, no claim of active/physical lifecycle. Audit process ownership and cleanup (real PID/native ID/restart/auth/compaction), no raw credential/log leak. Confirm actual `etcd` release checksum/version and protoc path/version. Test `open` doesn't bootstrap, stale view never latest, both losing CAS and lost ACK typed, all mandatory cases actually run, no fake/missing count. Independently review complete allowlist/frozen diff, docs links, no source/test/manifest changed after Q03. Mark implementation complete and local correctness qualified separately; if any row missing, do not report READY even if suite green. No performance/HA/DR/FP-002 claim. Evidence artifact report §12.2.

### 11.5 Q05 — verified whole-PR routing and final scope proof (local terminal, cheap)

Use actual whole `BASE..TESTED_D02` Git delta (not file list from API or just last fix). BASE ancestor required. Expected FULL due new catalog/QA/workflow paths; do not force scope. Reuse synthetic merge method from D01/F2, with correct event `head.sha` equal PR candidate (not synthetic merge SHA). Create **owned detached** worktree under EVIDENCE for synthetic merge, no changes to main/branch, never push synthetic object:

```bash
TREE="$(git rev-parse "$TESTED_D02^{tree}")"
MERGE_FIXTURE="$(git -c commit.gpgsign=false -c user.name='D02 QA' -c user.email='qa@example.invalid' commit-tree "$TREE" -p "$BASE" -p "$TESTED_D02" -m 'D02 routing fixture')"
git worktree add --detach "$EVIDENCE/merge-fixture-wt" "$MERGE_FIXTURE"
python3 - "$BASE" "$TESTED_D02" "$EVIDENCE/d02-event.json" <<'PY'
import json,sys
base,head,path=sys.argv[1:]
with open(path,'w',encoding='utf-8') as f:
    json.dump({'pull_request':{'base':{'ref':'main','sha':base},'head':{'sha':head}}},f)
PY
python3 "$EVIDENCE/merge-fixture-wt/tests/qa/classify.py" --root "$EVIDENCE/merge-fixture-wt" --event-name pull_request --event-path "$EVIDENCE/d02-event.json" --expected-head "$MERGE_FIXTURE" --github-output "$EVIDENCE/d02-scope.out"
# Verify exact synthetic merge ordered parents, tree and actual classifier JSON/reason/paths.
git rev-list --parents -n 1 "$MERGE_FIXTURE"
git rev-parse "$MERGE_FIXTURE^{tree}"
git worktree remove "$EVIDENCE/merge-fixture-wt"
```

Use actual classifier event schema at BASE; if additional required fields present in unchanged source, M14 exact mechanical fixture correction with grounded event fields, preserve failed attempt. Require successful classifier, actual complete delta and valid reason `OTHER_PATHS` (or exact legitimate FULL reason proven by source; D02 has changed QA/workflow paths). Reject malformed-event fallback as proof (fix fixture under M14). `scope=FULL` ensures new etcd-catalog plus all original full-scope jobs, check literal table and QA tests. A classification omitting mandatory etcd or workspace is hard stop M15; don't edit classifier or force output. Actual hosted `scope` on merge checkout is canonical. Repeat Q05 cheap with FINAL_D02 after evidence-only commit; no rerun coverage for docs-only. Manually verify links/anchors and no new broken references. No local broad QA Rust/benchmark duplication.

### 11.6 Q06 — source freeze, local disposition, push and hosted qualification

After all local mandatory Q/U/R/QA gates pass (or isolated blocked status documented), write D02 evidence Markdown per §12.2. Commit only allowed evidence files. `FINAL_D02=$(git rev-parse HEAD)`; verify `git diff --name-status --no-renames "$TESTED_D02" "$FINAL_D02" --` only `docs/pr-artifacts/d02-catalog-topology/*.md`; no source/test/build/manifest/lock/workflow/contract changes after tested SHA. `git diff --check "$BASE" "$FINAL_D02" --`; repeat Q05 on final head. If evidence-only commit affects executable input or contract semantics, not evidence-only, new readiness/freeze/affected reruns. Record full identities and actual remote head. Push one branch after local qualification (or authorized clearly incomplete draft when external blocker isolated), not repeated partial pushes. No force:

```bash
git push -u origin dev/distributed-d02-catalog-topology
# Open once, if no existing PR for this branch; otherwise preserve existing PR and state.
gh pr create --draft --base main --head dev/distributed-d02-catalog-topology --title 'Distributed D02 — durable index catalog and fixed shard topology' --body-file "$EVIDENCE/d02-pr-body.md"
```

Use actual authenticated credentials, no state/ruleset edits; if unavailable M11. No merge, no mark-ready without maintainer, no new CI trigger/dispatch. Verify actual remote FINAL_D02 and PR base/head; record run ID, actual GitHub merge checkout SHA/tree and ordered parents `[actual BASE, actual head]` from checkout/event logs and source equivalence (do not rely only API `head_sha`). If main advanced, M02/M19, no silent reuse of unrelated merge evidence. Hosted selected job results must match exact table and actual new real test roster:

| Hosted gate | Required acceptance |
|---|---|
| H01 scope/workspace | `scope` PASS actual FULL reason/complete verified PR delta; QA deterministic tests/docs/diff pass. Workspace exact current default/all-feature Clippy/ordinary default tests and all-feature coverage, both original >=85% floors (workspace and separate Distributed from same all-feature profiles), docs/format/lock guard, full-selected benchmark build/scripts as existing. Verify existing D01 and D02 ordinary tests executed, real etcd parents ignored only in ordinary regime and actually selected in H02. No test omitted silently. |
| H02 `etcd-catalog` and existing selected services | New real etcd job PASS: exact pinned official archive/version/actual mTLS+RBAC fixture, all ten R01–R10 parent tests executed and actual cleanup, no ignored/zero selection. `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework` PASS for FULL per preserved workflow. These hosted regressions do not require duplicating local suites. No real AWS, comparative timing, opt-in comparative correctness or D15 qualification. |
| H03 final required aggregator | Actual `rust` job success and `QA_GATE_PASS scope=FULL` with all selected jobs success and omitted jobs skipped per independent table. Verify actual head/merge identity and current required check. No cancelled/failed/skipped selected job or missing aggregator treated as PASS. |

For existing required hosted external acquisition failures (e.g. F1 recorded Maven Central 429), inspect actual log and classify environment; one narrow failed-job rerun on exact unchanged current run under M16 if permitted, preserve original attempt, never change dependency versions/CI policy or rerun all green jobs merely to get a green result. For real etcd acquisition 429/5xx same fixed asset retry rule; integrity failure hard stop. For genuine implementation regression M08 on authorized files only, new source freeze, affected local gates and canonical CI. If hosted pending/unavailable, local acceptance pending CI exact disposition; do not promise or fabricate eventual success. Observe ordinary run via `gh run view` / `gh run watch` if available in coding-agent execution environment; no extra workflow dispatch. Keep evidence report at TESTED_D02; record hosted result in PR description/comment (or at most one evidence-only follow-up if needed, but avoid endless status-commit loop). If push of new evidence triggers CI, observe final head qualification. User owns independent review/merge decision.

### 11.7 Gate schedule summary / invalidation and dispositions

| Gate | Class / owner | Prerequisite | Invocation / evidence | Invalidation / action |
|---|---|---|---|---|
| B0/P0 | baseline, local | actual merged #148 and clean branch | Git/PR/source proof, pinned tools/graphs, upstream inspection | changed source/identity => M01/M02/M19; not terminal PASS |
| P1 | correctness pre-implementation | P0 | independent literal inventory/counterexamples | missing design => M19, no implementation of dependent choice |
| P2–P5 | incremental local | relevant code/tests complete | QA tests, selected unit/contract, targeted real R, actual provenance and failures | rerun only affected focused check after relevant change; no broad sweep on partial candidate |
| Q01 | local terminal | readiness/frozen candidate | exact scope/graphs/lock/toolchain | changes to source/deps/config => repeat affected integrity checks |
| Q02 | local terminal | Q01/readiness | fmt/clippy/docs/QA/script syntax | source/test/QA/docs-contract changes => repeat affected static/QA gates |
| Q03 | local terminal | Q01/Q02 and actual real fixture, frozen SHA | two disjoint instrumented runs, merged profiles + package checker, full actual logs | source/test/manifest/toolchain/profile/config changes => new freeze and repeat full affected-package coverage group; no replay for evidence-only docs |
| Q04 | local correctness | Q03 | independent invariant/test/receipt audit | any missing row blocks; high coverage no waiver |
| Q05 | local terminal cheap | frozen candidate | complete real Git synthetic merge route, links/diff | evidence-only final head => repeat cheap Q05 only |
| Q06/H01–H03 | delivery/hosted | local accepted or accurately blocked draft, remote verified | actual merge SHA/run/job logs and required aggregator | changed merge/source => reconcile, rerun affected local+hosted; external retry only M16 |
| Full milestone, benchmark timing, real RustFS locally, real AWS, multi-member HA | N/A D02 local | later owner | no invocation | do not substitute or claim proof; hosted FULL legacy regressions still mandatory |

Use exact statuses `PASS` (executed correct scope/topology at tested identity, expected result), `FAIL` (executed unmet), `BLOCKED` (necessary dependency/decision), `NOT RUN` (not executed), `N/A` (explicitly inapplicable). A test exists != executed != passed. Classify mandatory failures per guide §3C: introduced regression, feature implementation defect, deterministic pre-existing (narrow reproduction at relevant BASE or equivalent immutable evidence), nondeterministic/flaky (actual evidence, not rerun-until-green), environment/harness. Preserve failure and retry receipts; mandatory failure still blocks ready absent explicit maintainer-approved resolution. No discretionary stop after successful stages. Do not run any comprehensive matrix more than necessary; if invalidation requires rerun, run it, don't cap necessary verification.

## 12. Documentation, evidence, rollback and PR delivery

### 12.1 Required documentation delta

- Add `docs/distributed/D02-CATALOG-TOPOLOGY.md`: actual Rust API and exact catalog record/key/version/identity/hash contract, allocation and tie order, schema core descriptor/hash, transactional CAS/replay table, read view/compaction, metadata-only lifecycle (no provisioning/active/readiness), explicit bootstrap/open and expected native/logical IDs, etcd mTLS/CN RBAC trusted operator model, new build prerequisite/vendor protoc, real fixture command, bounds/failure/rollback/restore limitations, owners D03/D04/D08/D13/D14. Include actual compile-tested embedding snippet using public types/`EtcdCatalogConfig`, `ClientTlsMaterial`, `Schema`, `DocumentKey`; no fake usage that fails compile. Provide operator provisioning procedure distinct from test fixture; no production insecure defaults, root bootstrap credential scoped parent and ordinary writer/reader only catalog prefix. Do not present loopback peer HTTP fixture as deployment guidance. No runtime server/CLI/admin endpoint added. No workload/performance claim. Document permanent receipts/tombstones/schema retention and explicit quota failure; no automatic cleanup.
- `README.md`: accurate Distributed capability and `PROTOC` export prerequisite before Distributed/workspace build, standalone core unaffected; real D02 test command (owned fixture) and doc links. No shipping cluster readiness claim.
- `docs/QA_EXECUTION_POLICY.md`, `docs/TESTING.md`: new real etcd job/guard/table/aggregator roster and policy assignment (local package merged coverage, hosted broad and selected etcd job; other scopes as §8), exact commands/provenance and no duplicate sweeps; preserve RustFS/benchmark coverage policy. D02 test counts derive from actual execution; don't rewrite historical D01 reports.
- Distributed `01-TOPOLOGY-PLACEMENT.md`: fixed identity encoding and routing v1, D02 actual metadata-only; placement remains D03. `04-AVAILABILITY-OPERATIONS.md`: D02 metadata-only subset, true lifecycle/restore later; `09-SERVICE-PROTOCOLS.md`: etcd authority and D01 only two RPCs unchanged; `10-CROSS-INDEX-FOUNDATION.md`: index tie order, schema/version metadata and reserved resolver, no D08 authorization/execution; `docs/INTEGRATION_ROADMAP.md`: record IG-01 representation and D02-specific acceptance with later cross-index/graph cases still OPEN. No broader W0 gate closure.
- `docs/distributed/ROADMAP.md`: D02 status only after actual gates, preserve D03+ planned. D01 accepted merged status may be narrowly corrected if exact #148 merge verified, with source/run links, no historical rewrite. D02 implementation/acceptance/review/merge separate; no DONE before reviewer and maintainer merge. At freeze status `IMPLEMENTED — qualification/review pending` only if implementation complete; after local+hosted PASS report in PR description and own evidence rather than repeated status commits. If blocked, status accurately reflects missing gate. Update roadmap completion only after mandatory acceptance and human review as repository policy; don't invent completed status based on document.

### 12.2 Required evidence artifacts and reporting schema

Create `docs/pr-artifacts/d02-catalog-topology/` (Markdown only):

```
DETAILED_PLAN.md                   # exact supplied plan copy; if only trailing Markdown whitespace normalized, hash original/normalized
preflight.md                       # actual BASE/merge/source/API/toolchain/dependency/protoc/fixture provenance
correctness-admission.md           # P1 invariant/counterexample/independent fixture map
catalog-contract.md                # actual v1 keys/body/digest/command/lifecycle/routing/authority matrix
implementation-and-verification.md # actual changes, gate table, source/identity, residuals
commands.md                        # full command receipts, no truncated logs
coverage-inventory.md              # exact profiles, line counts, production module/test inventory
case-traceability.md                # I/U/R/QA IDs, exact symbols/subcases, topology, observed assertions
real-etcd-receipts.md               # sanitized per-case process/PKI/RBAC/MVCC/cleanup and restart evidence
qa-routing.md                      # complete delta, synthetic merge identity and actual decision/reason, test table
dependency-audit.md                 # lock records/edges/feature graphs/licence/advisory
decisions.md                       # matrix rule, trigger, evidence, action, prohibited alternative, gate impact/owner
ci-results.md                      # current actual/pending selected hosted run and exact identity
log-hashes.md                      # external log inventory SHA-256, plan hash, source/tested identity
```

Store full raw command logs, coverage JSON and binary fixture outside repo under unique owned EVIDENCE; hashes via `sha256sum`, no raw secrets/PEM/DER/passwords, actual schema bytes from user data, etcd data dir, profiles, build artifacts or binary release committed. Fixtures are generated synthetic data; evidence still sanitized. For command receipts use TSV columns `gate,stage,source_sha,tree_sha,start_utc,end_utc,cwd,argv,topology,exit_code,result,log_path,log_sha256` (escape TSV if needed); actual stdout/stderr full, no fabricated counts. `case-traceability` columns `invariant,case_id,subcase,test_symbol,fixture/topology,source_sha,status,observed_assertion,receipt`; exact selected counts and names including ignored parent selection/actual real run, no unresolved rows silently dropped. `real-etcd-receipts`: version/archive hash, actual PIDs/native IDs (synthetic), loopback endpoint, data-dir ownership/restart identity, role type not cert bytes, actual root test observation, exact logical versions/IDs and transaction conflict outcomes, explicit cleanup result, elapsed watchdog only for correctness (not benchmark). For failed attempts record classification and actual reason/repair/retry. `ci-results` may initially say pending; actual final result in PR description/comment to avoid extra CI loops. Exact `TESTED_D02` and FINAL_D02 diff proof and remote verified identity. No history rewrite. Any implementation contract deviation not exactly preauthorized in matrix requires maintainer decision before acceptance.

### 12.3 PR description (fill actual results only)

Title `Distributed D02 — durable index catalog and fixed shard topology`.

> Implements the D02 metadata authority on real etcd: explicit cluster bootstrap/open, immutable logical index IDs and qualified logical shards, deterministic fixed routing, versioned core schema descriptors, metadata-only create/rename/replace-schema/tombstone lifecycle, linearizable pinned catalog views and bounded pages, atomic conditional mutations with immutable operation receipts and explicit ambiguous-write handling. Uses pinned etcd-client and existing D01 TLS stack; no changes to core/objectstore/D01 wire, no query, placement, writer grant, shard publication, actual readiness, physical deletion, or multi-index authorization. Adds the required authenticated etcd acceptance job to the existing QA aggregator. [actual TESTED_D02 SHA/tree, local gate counts/coverage and actual hosted statuses/run identity]. Independent review and maintainer merge pending.

Do not mark PR ready/merge, release, force-update or change ruleset. Rollback if defect: stop catalog operations, preserve metadata and actual receipts, revert code only with maintainer review; never delete namespace, reset allocation, restore etcd snapshot blindly or run physical GC. For ambiguous mutation retain same op ID, reconcile using immutable receipt and exact command; if lost command ID, no automatic recovery claim, operator intervention. Old binary cannot read D02 catalog through product API; no backward-compatible catalog format migration claimed. No state change to actual service deployment is authorized by this plan.

## 13. Binding preauthorized architectural decisions and exception-handling matrix

Evaluate before acting. AUTO-RESOLVE means apply **only** exact permitted response after verifying trigger; record evidence, then continue. DEFER AND CONTINUE means affected decision/gate BLOCKED; execute independent safe work without assuming missing result. HARD STOP means halt affected work immediately; if inseparable (baseline/safety/authority) stop PR. No generic discretion. Most restrictive matching row wins; normative architecture/invariants outrank matrix. Unknown condition M19 HARD STOP, request smallest amendment/decision. No matrix row waives acceptance, changes protocol/design, licenses scope expansion, merging, release or destructive state action.

| ID | Exact observable trigger / source check | Category | Preauthorized action / fallback | Prohibited action | Evidence, dependent gates, escalation owner |
|---|---|---|---|---|---|
| M01 | Dirty worktree, #148 not actually merged/accepted required hosted qualification, BASE not verified actual main, predecessor source mismatch, PR/branch ownership ambiguous | HARD STOP (global baseline) | Record exact Git status/ref/PR/run/source discrepancy; no D02 edits; request maintainer resolve. Read-only independent planning allowed. | Stash/reset/force push, merge #148, stack D02 on unmerged D01, skip hosted prerequisite | P0; maintainer |
| M02 | Actual merged #148 uses merge/squash/rebase or main advanced only evidence/doc changes; exact reviewed D01-F2 executable/test/contract/QA/lock inputs preserved, ancestry and actual hosted acceptance verified | AUTO-RESOLVE | Adopt actual BASE SHA/tree, record full source-equivalence diff and actual PR merge/CI proof; preserve intervening docs. If any relevant change or unclear identity M01/M19. | Use assumed SHA, ignore changed source, rebase conflicting work | P0/Q01/Q05/H; maintainer if not exact |
| M03 | Authorized D02 branch already exists and same owned PR/branch, clean, exact verified BASE ancestor, all intervening changes match this plan and no conflicting work | AUTO-RESOLVE exact continuation | Fetch/fast-forward only, inspect actual implemented inventory and receipts, resume unfinished stages; retain prior evidence only on equivalent exact inputs. If no branch create once from BASE. If nonqualifying M01/M19. | Duplicate branch/PR, force/rewrite, discard owner changes, repeat full tests solely to restart | P0/P1; maintainer |
| M04 | Resolved pinned API syntax/signature differs only in ownership/argument spelling/type or documented CLI flag; actual source proves exact prescribed behavior (including root role explicit creation if required, restart flag, coverage merge syntax) | AUTO-RESOLVE mechanical only | Inspect exact pinned source/help; use equivalent private signature/import/CLI invocation, retain all bounds/semantics, record exact old/new and focused test. No changes to protocol, dependency selection, error ordering, security, test oracle. | Invent method, alternate library, relax mTLS/role/limit, choose alternate design or add dependency | P2–P5/Q; architecture reviewer if equivalence not proven |
| M05 | Exact etcd-client release incompatible/unavailable, lock removes/changes old package identities or standalone graph, extra incompatible Tonic/Prost/TLS, new relevant advisory/licence issue, pinned protoc mismatch | HARD STOP affected dependency (global if build impossible) | Preserve lock/source/audit/provenance/graph evidence; no dependent adapter work. Continue safe pure contract/docs/tests only if isolated. Request explicit dependency decision. | `cargo update`, version substitution, unapproved feature, system protoc fallback, fork, manual lock, change core, waive new exposure | P0/P3/Q01; dependency/security/architecture maintainer |
| M06 | Pinned toolchain/components, coverage tool, Python, exact library source or required loopback binary/prereq absent | DEFER AND CONTINUE / HARD STOP if essential build cannot proceed | Exact documented pinned rustup setup if absent; locked Cargo fetch of selected sources; §9 vendor path and official asset acquisition only. Record blocker and continue independent source/docs/test design. No acceptance until prerequisite real. | Alternative compiler, arbitrary installer, ambient system dependency, fake topology, PATH substitution | P0/P3/P5/Q; local operator |
| M07 | Test fixture impossible solely due stricter already-approved bounds; private seam permits exact invalid byte/count test, or literal oracle setup typo proven against specified expectation | AUTO-RESOLVE exact fixture only | Use prescribed private isolated seam for over-limit/overflow; record representability proof; correct test setup to literal expected contract (not production-derived). Preserve failed red. If semantic expected result ambiguous M19. | Relax limits, weaken oracle, delete subcase, fake reachable production state or change expected to match incorrect implementation | P1/P3/P4/Q04; reviewer |
| M08 | Introduced compiler/lint/test/logic defect in authorized scope with exact correction implied by plan, no new design | AUTO-RESOLVE | Fix narrow source/test bug, add/restore exact regression assertion, rerun relevant focused tests; if terminal candidate invalidated, re-freeze and repeat affected mandatory gates. Preserve prior failure. | Broad refactor, add lint allow/unsafe, delete test, change contract/threshold/timeout to mask defect, fix unrelated core/benchmark | P2–P6/Q/H; reviewer if exact fix not specified |
| M09 | Official pinned fixture/archive or locked dependency download fails with HTTP 429/5xx or transient network timeout, no integrity discrepancy | AUTO-RESOLVE once then DEFER AND CONTINUE | Preserve first failure; retry identical fixed URL/locked fetch once in owned temp; verify size/SHA/version; if unavailable mark real/dependency blocked, continue independent safe work. Hash/size/version mismatch => HARD STOP M05/M19, not retry alternate asset. | Change release/digest, mirror/unsigned binary, skip TLS/checksum, infinite retries | P3/P5/Q03/H; local operator/CI owner |
| M10 | Actual owned etcd child bind port collision proven before readiness, or one real timing-sensitive failure suspected host scheduling with correct fixture and no semantic violation proven | AUTO-RESOLVE exact one retry only | For bind collision reap owned child, fresh ports/fresh owned empty dir, retry once. For timing case preserve failure, verify prerequisites/barrier, rerun **same exact scenario once**, no larger timeouts or altered oracle; classify flaky only with evidence. Still failed/ambiguous mandatory row blocks. | Attach to foreign process, kill unrelated PID, reuse corrupt dir, increase time budget, mock etcd, retry-until-green | P5/R/Q03; local operator/reviewer |
| M11 | Authenticated GitHub push/CI read unavailable after verified local BASE/ownership; hosted pending/unavailable | DEFER AND CONTINUE | Complete local authorized source/evidence, report exact access/pending blocker; if push available deliver one existing/new draft with accurate local status, no READY claim. Baseline identity unavailable M01. | Fabricate hosted result, open duplicate PR, modify permissions/settings, promise later pass | Q06/H; maintainer/CI owner |
| M12 | Actual real etcd TLS/RBAC/prefix compare/atomic Txn/MVCC compaction/restart semantics differ from approved expectation or required real evidence cannot be established | HARD STOP affected contract | Preserve exact sanitized observed response, pinned source, request/fixture and invariant; only exact source bug correction M08 if prescribed semantics achievable. Otherwise request decision, continue independent pure tests/docs. | Disable auth/lease checks, use plaintext/serializable read, fake success/receipt, replace real test with fake, change hash/routing or namespace design | I01–I09/R/Q03; architecture/security reviewer |
| M13 | Coverage tool/profile collisions, missing actual child or real adapter profiles/production rows, changed mandatory code unexercised or coverage below floor | DEFER AND CONTINUE / HARD STOP if unresolved | Inspect exact same-candidate profile paths and tool documented semantics; fresh owned profile group, correct candidate-specific invocation or add missing behavior-focused tests within allowlist, new freeze/rerun as required. One targeted ordinary real case can supplement topology evidence but never replaces valid coverage. Preserve attempts. | Lower floor, exclusions, fabricated profiles, compare averages, run ordinary full suite in lieu of coverage, ignore actual missing tests | Q03/Q04/H; coverage/QA owner |
| M14 | Synthetic merge fixture event identity/schema invalid with unchanged classifier expecting known field, e.g. head SHA equals synthetic merge rather than candidate | AUTO-RESOLVE fixture only | Correct exact known event fields to actual BASE/HEAD/tree/ordered parents/ref; preserve failed attempt and rerun cheap fixture. Legitimate FULL not failure. | Force scope, edit classifier, incomplete delta, fake event, push synthetic merge | Q05; QA owner |
| M15 | Whole PR selects legitimate FULL (expected); or classifier/aggregator incorrectly omits mandatory workspace/etcd or selected job missing/skipped/cancelled/fails | AUTO-RESOLVE for legitimate FULL; HARD STOP for omission/failure | Accept FULL and all selected hosted jobs; no local duplication. For wrong omission or aggregate defect preserve logs and narrow authorized QA fix only if exact prescribed table correction M08, otherwise STOP. | Force RPC/DOCS, bypass required `rust`, weaken gate, split PR to game routing, change classifier unapproved | QA01–QA10/Q05/H; QA maintainer |
| M16 | Hosted selected job fails solely due documented external acquisition (e.g. Maven Central 429 or exact pinned asset download transient), exact current head/merge unchanged, actual log proves failure before product check | AUTO-RESOLVE one narrow failed-job retry if available; otherwise DEFER AND CONTINUE | Preserve actual job log/classification/run/attempt; once rerun only failed job(s) on same run (`gh run rerun <id> --failed` if applicable, inspect selected rerun behavior) after verifying no source/base change; observe final required aggregator. If still fails or retry unavailable, hosted blocked; no READY. | Rerun all green jobs/workflow solely for external failure, change dependencies/Gradle/CI policy, hide original failure, repeated attempts until green | H01–H03; CI owner |
| M17 | Existing D01 advisory versions or unrelated pre-existing failure documented; exact graph/use unchanged or deterministic baseline reproduction/equivalent evidence | AUTO-RESOLVE preserve documented maintenance follow-up only if no new exposure; DEFER AND CONTINUE for mandatory gate failure | Verify unchanged identity/reachability and record; no dependency update. If mandatory test fails, classify and preserve narrow baseline proof; still blocks acceptance unless explicitly maintainer resolved. New relevant issue M05. | Call unrelated/flaky without proof, fix unrelated crate, waive mandatory failure, cargo update | Q01/Q/H; security/owning maintainer |
| M18 | Final evidence-only Markdown update after TESTED_D02; all source/test/build/manifest/lock/workflow/contract inputs byte-identical | AUTO-RESOLVE | Verify exact name-status/diff, record hashes/FINAL_D02, rerun cheap Q05; no package rerun solely docs. Report final hosted run in PR comment/description rather than repeated status commits. If any input changed new readiness/freeze. | Label source change evidence-only, re-use stale CI, endless status commit, rewrite D01 history, omit raw failure receipt | Q05/Q06/H; reviewer |
| M19 | Any unforeseen condition not exactly covered above, new authority/security/format/routing/schema/lifecycle/authorization/restore/QA decision, changed relevant source, contradiction, required oracle cannot be proven, change outside allowlist, external source/API uncertainty affecting correctness | HARD STOP affected work (global if inseparable) | Report exact file/symbol/command, observation, invariant, evidence, blocked tasks/gates and smallest decision/amendment needed; continue only demonstrably independent safe work. Request maintainer/architecture/security/QA owner approval before dependent implementation. | Improvise, broaden scope, invent API/schema/security fallback, silently weaken contract, declare PASS/DONE, merge | Any dependent gate; named owner/maintainer |

Do not stop simply to provide progress report; successful preflight, ordinary test/stage or AUTO-RESOLVE action is not approval boundary. If P1 identifies genuine contradiction, do not let low-reasoning agent choose alternate architecture. All unknown conditions stop dependent work. A blocked external gate never justifies abandoning unrelated safe deterministic work or claiming qualification.

## 14. Reviewer checklist, acceptance and dependency handoff

### 14.1 Required adversarial self-review before READY

For every high-risk invariant, name concrete incorrect implementation that the actual executed test would reject, with source/test and actual receipt. At minimum:

| Incorrect implementation to challenge | Required evidence |
|---|---|
| `open` auto-creates missing root or ignores orphan/foreign state | U13/U14/R01/R09, raw no-write proof |
| create writes index/name/schema in separate puts or allocates counter before successful Txn | U15/U16/U21/R03, exact compare/write lists and same revision |
| stale expected version overwritten, old name released too early, duplicate name after race | U17/U18/U21/R04 |
| same op ID creates new index after timeout or replay checks current name before receipt | U20/U22/U23/R05/R08 |
| old view uses latest for second read, name-reuse substitution or page drops tombstone/hole | U24/U25/R02/R06 |
| routing uses randomized hash, normalizes UTF-8 or depends on name/schema | U03/U04/U05/R02/R08 |
| schema guessed from Rust tags, ignores binding digest or loses old version | U06–U09/U19/R02/R06 |
| wrong namespace/native ID/lease/record accepted, corruption hidden as NotFound | U10–U14/U24/R06/R09 |
| deadline restarts per Range or lost reply promoted to definitive failure/success | U22/U23/U27/R10 |
| mTLS/RBAC bypass (root/password/plaintext/ambient trust), fake etcd or skipped parent | U28/R07 actual child, R roster/receipt, QA05–QA09 |
| required etcd job omitted under RPC/FULL or aggregator accepts skipped job | QA01–QA10 and actual hosted H02/H03 |
| D02 metadata advertised as active/physical deletion/writer fencing or core behavior changed | source diff, public API audit, I06/I10 and Q01 |

If any row has no actual meaningful assertion, add missing bounded test within plan or M19. Do not rely on coverage/green related suite or agent self-review alone.

### 14.2 Objective acceptance checklist

- [ ] Actual #148 accepted merge proven; correct BASE and owned new/existing D02 branch; no predecessor change.
- [ ] All prescribed source modules/API/codec/routing/transaction/limits/error/lifecycle behavior implemented; exact allowlist and unchanged protected files/core graphs/lock identities, dependency/source/licence/advisory proof.
- [ ] All U01–U31 subcases executed at required topology, independent oracles, no fake product implementation; public API/selector reserved seam, no new D01 wire/caps.
- [ ] QA01–QA10 actual tests pass; actual whole-PR FULL classification, exact job guard/aggregation, no existing gate weakened or duplicate trigger.
- [ ] Actual pinned etcd v3.6.17 binary verified, actual mTLS/RBAC, R01–R10 executed (ten selected parents, real child PIDs/native IDs, persistent restart/cleanup and no external endpoint); no fake/skip/partial success.
- [ ] Local Q01/Q02/Q03/Q04/Q05 PASS at exact frozen source, complete affected package incl unchanged D01 test inventory and two disjoint coverage executions, >=85% Distributed line coverage from merged profiles, no new exclusions, changed required behavior exercised.
- [ ] Exact final evidence-only diff and remote head, current actual hosted scope/workspace/etcd-catalog/RustFS/adapter/Python and required `rust` aggregator success; actual merge SHA/tree/parents match tested inputs.
- [ ] Actual implementation and docs agree; all failures, decisions, residual risks, command logs/hash and source identities recorded; no unverified gate marked PASS. No perf/HA/DR/FP-002/shard readiness claim.
- [ ] No merge/release/D03 or DONE before independent reviewer and maintainer authorization.

### 14.3 Explicit residual limitations / deferred owners

| Limitation | Disposition / owner |
|---|---|
| One actual etcd member, persistent process restart and concurrent clients; not multi-member quorum/election/leader fencing | Accepted D02 scope. D03 owns real multi-member failover, leadership term/desired-vs-observed placement and watch reload. Current CAS serializes metadata mutations, not a leader grant. |
| mTLS etcd CA-issued CN and scoped RBAC assumed correctly provisioned by operator; no production PKI lifecycle/tenant authorization/remote admin API | D02 validates explicit TLS and real RBAC fixture. D03/D13 security/operations and D08 per-index authorization own later policy. No claim of malicious root resistance. |
| Native cluster mismatch detected, explicit bootstrap no auto-reset; restored data with same identity/rollback, concurrent endpoint identity switch, catastrophic metadata loss | D14 DR-002 quarantine/recovery barrier and ObjectStore reconciliation required. No stale writer safety/restore proof from D02. Operator must not restore/rebootstrap an existing cluster blindly. |
| D02 `Creating`/`DeletingUnprovisioned`/`Deleted` metadata only; no `Active`, no real shard data, writer fencing, drain, physical deletion | D03/D04/D05/D13/D14 explicitly extend lifecycle and require FP-002, retention/GC safety. Never call D02 finalizer on provisioned indexes. |
| Schema updates restricted to pre-provisioning and built-in analyzers, version cap1024, 128 fields/32KiB descriptor | Accepted initial catalog admission constraints; future compatible live schema migration/extension needs reviewed design, not core format change. |
| Global small meta serialization point for control mutations, bounded pages and 10s operation budget; immutable receipts/schema versions/tombstones grow until quota | Accepted initial control-plane design, no performance claim. D13/D14 own sizing/retention/backup; no auto GC or pruning. |
| Actual after-commit network lost-ack not deterministically injected in real single-member fixture; scripted boundary covers uncertain classification and real replay/restart proves durable receipt | Accepted D02 limitation; D03/D13 failure injection and operations qualification later. No exactly-once external side-effect claim. |
| MVCC view may expire under compaction; no query generation protection, no global atomic cross-index data snapshot | D07/D08/D11/D14 own pins, selection auth and query/cursor semantics. D02 returns metadata view only. |
| No live index-set resolution/selection auth, no query capability advertised | D08/D11; reserved typed trait only. IG-01 index identity portion established, cross-index query/graph identity tests remain open. |
| External etcd-client requires explicit pinned PROTOC environment for Distributed/workspace builds | Documented setup chosen by this plan; no standalone core requirement. Future installation automation is separate review, no system compiler/toolchain change. |
| Existing D01 dependency advisory findings if still present unchanged | Preserve documented maintenance follow-up; any new relevant exposure blocks under M05. |

### 14.4 Completion dispositions (exact)

- `D02_IMPLEMENTATION_INCOMPLETE`: mandatory behavior/test inventory unfinished or feature defect unresolved; no local/hosted ready claim.
- `D02_BLOCKED_DECISION_REQUIRED`: explicit M01/M05/M12/M15/M19 or indispensable blocker; identify affected gate, source, evidence and independent completed work.
- `D02_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: all local mandatory correctness and Q gates actually pass, selected hosted not yet complete/accessible. Implementation complete, not merge-ready.
- `D02_HOSTED_ACCEPTANCE_FAIL_OR_BLOCKED`: local accepted, required hosted failure/blocked; preserve actual logs, classify, no READY/DONE.
- `D02_IMPLEMENTED_AND_QUALIFIED_READY_FOR_REVIEW`: all mandatory local + hosted acceptance PASS at exact identities, evidence-only proof, no outstanding required case, independent review and maintainer merge pending. This is not DONE/merged/released.

Final coding-agent report (literal fields):

```text
DISPOSITION:
REPO / BRANCH / PR / DRAFT STATE:
D01 MERGE / QUALIFIED PREDECESSOR RUN:
BASE / BASE_TREE / START:
TESTED_D02 / TESTED_TREE:
FINAL_D02 / FINAL_TREE / REMOTE_VERIFIED:
PLAN_SHA256:
IMPLEMENTATION INVENTORY / I01..I10:
U01..U31 / R01..R10 / QA01..QA10 actual execution table:
Q01..Q06 command/result table, tested SHA:
PACKAGE COVERAGE (covered/lines/percent), actual test counts and profiles:
REAL ETCD version/archive SHA, process/native IDs, RBAC/Txns/restart/cleanup:
LOCK/FEATURE GRAPH/CORE AND D01 FROZEN PATH PROOF:
Q05 exact scope/reason/synthetic merge/parents:
HOSTED actual run/attempt/merge SHA/tree/parents, each selected/skipped job, required rust:
MATRIX decisions, failures/retries/classification, blocked dependencies:
TESTED_D02..FINAL_D02 evidence-only proof:
Residual limits / reviewer action / maintainer merge pending:
```

### 14.5 Dependency-ordered handoff

D02 delivers the catalog metadata authority, identity/routing and schema descriptor foundations required by D03 Coordinator HA/placement, D04 fenced publication, D05 node/shard lifecycle, D07 dispatch and D08 cross-index selection. D03 must use same logical IDs, independently revision desired placement/membership/incarnation, real etcd election/term-fenced control-plane mutations and watch compaction reload; D02's CAS meta is not leadership or installed writer authority. D04 must explicitly qualify one ObjectStore pointer, owner epoch/recovery generation and real provider CAS before durable writes. D05 validates actual core format/schema fingerprint before readiness. D08 owns actual authorized index-set resolver and source-qualified logical contract, D11/D12 query snapshot/stream. D13/D14 own actual lifecycle/GC/DR. D15 owns complete release qualification. No next package implementation until D02 accepted and merged. No graph/vector/ontology/join scope. Preserve current single-index core and D01 RPC foundation.

## Appendix A — independent literal fixtures

Use these as independent test oracles; compute once independently using Python `struct.pack`/`hashlib` (not Rust production codec). Catalog values BE, core descriptor opaque LE as current core `ByteWriter` methods. Literal schema vector: single `n` field I64 (tag4), Single (tag0), stored-only flags2, Positions default descriptor version1, id0, no analyzer/normalizer, reserved0, no primary timestamp. Core `encode_optional_binding(None)` presence tag zero; verify pinned source before implementing, if source differs M19, not invent vector. Name/cluster/IDs as prescribed. Hashes below generated at plan authoring from literal specified bytes; all Rust test expected literals fixed, never call production encoders for expected output.

- Core descriptor (21 bytes): `0100010000000000000001006e0400020000000000`
- Core descriptor SHA-256: `0a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad`

Fixture CID `21212121212121212121212121212121`, native ID `0x0102030405060708`, initial next=1/C=0; create index ID1, name alpha, count16, schema1, Creating, C1; operation ID `01010101010101010101010101010101`. Exact envelope bytes (hex):

**Meta** (body 40, record 84 bytes)

```text
51434154000101000000002821212121212121212121212121212121010203040506070800000000000000010000000000000000af8a07c050c136c25b355cdc75a084900d6ef310f8f8941e5ee96ae456919f2d
```

**Index** (body 93, record 137 bytes)

```text
51434154000102000000005d21212121212121212121212121212121000000000000000105616c70686101000000000000000100000000000000010a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad0000001000010000000000000001505bd65b55f6bda7a438c9e3934fd593d3b246ff3b039789ec635840f66fd8d6
```

**Name** (body 30, record 74 bytes)

```text
51434154000103000000001e2121212121212121212121212121212105616c7068610000000000000001e2a1ab98ce8502572c2504b3a2b6034f55f2b1088a8557efd4853528188aa44f
```

**Schema** (body 89, record 133 bytes)

```text
5143415400010400000000592121212121212121212121212121212100000000000000010000000000000001000000150100010000000000000001006e04000200000000000a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dad078f86e00e4d2ff9b135365164f6ff41ae22b1278d04d17833f10f69ecab9a53
```

**Receipt** (body 128, record 172 bytes)

```text
514341540001050000000080212121212121212121212121212121210101010101010101010101010101010101ea7fb084ea7c6766ba803f447d47c4e917b33bc23abe2d5f6b7acd2f228494cc0000000000000001000000000000000105616c7068610100000000000000010a4f46f5b7d5abfd028468fac4ed2de1d6e18ee6db4f4f674ff0ae9760d84dadcf86de1651c399c09c0b9d03ca5de992e71a417fe34f8028054f4edd5a6d41f6
```

Create command digest: `ea7fb084ea7c6766ba803f447d47c4e917b33bc23abe2d5f6b7acd2f228494cc`

Rename ID1 expected entry1 to beta, operation ID `02020202020202020202020202020202`, digest: `93d1c4336c39ba2ac879328037ff1cbd213a1c393c6e446feb7415676626c842`

Fixture meta after successful create: same cid/native, next=2, C=1, record kind1, checksum recalculated from literal bytes. Use literal transaction compare/write table §6.5. Receipt historical name alpha even after rename. Unknown kind/version tests mutate header and recompute checksum independently when testing semantic rejection, not only hash failure.

## Appendix B — inspected references and source reconciliation

Repository planning source is the D01-F2 accepted head `b78133fae198719eb44af60aa6c5cece801aa26c` (not merged as of inspection). P0 verifies actual `main` after assumed merge; no invented merge SHA. Relevant exact source references:

- [D01 PR #148](https://github.com/yduchesne/quervant/pull/148), [reviewed F2 implementation](https://github.com/yduchesne/quervant/commit/741da1151ced6190dbf49176ea1bf399abdd64ac), [planning head](https://github.com/yduchesne/quervant/commit/b78133fae198719eb44af60aa6c5cece801aa26c).
- [Detailed PR Plan Authoring Guide](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md), [QA execution policy](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/docs/QA_EXECUTION_POLICY.md), [testing](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/docs/TESTING.md), [distributed roadmap](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/docs/distributed/ROADMAP.md), [W0 contract review](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/docs/distributed/W0-CONTRACT-REVIEW.md).
- [Core schema](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-core/src/contract/schema.rs), [DocumentKey](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-core/src/contract/document.rs), [canonical CodecSchema](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-core/src/segment/schema.rs), [AnalyzerRegistry/SchemaAnalyzerBindings](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-core/src/analysis/registry.rs), [SegmentLimits](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-core/src/segment/limits.rs).
- [D01 TLS](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-distributed/src/rpc/tls.rs), [manifest](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/crates/quervant-distributed/Cargo.toml), [QA classifier](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/tests/qa/classify.py), [gate](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/tests/qa/check_gate.py), [CI](https://github.com/yduchesne/quervant/blob/b78133fae198719eb44af60aa6c5cece801aa26c/.github/workflows/ci.yml).

External official upstream sources used to choose fixed implementation (verify exact resolved source and actual binary in P0/P3/P5; planning did not execute Cargo resolution or actual etcd tests):

- [etcd-client v0.20.0 Cargo.toml](https://github.com/etcdv3/etcd-client/blob/v0.20.0/Cargo.toml), [build.rs](https://github.com/etcdv3/etcd-client/blob/v0.20.0/build.rs), [Client and ConnectOptions](https://github.com/etcdv3/etcd-client/blob/v0.20.0/src/client.rs), [KV APIs](https://github.com/etcdv3/etcd-client/blob/v0.20.0/src/rpc/kv.rs), [header/key metadata](https://github.com/etcdv3/etcd-client/blob/v0.20.0/src/rpc/mod.rs), [retry conditions](https://github.com/etcdv3/etcd-client/blob/v0.20.0/src/caller.rs), [errors](https://github.com/etcdv3/etcd-client/blob/v0.20.0/src/error.rs).
- [etcd v3.6.17 official release](https://github.com/etcd-io/etcd/releases/tag/v3.6.17), [release asset metadata](https://api.github.com/repos/etcd-io/etcd/releases/tags/v3.6.17), [official patch announcement](https://etcd.io/blog/2026/nov-17-patch-release/), [pinned transaction compare implementation](https://github.com/etcd-io/etcd/blob/v3.6.17/server/etcdserver/txn/txn.go).
- [etcd v3.6 API guarantees](https://etcd.io/docs/v3.6/learning/api_guarantees/), [KV and transaction API](https://etcd.io/docs/v3.6/learning/api/), [API reference](https://etcd.io/docs/v3.6/dev-guide/api_reference_v3/), [configuration flags](https://etcd.io/docs/v3.6/op-guide/configuration/), [transport security](https://etcd.io/docs/v3.6/op-guide/security/), [RBAC and TLS common name](https://etcd.io/docs/v3.6/op-guide/authentication/rbac/).
- [cargo-llvm-cov merged coverage documentation](https://github.com/taiki-e/cargo-llvm-cov#merge-coverages-generated-under-different-test-conditions) (verify installed version/help before invoking). Tokio strict timeout issue already established by accepted D01-F1 tests and pinned source.

**Final instruction to the agent:** pull latest actual main and prove accepted D01 merge first. Implement the prescribed D02 design, not an alternative catalog architecture. Continue through all successful stages without routine approval. Use exact matrix before exceptions; unlisted cases STOP dependent work and request amendment. Complete only the authorized narrow scope, execute actual selected local/hosted gates at immutable identities, deliver truthful evidence, leave PR unmerged for independent review.
