# D02 — Distributed index catalog and fixed routing topology

**Status:** implemented and locally qualified. Metadata-only. No query,
placement, writer-fencing, shard-publication, readiness or physical-deletion
capability is claimed. Independent review and maintainer merge are pending.

This document is the source-qualified contract for the D02 delta. It does not
re-open D01 or pre-approve D03+.

## 1. What D02 is

`quervant-distributed::catalog` is a trusted, embedded Rust catalog backed by
**real etcd v3**. It is not a network service, HTTP/gRPC admin API, D01
capability, or shard-readiness signal.

It provides:

- immutable logical cluster / index / operation / qualified-shard identities;
- a versioned fixed-shard routing function;
- versioned canonical core schema descriptors;
- a metadata-only `Creating → DeletingUnprovisioned → Deleted` lifecycle;
- pinned linearizable catalog **views** and bounded keyset pages;
- atomic conditional mutations with immutable **operation receipts** and
  explicit ambiguous-write handling.

It deliberately does not provide: placement, membership, leadership, writer
fencing/grants, ObjectStore pointers, shard publication, physical deletion,
index-set authorization, query execution, cursors, watches, caches, GC or
disaster recovery. Those belong to D03/D04/D05/D07/D08/D13/D14.

The only durable authority is etcd. Local memory is never authoritative. There
is no automatic bootstrap, no implicit retry of any mutation, and no fallback
to "latest" for a held view.

## 2. Identities and routing

| Type | Rule |
|---|---|
| `ClusterId` | 16 nonzero bytes; exactly 32 lowercase hex; operator-supplied. Distinct from the physical etcd id. |
| `IndexId` | nonzero `u64`, allocated once from `meta.next_index`, canonical 16 lowercase hex, ascending numeric order. Never reused. |
| `OperationId` | 16 nonzero bytes, caller-generated/retained, 32 lowercase hex; idempotency key separate from index identity. |
| `SchemaVersion` | `1..=1024`, checked `+1` on real replacement. |
| `EntryVersion` | the catalog version of the last successful entry mutation; optimistic precondition. |
| `IndexName` | ASCII `1..=63`, first `[a-z0-9]`, rest `[a-z0-9_-]`; exact, no folding/trimming/Unicode. |
| `LogicalShardId` | `(ClusterId, IndexId, u32)`; no node/epoch/placement fields. |

Routing is fixed version 1: `SHA-256(DocumentKey::as_str().as_bytes())`, first
eight digest bytes as an unsigned **big-endian** `u64`, modulo the fixed shard
count (`1..=1024`). No normalization, case folding, analyzer use, placement or
revision input. Identical keys on different indexes may select the same shard
number but have distinct qualified identities.

## 3. Persisted format

One namespace per etcd deployment: `/quervant/v1/`. Catalog prefix
`/quervant/v1/catalog/`. No per-shard, placement, lease or publication records.

| Key | Record |
|---|---|
| `meta` | cluster binding + `next_index` + logical catalog version |
| `indexes/<16hex-id>` | lifecycle, current name/schema reference, routing |
| `names/<exact-name>` | unique name → index id |
| `schemas/<16hex-id>/<16hex-version>` | immutable canonical core descriptor |
| `ops/<32hex-op>` | immutable committed mutation receipt |
| `provisioning/<16hex-id>` | D04-P1 durable provisioning progress bitmap + frozen binding |
| `/quervant/v1/publication/grants/<16hex-id>/<8hex-shard>` | D04-P1 initial grant-allocation domain |
| `/quervant/v1/publication/recovery/<16hex-id>/<8hex-shard>` | D04-P1 initial recovery-control gate |

Every value is a versioned `QCAT` envelope: magic, `u16` BE format version,
kind, reserved, `u32` BE body length, body, then a SHA-256 trailer over
`b"quervant-catalog-record-v1\0" || frame`. All catalog integers are
big-endian. The core schema descriptor inside a schema record is the existing
canonical core `CodecSchema` bytes (little-endian, opaque to the catalog).
Decoding rejects truncation, trailing bytes, corruption, unknown kind/version,
and non-canonical encodings.

