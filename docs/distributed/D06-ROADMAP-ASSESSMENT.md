# D06 roadmap complexity assessment and execution decomposition

**Decision accompanying D06-ARCH.** Baseline: D05-I merge `ba843b9cf875290e047453a5a0dd11023a161127`, 2026-12-17. Refer to [D05 closeout](D05-CLOSEOUT.md), [D06 design](D06-INGESTION-ARCHITECTURE.md) and [execution roadmap](D06-INGESTION-ROADMAP.md). This is planning, not implementation or runtime qualification.

## Assessment

D06 is considerably more than an RPC wrapper around the merged private writer. Core already provides ordered atomic batch planning, complete typed values and committed replay; D02 provides fixed routing; D03–D05 provide actual identity, fenced writers, independently activated readers and qualified real fixtures. Reuse them rather than redesign. The new risks arise at boundaries: globally content-bound identity without a global registry, preservation of Core response across publication/recovery, cancellation after admission, truthful partial results, secure role/placement revalidation, independently proven reader visibility and lossless public protocol translation. These risks cannot be assessed by happy-path two-shard tests alone.

The former B2 proposal explicitly leaves global query resolution and durable selection-plan replay unresolved. The D06 roadmap therefore includes explicit keys only (including Keys Delete); Query/QueryUpsert are unsupported on the distributed surface, even single-shard. The request token is content-bound, not an opaque UUID; same full token with changed payload on disjoint shards fails at preflight without any additional global metadata write. A whole-request atomicity demand on multiple shards fails before dispatch. These choices remove global transaction, journal, and predicate design from D06 while preserving shard-local replay and staged order. Public native gRPC and HTTPS use the same service per DS-001; complete deployment/provisioning remains later D13.

## Review findings for d06-v3

The first draft allowed at most 64 participating shards and assumed that one production Coordinator could already publish for multiple shards. [D05 host configuration](../../crates/quervant-distributed/src/host/config.rs) binds one shard, and [PublicationService](../../crates/quervant-distributed/src/service/application.rs) compares each request against that singleton. D05-I setup can prepare owners through trusted fixture calls. A running multi-shard endpoint needs separate implementation and qualification before routing depends on it.

- **[D06-PRE-A0](D06-PRE-CONTROL-PLANE-ROADMAP.md)** owns shared test resource safety before ingestion begins. Reuse its 20 GB combined fixture ceiling and peak monitoring. The [provider runner](../../tests/rustfs/run-d04.sh) currently attempts owned compose cleanup on exit and can ignore teardown failure. Cover the failure path and protect unrelated resources.
- **A–C** preserve validation order and committed replay. Core validates supplied documents and patch structure before lookup. Its local commit can advance before external confirmation. The [D05 writer](../../crates/quervant-distributed/src/local/writer.rs) flags a confirmed workspace for rollover on the next change. Test the immediate duplicate and the next genuine mutation separately.
- **E2** defines scope checks on the existing trusted service. **E3** exercises the configured production host, grant instructions and single authenticated endpoint. F2 requires both through its dependency on E3.
- **B, F, G and H** distinguish raw wire validation from validation after decoding, require exact result mapping, and bound live work while processing all request groups. **K and L** verify the production path from public ingress to real authoritative generations and reader visibility.

### What scales in the tests

The number of logical shards comes from the admitted topology. There is no separate two-shard or 64-shard product ceiling. The current catalog limit is 1,024 shards per index. The legacy D03 layout allows 128 managed shards across the cluster. [D06-PRE](D06-PRE-CONTROL-PLANE-ARCHITECTURE.md) replaces the aggregate ceiling in v2 with resource-driven placement while preserving D02 routing.

For perspective, [D05 admission](D05-SEARCH-NODE-ARCHITECTURE.md) charges at least 1.5 GiB memory and 2 GiB workspace per writer, plus 1 GiB memory and 1.5 GiB workspace per reader. With one of each per shard, two fully populated clusters would have the following **logical minimum reservations** before replacement overlap or extra replicas. Actual process memory, provider storage and filesystem usage depend on data and deployment.

| Shards per cluster | Total shard pairs | Memory reservation | Workspace reservation |
|---|---|---|---|
| 64 | 128 | 320 GiB | 448 GiB |
| 128 | 256 | 640 GiB | 896 GiB |

Neither layout is part of ordinary qualification. Run high-count cases with compact routing metadata and scripted replies only. For 128 and 129 targets, one short key and one result per target exercise index partitioning and the production scheduler across multiple windows. Assert the request's actual charged data stays within the §8 budget and count overlapping work. Do not instantiate one engine, worker, full-size buffer or service per logical shard. Use the real one-cluster, one- or two-shard fixture serially for actual publication, conflict, failover, recovery and visibility. See [D06 architecture §9](D06-INGESTION-ARCHITECTURE.md) for the test split and cleanup obligations.

## Risk-based split

