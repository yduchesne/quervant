# Quervant

Quervant is an early-stage, Rust-based information retrieval system. The design separates a reusable **single-index search engine** from an independently deployable **distributed search platform**.

> **Status:** early-stage, pre-v0.1 release. The standalone core implements lexical search (including bounded prefix/glob/regex/fuzzy matching and BM25), mutable document operations, typed numeric and temporal retrieval, native JSON-path querying, WGS84 point search, projections, bounded aggregation/batch execution, snapshot-bound pagination and opt-in remote RustFS/S3-backed persistence. These capabilities have implementation and test evidence, but **PR 14 acceptance and v0.1 release qualification remain incomplete**. Distributed coordination, native graph/ontology execution, and vector/hybrid retrieval are not implemented. Do not use for production workloads.

## Workspace

| Crate | Scope | License |
| --- | --- | --- |
| `quervant-core` | Standalone single-index/single-shard indexing and searching | Apache-2.0 |
| `quervant-objectstore` | Provider-neutral object-storage adapters and test doubles | Apache-2.0 |
| `quervant-distributed` | Multi-shard placement, query aggregation, coordination, and rebalancing | Elastic-2.0 |

The crates share one Git repository but may be versioned and distributed separately. The distributed crate depends on the core, never the reverse. Service binaries (Coordinator, Aggregator, Search Node) will be added as distinct deployable targets in later PRs.

`quervant-distributed` currently provides an **internal** service/RPC foundation: transport-neutral service contracts, mTLS-authenticated roles, version/capability negotiation, typed errors and one bounded transport-diagnostic stream (`Negotiate`, `ProbeTransport`). It also provides a **metadata-only** embedded index catalog backed by real etcd v3 (`catalog`): logical cluster/index/shard identity, fixed versioned routing, versioned core schema descriptors, a `Creating`/`DeletingUnprovisioned`/`Deleted` lifecycle, pinned views, bounded pages and atomic mutations with immutable operation receipts. On top of that it provides a trusted **metadata-only Coordinator control plane** (`control`, D03): durable leadership term with a lease-backed election, term/lease/meta/observation-fenced desired state, per-node incarnation and live records, observational (not attested) readiness, and a deterministic sticky scheduler. It does **not** provide distributed querying, writer fencing, shard publication, true readiness, physical deletion, index-set authorization or deployment support, and nothing here is a public API. See [docs/distributed/D01-RPC-FOUNDATION.md](docs/distributed/D01-RPC-FOUNDATION.md), [docs/distributed/D02-CATALOG-TOPOLOGY.md](docs/distributed/D02-CATALOG-TOPOLOGY.md) and [docs/distributed/D03-COORDINATOR-PLACEMENT.md](docs/distributed/D03-COORDINATOR-PLACEMENT.md).

Building `quervant-distributed` (or the workspace) requires the pinned vendored `protoc` because the upstream `etcd-client` codegen needs it:

```bash
cargo fetch --locked
export PROTOC="$(python3 tests/etcd/protoc-path.py)"
cargo build --locked -p quervant-distributed
```

Standalone `quervant-core` and `quervant-objectstore` do not require `PROTOC`. The D02/D03 real-etcd acceptance runs with `bash tests/etcd/run.sh` (pinned official etcd v3.6.17; D02 single-member mTLS + RBAC fixture and D03 authenticated three-member fixture, each independently validated).

## Planned releases

- **v0.1 — Single-shard lexical core:** independent index writer/reader/searcher, configurable analysis, BM25, Boolean/phrase/prefix/glob/regex queries, immutable segments, durable commits and ObjectStore recovery. No distributed infrastructure required.
- **v0.2 — Multi-shard distributed lexical search:** Coordinator with etcd, independent Query Aggregator and Search Nodes, shard routing, distributed top-K, rebalancing and failure recovery. Reuses the v0.1 core.
- **v0.3 target — Vector and hybrid retrieval:** dense embedding fields, exact KNN, HNSW/ANN, metadata filtering and BM25/vector RRF. **Deferred until after v0.2.**

These are planned milestones, not shipped releases or committed dates. See [docs/ROADMAP.md](docs/ROADMAP.md).

### Optional sort-bound pruning (PERF-07-H)

