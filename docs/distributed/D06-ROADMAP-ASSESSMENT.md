# D06 roadmap complexity assessment and execution decomposition

**Decision accompanying D06-ARCH.** Baseline: D05-I merge `ba843b9cf875290e047453a5a0dd11023a161127`, 2026-12-17. Refer to [D05 closeout](D05-CLOSEOUT.md), [D06 design](D06-INGESTION-ARCHITECTURE.md) and [execution roadmap](D06-INGESTION-ROADMAP.md). This is planning, not implementation or runtime qualification.

## Assessment

D06 is considerably more than an RPC wrapper around the merged private writer. Core already provides ordered atomic batch planning, complete typed values and committed replay; D02 provides fixed routing; D03–D05 provide actual identity, fenced writers, independently activated readers and qualified real fixtures. Reuse them rather than redesign. The new risks arise at boundaries: globally content-bound identity without a global registry, preservation of Core response across publication/recovery, cancellation after admission, truthful partial results, secure role/placement revalidation, independently proven reader visibility and lossless public protocol translation. These risks cannot be assessed by happy-path two-shard tests alone.

The former B2 proposal explicitly leaves global query resolution and durable selection-plan replay unresolved. The D06 roadmap therefore includes explicit keys only (including Keys Delete); Query/QueryUpsert are unsupported on the distributed surface, even single-shard. The request token is content-bound, not an opaque UUID; same full token with changed payload on disjoint shards fails at preflight without any additional global metadata write. A whole-request atomicity demand on multiple shards fails before dispatch. These choices remove global transaction, journal, and predicate design from D06 while preserving shard-local replay and staged order. Public native gRPC and HTTPS use the same service per DS-001; complete deployment/provisioning remains later D13.

## Risk-based split

| Item | Complexity / risk | Contract introduced | Real boundary owned |
|---|---|---|---|
| D06-A | M / high compatibility risk | Stable Core fingerprint and durable replay proof, no format change | D04 combined real writer reopen |
| D06-B | M / high semantic risk | Versioned content binding, exact partition, shape and budgets | Pure (no dispatch) |
| D06-C | H / very high safety risk | Actual Core outcome survives exact fenced publication and ambiguity | Combined etcd + RustFS |
| D06-D | H / high concurrency risk | Bounded owned job and early volatile acknowledgment | Combined etcd + RustFS |
| D06-E | M / high authorization risk | Read-only metadata/placement selection, not a grant | Authenticated etcd |
| D06-F | M / high compatibility risk | Lossless explicit wire and error representation | Pure codecs |
| D06-F2 | H / high admission risk | Publicly inaccessible, role-scoped internal shard execution | Actual mTLS and combined services |
| D06-G | H / high partiality risk | Shared stateless fan-out/aggregation and bounded recovery | Multi-shard combined services |
| D06-H | H / high truthfulness risk | Independent reader proof, monotone lineage and lag | Combined services and actual readers |
| D06-I | M / high security risk | Native gRPC public adapter, shared authz | Real TLS/process + combined services |
| D06-J | M / high fidelity risk | Strict tagged JSON parity and HTTPS adapter | Real TLS/process + combined services |
| D06-K | H / high integration risk | Host configuration, lifecycle and process-owned cleanup | Actual production binaries and both real runners |
| D06-L | H / high qualification risk | Complete composed failure matrix, independent native oracles | Actual production binaries and both real runners |

M = moderate, independently reviewable contract; H = high complexity or safety sensitivity, not permission for unrestricted implementation. A and B isolate two different fingerprint/partition concerns; C and D separate durable evidence from task ownership and early acknowledgment. E and F can be designed independently after B, but the selected roadmap is ordered and automatically merges one completed unit at a time. F2 closes the actual node transport before G can forward a request. H is deliberately separate from durability: ready labels and locally committed data cannot justify SEARCHABLE. I and J separately qualify each presentation protocol before K binds production hosts. L adds no runtime behavior.

Dependency graph (all D01–D05 merged externally):

```text
A -> B -> C -> D ----+
     |               |
     +-> E ----------+-> F2 -> G -> H -> I -> J -> K -> L
     +-> F ----------+
```

Every PR owns its introduced behavior, targeted real tests where applicable, independent review and standard hosted rust aggregate. Do not defer a real-boundary failure to L. A–B and F establish reusable contracts with no independently advertised mutation feature. C–F2 remain private/internal. G–J enable shared application and presentation contracts, with production host opt-in delivered in K. L qualifies the composed system.

## Verification assignment

Rust 1.98.1 only. Use repository QA policy and detailed plan authoring guide. Mandatory roadmap commands are executable on the reference host with its normal fixture dependencies; use repository-owned pinned etcd/RustFS setup and native Rust assertions, not separate Codegrinder fixture declarations or evidence artifacts. A has explicit Core and Distributed lint, coverage and docs checks because it adds a Core API and its real Distributed acceptance consumer. Other units explicitly gate Distributed and must add any other actually affected crate's applicable feature-regime and coverage checks in the detailed PLAN. Existing ordinary all-target/all-feature coverage execution replaces equivalent repeat testing, not real-service runs. Real runner additions are selected by the existing hosted jobs at introduction, and QA tests exercise routing/registration. Keep required rust context fail-closed; source/runner changes select FULL except only a proven closed policy exception. Never weaken current coverage thresholds (85% per changed production crate locally, 85% workspace and Distributed hosted). The root grind.toml change in D06-ARCH itself is not on the DOCS allowlist; standard classifier may select FULL even though D06-ARCH intentionally contains no runtime code. Do not bypass that CI.

Native acceptance includes the exact observable effects and negative controls in each roadmap unit. Use fixture root privilege only for setup/independent oracles/owned cleanup; service receives scoped credentials. Real provider unavailability is an explicit blocker. Runtime mutation replay metadata is existing Core product state, not a test receipt/qualification ledger.

## Completion and effort

D06 has thirteen independently mergeable implementation units; no artificial PR-size numeric threshold. Estimate approximately 5–9 full-time operator working days with coding agents and normal CI, plus 2–4 days of contingency for ambiguous publication, process fixtures or transport-review defects. This is an engineering planning range, not a throughput promise (D05's elapsed implementation is not necessarily comparable). Reassess after D06-D and F2, especially if a safety invariant or underlying provider behavior is disproven. The plan author must split further rather than enlarge a PR beyond a reviewable contract; roadmap changes remain operator-owned.

D06 closes only after D06-L and all predecessors merge with required checks, then the maintainer records closeout and selects the next roadmap. No query-targeted distributed mutation, cross-shard atomicity, journal, destructive GC, distributed query, deployment automation or v0.2 release qualification is implied.