| Item | Complexity / risk | Contract introduced | Real boundary owned |
|---|---|---|---|
| D06-A | M / high compatibility risk | Shared explicit validation, stable fingerprint and durable replay proof | D04 combined real writer reopen |
| D06-B | M / high semantic risk | Versioned content binding, exact partition, shape and budgets | Pure (no dispatch) |
| D06-C | H / very high safety risk | Actual Core outcome survives exact fenced publication and ambiguity | Combined etcd + RustFS |
| D06-D | H / high concurrency risk | Bounded owned job and early volatile acknowledgment | Combined etcd + RustFS |
| D06-E | M / high authorization risk | Read-only metadata/placement selection, not a grant | Authenticated etcd |
| D06-E2 | H / authority isolation risk | Validate every selected shard within explicitly enabled index topologies | Scoped service, real etcd and RustFS |
| D06-E3 | H / host integration risk | Versioned production Coordinator configuration, grant and activation instructions | One running Coordinator, two real shards |
| D06-F | M / high compatibility risk | Lossless explicit wire and error representation | Pure codecs |
| D06-F2 | H / high admission risk | Publicly inaccessible, role-scoped internal shard execution | Actual mTLS and combined services |
| D06-G | H / high partiality risk | Shared stateless fan-out/aggregation and bounded recovery | Multi-shard combined services |
| D06-H | H / high truthfulness risk | Independent reader proof, monotone lineage and lag | Combined services and actual readers |
| D06-I | M / high security risk | Native gRPC public adapter, shared authz | Real TLS/process + combined services |
| D06-J | M / high fidelity risk | Strict tagged JSON parity and HTTPS adapter | Real TLS/process + combined services |
| D06-K | H / high integration risk | Host configuration, lifecycle and process-owned cleanup | Actual production binaries and both real runners |
| D06-L | H / high qualification risk | Complete composed failure matrix, independent native oracles | Actual production binaries and both real runners |

M = moderate, independently reviewable contract; H = high complexity or safety sensitivity, not permission for unrestricted implementation. A and B isolate two different fingerprint/partition concerns; C and D separate durable evidence from task ownership and early acknowledgment. E and F can be designed independently after B, but the ingestion roadmap is ordered and automatically merges one completed unit at a time. F2 closes the actual node transport before G can forward a request. H is deliberately separate from durability: ready labels and locally committed data cannot justify SEARCHABLE. I and J separately qualify each presentation protocol before K binds production hosts. L adds no runtime behavior.

Dependency graph after D06-PRE closeout and operator selection

```text
A -> B -> C -> D ---------+
     |                    |
     +-> E -> E2 -> E3 ---+-> F2 -> G -> H -> I -> J -> K -> L
     +-> F ---------------+
```

Every PR owns its introduced behavior, targeted real tests where applicable, independent review and standard hosted rust aggregate. Do not defer a real-boundary failure to L. A–B and F establish reusable contracts with no independently advertised mutation feature. E3 enables opt-in multi-shard Authority service configuration. C–F2 add no public mutation endpoint. G–J enable shared application and presentation contracts, with production host opt-in delivered in K. L qualifies the composed system.

## Verification assignment

Rust 1.98.1 only. Use repository QA policy and detailed plan authoring guide. Mandatory roadmap commands are executable on the reference host with its normal fixture dependencies; use repository-owned pinned etcd/RustFS setup and native Rust assertions, not separate Codegrinder fixture declarations or evidence artifacts. A includes default-feature Core lint and tests, all-feature Core lint and coverage, Distributed lint and coverage, documentation for both packages, and the combined real runner. The default Core build has a different feature graph from the all-feature build. Other units explicitly gate Distributed and must add any other actually affected crate's applicable feature-regime and coverage checks in the detailed PLAN. Existing ordinary all-target/all-feature coverage execution replaces equivalent repeat testing, not real-service runs. Real runner additions are selected by the existing hosted jobs at introduction, and QA tests exercise routing/registration. Keep the required rust context fail-closed. The [current classifier](../../tests/qa/classify.py) disables the old RPC-only shortcut. Never weaken current coverage thresholds (85% per changed production crate locally, 85% workspace and Distributed hosted). The root grind.toml change in D06-ARCH itself is not on the DOCS allowlist; the standard classifier selects FULL even though D06-ARCH intentionally contains no runtime code. Do not bypass that CI.

Native acceptance includes the exact observable effects and negative controls in each roadmap unit. Use fixture root privilege only for setup/independent oracles/owned cleanup; service receives scoped credentials. Real provider unavailability is an explicit blocker. Runtime mutation replay metadata is existing Core product state, not a test receipt/qualification ledger.

## Completion and reassessment

D06 has fifteen pending implementation units beginning with D06-A. The shared fixture item moved to D06-PRE. Reassess after D06-D and E3 using actual PR turnaround, fixture cost and failure history. The earlier estimate covered thirteen items and is superseded. Any further split requires a maintainer-owned roadmap amendment that preserves all affected gates.

D06 closes only after D06-L and all predecessors merge with required checks, then the maintainer records closeout and selects the next roadmap. No query-targeted distributed mutation, cross-shard atomicity, journal, destructive GC, distributed query, deployment automation or v0.2 release qualification is implied.