For the already admitted strict single-term Keyword Top-K route (no-score or
certified deferred scoring with a certified positional postings proof), the
verified segment owner may retain optional, metered per-block sort bounds derived
from the validated column geometry. A physical block whose best possible keyword
ordinal is strictly worse than the full `K+1` heap skips detailed sort
preparation; every posting is still traversed, exact totals and duplicate policy
are unchanged, and equal/mixed/proofless blocks keep the ordinary path. No
persisted format, feature flag, public request option or dependency is added.
Local acceptance is complete on TESTED `db24d6cd2d43` and the real compacted
probe is exercised through FsDirectory and RustFS; hosted CI is unobserved and
PERF-07-I owns any latency/throughput claim. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/TESTING.md](docs/TESTING.md).

### Per-field postings detail (PERF-07-E)

Indexed `Text`/`Keyword` fields declare how much postings detail they retain:

```rust
use quervant_core::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail};
use quervant_core::contract::document::Cardinality;
use quervant_core::contract::value::FieldType;

// Membership only: no stored frequency, no stored positions.
let ids = FieldDefinition::new(
    "ids",
    FieldType::Text,
    Cardinality::Single,
    FieldOptions::new(true, true, false),
)
.with_analyzer("standard_folded")
.with_postings_detail(PostingsDetail::Docs);

// Membership plus a true term frequency.
let body = FieldDefinition::new(
    "body",
    FieldType::Text,
    Cardinality::Single,
    FieldOptions::new(true, true, false),
)
.with_analyzer("standard_folded")
.with_postings_detail(PostingsDetail::DocsAndFreqs);
```

`Positions` remains the default, so an unmodified schema keeps its historical
behaviour and byte encoding. A request that needs something the field does not
retain (a scored `Docs` term, a phrase on a non-positional field) fails with a
typed `InvalidQueryReason::UnsupportedPostingsDetail` before any segment is
read, rather than fabricating a frequency or a position. The declared detail is
immutable for an existing index: changing it on reopen is the existing typed
`SchemaMismatch`, and migrating means reindexing into a new index. Reduced-detail
segments require the `0x0011` required feature, so an older binary rejects them
instead of misreading them.

## Architecture goals

- Lucene-inspired inverted indexing: immutable segments, term dictionaries, postings, positions, BM25, Boolean/phrase/prefix/glob/regex queries, merges, and generation-based commits.
- **Configurable per-field text analysis:** character filters, Unicode/keyword tokenization, normalization, stop words, stemming, n-grams, and multi-fields; first-class `*`/`?` glob and regular-language regex queries through shared automaton/FST term-dictionary intersection with explicit query budgets (no PCRE backreferences or lookarounds).
- **Planned native graph indexing and traversal:** a snapshot-consistent property graph with typed vertices and edges, immutable adjacency, bounded graph traversals and algorithms, and unified graph/search queries. Design only; not yet implemented or scheduled. See the [graph architecture register](docs/graph/README.md) and [graph roadmap](docs/graph/ROADMAP.md).
- **Planned native ontology indexing and inference:** typed classes and relationships, hierarchy traversal, declarative inference and ontology-aware query predicates, integrated with snapshot-consistent search. Deferred beyond v0.1; see [ontology specification register](docs/ontology/README.md) and [roadmap](docs/ROADMAP.md).
- **Future vector and hybrid retrieval:** fixed-dimension dense embedding fields, cosine/dot/Euclidean exact KNN, later segment-local HNSW, metadata-filtered ANN, and BM25/vector rank fusion (RRF). Embeddings are client-supplied; vector segments share the existing ObjectStore-first persistence model. These features are deferred until after v0.2.
- A core engine usable without etcd, network services, shard identifiers, or cluster infrastructure.
- Provider-independent **ObjectStore** as the authoritative durable home of committed segments and manifests; disposable local caches/workspaces; Tokio for asynchronous remote I/O, synchronous hot scoring loops.
- A logical shard is an independent core index under an index-specific `shards/<shard-id>/` object prefix. Shard identities do not depend on compute-node identities.
- **Coordinator**: placement/control plane only, multiple instances, leader election and fencing through etcd.
- **Query Aggregator**: caches placement updates from Coordinator, fans out directly to search nodes, and merges distributed top-K results.
- **Search Nodes**: host assigned shard readers and disposable caches.
- Reader rebalancing changes placement; new nodes bootstrap directly from ObjectStore. No peer-to-peer shard data migration.
- A committed shard manifest is published only after its referenced objects are durable and verified. Writer failover needs fencing; cross-shard snapshot consistency requires explicit coordination.
- **Performance portability:** conventional filesystem I/O and `mmap` for local immutable segments, with optional benchmark-driven Linux `io_uring` acceleration. Full kernel-bypass technologies (SPDK for NVMe and DPDK for networking) remain experimental and require separate backend designs; neither is a prerequisite.