Kinds 1–5 are the D02 records. D04-P1 adds three further QCAT v1 kinds under
the same envelope and canonical re-encode check: kind 6 `ProvisioningRecord`
(frozen cluster/index/operation, schema version and fingerprint, routing, and a
canonical per-shard confirmed bitmap), kind 7 `GrantAllocation` (the explicitly
established empty generation-1 domain: no highest epoch, no latest grant) and
kind 8 `RecoveryControl` (generation 1, `NORMAL` phase, no recovery operation).
Kinds 7/8 are durable, unleased and **immutable** in D04-P1: any reserved
presence/phase value, a different generation or trailing bytes is
`CorruptMetadata`. The bitmap length is exactly `ceil(shard_count/8)` (at most
128), shard `i` is bit `i%8` of byte `i/8` (least significant first), and unused
high bits of the final byte must be zero. Progress only changes a zero bit to
one; no operation clears a bit or rewrites an established domain.

`meta` is the serialization guard for all catalog mutations. Mutations increment
the logical catalog version exactly once and are submitted as **one** etcd
transaction with comparisons against the exact observed meta bytes/revision,
the observed entry/name/current-schema mod revisions, and version-zero
preconditions for every newly created key. The failure branch is always empty.

## 4. Reads and views

A view is admitted at one linearizable exact meta read and binds
`(logical cluster id, expected physical etcd id, mvcc revision R, catalog
version C)`. Every dependent read pins `revision = R`; there is no latest
fallback, no cache, and no implicit name re-resolution. A compacted view is
`SnapshotExpired`. Pages are bounded to 32 entries, ascending by `IndexId`,
contiguous (a hole is corruption), and include tombstones.

`CatalogView` has **no public constructor or deserializer**: a view can only be
produced by a successful validated catalog read, so a caller cannot fabricate a
pinned revision or catalog version.

Range replies are validated before any record is used: an exact read must return
exactly the requested key (not merely a greater key), a page must be strictly
ascending and inside `[start, end)`, every pair must carry positive
`create <= mod` revisions with `lease == 0`, and a pinned read must observe
`reply.revision >= R`. A malformed or oversized reply is never partially used.

## 5. Schema descriptors

The catalog never defines a schema format. `SchemaDescriptor::from_schema`
resolves the pinned built-in analyzer registry, produces the core canonical
`CodecSchema` bytes, and stores SHA-256 over exactly those bytes.

The **same** admission rules apply to a descriptor read back from etcd: the
fingerprint is verified **before** parsing, the descriptor version is 1 or 2
(other recognized versions are `UnsupportedFormat`), the bytes must re-encode
canonically, and the reconstructed schema must pass D02 admission (1..=128
fields, field names 1..=128 bytes without NUL, explicit analyzer on indexed
text, explicit normalizer on indexed keyword). A structurally valid core
descriptor that violates D02 admission is `CorruptMetadata`, never silently
accepted. A binding whose id/version/fingerprint no longer matches the pinned
registry is `IncompatibleSchema`. Old descriptor versions remain addressable
after replacement.

Schema and receipt records are **immutable**: their etcd KV version must be
exactly 1 and `create_revision == mod_revision`. A byte-identical out-of-band
rewrite is detected as `CorruptMetadata` rather than accepted.

## 6. Lifecycle

```
Absent ──create──▶ Creating ──begin_delete──▶ DeletingUnprovisioned ──finish──▶ Deleted
                      │  ▲                        (name stays reserved)              │
                      │  └── rename / replace_schema only here                      terminal
                      │
                      └──begin_provisioning──▶ Provisioning ──finish_provisioning──▶ Provisioned
                          (rename still allowed)   (rename still allowed)               (rename still allowed)
```

`Deleted` is terminal for that id forever. A name may be reclaimed only by a
**new** id after the final tombstone. There is no `Active` state, no generic
finalizer and no readiness claim. `Provisioning` and `Provisioned` never return
to `Creating`: `replace_schema`, `begin_delete_unprovisioned` and
`finish_delete_unprovisioned` are refused there, and only rename (name and entry
version) remains legal. `finish_delete_unprovisioned` must never be used to skip
physical safety for a provisioned index.

**D04-P1 implementation.** [D04-P1/P2 provisioning architecture](D04-PUBLICATION-AUTHORITY.md#durable-catalog-provisioning-and-authority-initialization-d04-p1--d04-p2) is now implemented at the metadata layer:

- Lifecycle tags 4 (`Provisioning`) and 5 (`Provisioned`) are appended to the
  existing 1–3 tags; old records decode unchanged.
- `ProvisioningOperationId` is a distinct validated nonzero wrapper over the
  existing 16-byte catalog `OperationId`. `Begin` writes its immutable D02
  receipt under that underlying id (kind 6) and `Finish` writes a separate
  receipt under its own caller-supplied `OperationId` (kind 7). Receipt
  lifecycle pairing admits `Begin -> Provisioning` and `Finish -> Provisioned`
  and keeps every historical pairing unchanged.
- The Coordinator owns the leadership proof and executes only the three
  approved plans through a dedicated fenced provisioning transaction route
  (see D03). Begin freezes schema/routing and installs the zero-bit progress
  record; per-shard progress creates only missing exact initial domains and sets
  one bit; Finish requires the complete bitmap, every exact initial domain and
  every exact initial QPUB pointer before writing the incremented meta,
  `Provisioned` entry and Finish receipt.
- The provider-neutral `ObjectStore` is used read-only by P1: one bounded
  512-byte `get` of `pointer_key(shard)`, decoded and required to equal
  `PublicationPointer::initial(shard)`. No P1 path creates, replaces or deletes
  an ObjectStore object, allocates a grant, publishes, activates or reports
  readiness.

**D04-P2 implementation.** `Coordinator::initialize_provisioning_shard` now
joins the P1 progress plan, the D04-C canonical QPUB pointer and the D04-A
`ConditionalObjectStore` contract. A fresh leader/catalog observation must
report a `Commit` progress decision and an unset bit before one strict
`create_if_absent` of `pointer_key(shard)` with exactly
`PublicationPointer::initial(shard)` bytes through an externally qualified
Authority store. Each invocation uses one absolute deadline, performs at most
one conditional create and, after a fresh exact confirmation, at most one
guarded P1 progress transaction.

An exact pre-existing pointer proceeds without a write. Any create `Ok`,
`Conflict` or `OutcomeUnknown` is followed by one fresh bounded versioned read;
only the exact decoded initial image permits progress. A conflict with an
absent pointer is a failure, unknown plus absent/unreadable stays
`AmbiguousWrite`, and a present noninitial, foreign, malformed or oversized
pointer is `InvalidAuthority` and is never overwritten. A set bit or
`Provisioned` lifecycle never authorizes pointer or raw-metadata recreation.
`finish_provisioning` remains the sole finalizer and still requires the complete
bitmap, every exact generation-1 grant/recovery record and every initial pointer
before `Provisioned`. D04-D/E/G/H/I own grants, owner installation, generation
publication and operational recovery; D14 owns out-of-band rollback handling.
Missing confirmed metadata fails closed even if no grant was ever installed, and
`Provisioned` does not imply readiness.

## 7. Trusted operator model

- One logical cluster per fixed namespace in one configured etcd cluster.
- The endpoint must be explicit `https://host:port` with no userinfo, query,
  fragment or non-root path; plaintext is rejected locally.
- Client authentication is real mTLS using the existing D01
  `ClientTlsMaterial` (explicit CA, client identity, expected DNS name).
- etcd authorization is etcd RBAC keyed by certificate common name, not the
  D01 leaf-fingerprint model. Provisioned roles are least-privilege:
  bootstrap (parent namespace), writer (catalog prefix read-write), reader
  (catalog prefix read). No root credentials are used by ordinary operations.
- The expected physical etcd id is obtained out of band, never learned from
  whatever endpoint answers.
- Physical-cluster mismatch is detected and refused. Restore with an
  indistinguishable identity, concurrent identity switching and catastrophic
  metadata loss are **not** solved by D02; D14 owns quarantine/reconciliation.

Bootstrap is explicit: `bootstrap_new` probes the parent namespace, refuses any
existing record, and commits exactly one meta record under a
`prefix version == 0` compare. After bootstrap the privileged credential is
discarded and an ordinary writer/reader handle is opened. The library never
bootstraps from `open`.

## 8. Public API (embedded)

```rust,ignore
use quervant_distributed::catalog::{
    ClusterId, EtcdCatalog, EtcdCatalogConfig, IndexName, OperationId,
};
use quervant_distributed::rpc::ClientTlsMaterial;
use quervant_core::contract::schema::Schema;

# async fn example(
#     endpoint: &str,
#     ca: Vec<u8>, cert: Vec<u8>, key: Vec<u8>,
#     cluster_id: ClusterId, native_id: u64, schema: &Schema, name: IndexName,
# ) -> Result<(), quervant_distributed::catalog::CatalogError> {
let tls = ClientTlsMaterial::new(cert, key, ca, "etcd.internal")
    .map_err(|_| quervant_distributed::catalog::CatalogError::InvalidInput)?;
let config = EtcdCatalogConfig::new(endpoint, tls, cluster_id, native_id)?;

// One-time, privileged, on a genuinely empty namespace:
// let mut catalog = EtcdCatalog::bootstrap_new(config).await?;
// Afterwards (and for ordinary processes), open only:
let mut catalog = EtcdCatalog::open(config).await?;

let view = catalog.view().await?;
let _ = catalog.get_by_name(&view, &name).await?;
let op = OperationId::from_bytes([1; 16])?;
let receipt = catalog.create(op, name, schema, 8).await?;
# let _ = receipt; Ok(()) }
```

There is no public raw KV escape hatch, no `Clone` of the client handle, and no
public backend abstraction. Concurrent writers are separate explicitly created
handles.

`catalog::selection` reserves `IndexSelector`, `IndexSetRequest` (1..=32
explicit selectors), `CatalogSelection` shape validation and an
`IndexSetResolver` trait with an explicit authorization-scope parameter. **No
implementation exists**; D08 owns authorization, alias policy and revalidation.

## 9. Failure semantics

| Condition | Result |
|---|---|
| invalid caller input / bound | `InvalidInput` / `LimitExceeded`, no I/O |
| duplicate name, stale version, bad lifecycle | typed domain error before any transaction |
| compare-false transaction | `Conflict`, no writes |
| same op id, different command | `OperationConflict`, original receipt intact |
| transport failure **before** a transaction is submitted | typed read failure (`Unavailable`/`Deadline`/`PermissionDenied`) |
| transaction submitted, reply lost/timed out/malformed/foreign identity, or acknowledged after the deadline | `AmbiguousWrite(op)`; bootstrap uses `BootstrapAmbiguous` |
| verified `succeeded=false` at/after the read revision | `Conflict` (authoritative no-write) |
| `succeeded=true` with `revision <= R` | uncertain, never a fabricated confirmation |
| compaction of a pinned view | `SnapshotExpired` |
| corrupt/foreign/unsupported persisted bytes | `CorruptMetadata` / `WrongCluster` / `UnsupportedFormat` / `IncompatibleSchema` |

There is no automatic retry. A caller that saw an ambiguous outcome must reuse
the same operation id and the same semantic command; the immutable receipt
makes replay exact.

## 10. Bounds and retention

Absolute per-operation **and** connect budget is one monotonic deadline; time is
never refreshed. The deadline starts before schema canonicalization and is
checked before submission and again before any success is published (including
`None`/empty-page results). One range ≤ 33 records; one page ≤ 32. Transactions
≤ 16 comparisons, ≤ 8 writes, ≤ 256 KiB input, 256-byte keys. Record ≤ 65,536
bytes; descriptor ≤ 32,768 bytes; ≤ 128 fields.

The D04-P1 provisioning transaction route is separate and bounded to ≤ 96
comparisons, exactly four writes for `Begin`, at most three for
`Progress`/`Finish`, the same 256-byte keys, 65,536-byte values and 256 KiB
aggregate input. Its validator admits only the prescribed catalog, provisioning
and publication-domain keys and writes for each variant; the ordinary control
transaction keeps its three-write cap and control-only key policy.

Receipts, schema versions and tombstones are retained permanently in D02. On
quota refusal the catalog fails; nothing is deleted automatically. D13/D14 own
retention, backup and maintenance sizing.

## 11. Build prerequisite

Upstream `etcd-client`'s build script needs `PROTOC` exported **before** a
Distributed or workspace build:

```bash
cargo fetch --locked
export PROTOC="$(python3 tests/etcd/protoc-path.py)"
cargo build --locked -p quervant-distributed
```

`tests/etcd/protoc-path.py` resolves the pinned `protoc-bin-vendored` 3.2.0
executable (`libprotoc 31.1`) for the exact `rustc` host. Standalone
`quervant-core` and `quervant-objectstore` do not require it.

## 12. Local real acceptance

Only an isolated, disposable etcd **v3.6.17** process (pinned official archive,
SHA-256 verified) is used:

```bash
bash tests/etcd/run.sh
```

The script installs the pinned release in an isolated temporary directory, then runs the standard Cargo real catalog, coordinator and D04-P1 provisioning suites serially. The catalog fixture starts an authenticated single-member loopback HTTPS etcd with runtime PKI and RBAC. The independent raw etcd-client oracle asserts actual MVCC bytes and metadata, deliberate corruption, scoped RBAC denial, negative TLS and restart identity. The fixture directly checks child readiness, actual reaping, joined drains and native identity across restart. Successful execution of the Rust tests is sufficient; there is no separate output validator. This catalog suite is not multi-member quorum, HA, DR, ObjectStore or performance evidence.

D04-P2 adds a separate combined runner:

```bash
bash tests/distributed/run-publication.sh
```

It installs the same pinned etcd release into its own temporary directory, exports `QUERVANT_D02_REAL_ETCD=1` and `QUERVANT_D03_REAL_ETCD=1`, resolves the pinned vendored `protoc`, and invokes `bash tests/rustfs/run-d04.sh --publication`. The RustFS runner retains its owned-or-external five-variable service contract, authenticated readiness, digest-pinned compose project and owned cleanup. The native `publication_etcd_rustfs` target starts and removes its own authenticated three-member etcd cluster, provisions an owned RustFS bucket and scoped Authority principal, and asserts exact QPUB bytes/ETags, raw generation-1 grant/recovery records and progress bits, negative authority images, a lost create acknowledgment, and successor convergence after a crash between the real create and etcd progress. This is pinned single-instance RustFS and two-shard evidence, not arbitrary S3, production IAM, all-shard latency or D14 rollback evidence.

## 13. Owners and non-goals

Reserved for later reviewed work: D03 HA/placement/leadership, D04 fenced
publication, D05 node/shard lifecycle and real core-format validation, D07
dispatch, D08 authorized index-set selection, D11/D12 query snapshots, D13/D14
lifecycle/GC/DR, D15 release qualification. D02 does not close IG-01 as a whole;
it establishes only the index-identity portion.