This section describes architectural goals; some foundations are implemented, while distributed services, graph/ontology execution and vector retrieval remain unimplemented. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/ROADMAP.md](docs/ROADMAP.md).

### Time-oriented search in v0.1 (implemented foundation; further capabilities planned)

The standalone core implements typed timestamp fields, bounded time-range predicates, segment pruning, snapshot-bound pagination and typed aggregations. **Still planned:** richer first-class time-series layouts, fixed-duration time buckets and optimizations beyond the existing typed/temporal implementation. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/ROADMAP.md](docs/ROADMAP.md).

### Native JSON and geospatial search in v0.1 (implemented foundation)

Implemented functionality includes native JSON ingestion and indexed paths, equality/existence/range/membership filtering, indexed JSON-path sorting, and WGS84 GeoPoint indexing with bounding-box, radius, point-in-polygon and distance ordering. These compose with other query predicates. JSON array structure is preserved in stored source; future correlated nested-array execution, recursive JSONPath, transformations and richer geometries remain **planned**, not implemented. PR 14 still requires acceptance closeout. See [docs/ROADMAP_V01.md](docs/ROADMAP_V01.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

### General-purpose search primitives (implemented foundation)

Quervant's standalone core supports mutable application documents and append-oriented events: stable document keys, insert/upsert/delete and batch mutation operations, refresh/durable commit, PIT snapshots, typed values, stored projections, pagination and bounded composable lexical/JSON/temporal/geospatial queries. Merge/compaction and retention support exist; acceptance of the complete PR 14 surface is still pending. **Not implemented:** WAND/block-max WAND, facets, highlighting and autocomplete. Bounded fuzzy term matching **is implemented** (PR 8). See [docs/ROADMAP_V01.md](docs/ROADMAP_V01.md) and [docs/TESTING.md](docs/TESTING.md).

For the planned v0.1 implementation PR sequence and acceptance gates, see [docs/ROADMAP_V01.md](docs/ROADMAP_V01.md).

### Network and aggregation search primitives (implemented foundation)

The core implements typed IPv4/IPv6 exact/range/CIDR predicates, existence and null/missing semantics, set-membership filtering, bounded group-by aggregation, exact distinct counts and top-K frequent values. These compose with the unified search engine, subject to the outstanding PR 14 acceptance gates. **Still planned:** sliding-window/event-sequence correlation, cross-index joins and continuous streaming detection. See [docs/ROADMAP_V01.md](docs/ROADMAP_V01.md).

## Prospective Apache Iceberg integration (design only)

The [Iceberg integration proposal](docs/integrations/iceberg/README.md) describes snapshot-derived indexing, optional Kafka/Redpanda-assisted ingestion, and federated queries via a potential Apache DataFusion adapter. Detailed designs cover [source synchronization and recovery](docs/integrations/iceberg/SYNC.md) and [snapshot-aligned federated querying](docs/integrations/iceberg/FEDERATION.md). **No Iceberg integration or SQL federation is implemented or assigned to v0.1/v0.2; this work must not expand v0.2 distributed join scope.**

## Remote RustFS/S3 mode (opt-in, PR 13)

`quervant-core::remote` provides an opt-in remote-backed single-shard index. The remote ObjectStore is authoritative and holds the existing immutable codecs under one validated prefix; a private local workspace and the verified `SegmentCache` are disposable. The default build stays local-only and never compiles the S3 SDK or an async runtime. Remote durability is only acknowledged after a provider-enforced compare-and-swap of `index/CURRENT`.

The production adapter lives in `quervant-objectstore` behind the `s3` feature:

```toml
quervant-core = { path = "crates/quervant-core", features = ["s3"] }
```

**Safety rules for remote mode:**

- Capabilities are advertised only for an endpoint qualified by a real concurrent probe. An unqualified `S3ObjectStore` advertises no capabilities and fails closed; never assume atomic create-if-absent or conditional replace for an arbitrary S3-compatible service.
- Credentials are never logged, and integration tests target an explicit local RustFS endpoint. Do not point the test suite at public AWS by accident.
- `If-Match` performs a HEAD-capture-ETag, bounded GET + SHA-256 verify, then conditional PUT. An ETag is never treated as a content digest.

To run the real RustFS acceptance tests against a pinned local RustFS container:

```sh
QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:9000 \
QUERVANT_RUSTFS_REGION=us-east-1 \
QUERVANT_RUSTFS_BUCKET=quervant-pr13 \
QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
cargo test -p quervant-objectstore --features s3 --test pr13_s3_rustfs -- --ignored --test-threads=1

QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:9000 \
QUERVANT_RUSTFS_BUCKET=quervant-pr13-core \
QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
cargo test -p quervant-core --all-features --test pr13_remote -- --ignored --test-threads=1
```

See [docs/pr-artifacts/pr-13/](docs/pr-artifacts/pr-13/) for provider qualification, validation and adversarial evidence.

## Native graph architecture (design only)

Quervant's [QGS-001–QGS-008 graph design register](docs/graph/README.md) specifies a future native property graph with immutable adjacency, bounded traversal/algorithms, combined graph/search queries, distributed extensions and optional ontology integration. **Architecture approved conceptually; functionality not implemented or scheduled.** See the [graph roadmap and safety gates](docs/graph/ROADMAP.md).

## Native ontology architecture (design only)

Quervant's [QOS ontology design register](docs/ontology/README.md) describes a future native ontology layer for typed classes and relationships, asserted facts, declarative inference, hierarchy reasoning and ontology-aware search. Approved conceptual foundations are documented in QOS-001–QOS-004; explanation/provenance, agent-oriented querying, capability reasoning and graph–ontology integration remain proposals. **Design only; functionality is not implemented or assigned to a release.** See the [ontology specifications](docs/ontology/README.md) and [cross-release roadmap](docs/ROADMAP.md).


## Development

Install and use the pinned Rust 1.98.1 toolchain (there is no separate minimum-release
policy), then from the repository root:

```sh
rustc --version   # must be 1.98.1
cargo --version   # must be 1.98.1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo doc --workspace --no-deps
```

`rust-toolchain.toml` selects the compiler; `./install.sh` installs exactly that
release plus its components. See [docs/RUST_TOOLCHAIN.md](docs/RUST_TOOLCHAIN.md).

For Distributed development, use `bash tests/distributed/run.sh` to run ordinary Rust tests and the real authenticated etcd suites. To run just the real suites use `bash tests/etcd/run.sh`. Test definitions and fixtures are Rust code; standard Cargo test results are the acceptance mechanism. See [testing policy](docs/TESTING.md).

The foundation requires no async runtime or remote service for local mode; content digests use the audited RustCrypto `sha2` crate rather than project-authored cryptography. The opt-in remote S3/RustFS adapter and its real-backend acceptance tests are described above.

## Maintenance

Pinned developer tools are declared under `[workspace.metadata.bin]` in the root `Cargo.toml` and managed by [`cargo-run-bin`](https://crates.io/crates/cargo-run-bin). After cloning on a new machine, run `cargo bin --sync-aliases` once to install the pinned tools and set up the `cargo sweep` alias in `.cargo/config.toml`.

To reclaim disk space, `cargo sweep --time 30` removes build files that have not been used in the last 30 days. Add `--dry-run` to preview what would be removed without deleting anything.

## Licensing

The reusable crates are licensed under **Apache License 2.0**. The distributed crate is licensed under **Elastic License 2.0 (ELv2)**, a source-available license that restricts offering the licensed software as a managed service. ELv2 is **not** an OSI-approved open-source license. See [LICENSING.md](LICENSING.md) and each crate's Cargo manifest. Licensing boundaries must remain explicit when adding shared code.

## Contributions

Please read [AGENTS.md](AGENTS.md) for repository engineering conventions. Contributions and licensing questions may be discussed through GitHub issues. No contributor licensing agreement or commercial relicensing policy has yet been adopted.
