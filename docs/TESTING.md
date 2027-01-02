# Testing Philosophy and Engineering Policy

This document is the authoritative Quervant testing policy for human contributors, reviewers, and coding agents. Read it alongside [ARCHITECTURE.md](ARCHITECTURE.md), [BENCHMARKING.md](BENCHMARKING.md), [ROADMAP.md](ROADMAP.md), and [../AGENTS.md](../AGENTS.md).

## Guiding principle

**Test real search-engine behavior with real implementations whenever practical. Fake external or nondeterministic boundaries, not the search algorithms or the architecture under test. Mock interactions only when the interaction itself is the behavior under test.**

The purpose of tests is to establish correct indexing, query semantics, immutable snapshot visibility, durability, recovery, and operational behavior—not merely to confirm that methods were invoked. A passing mock expectation cannot prove segment integrity, BM25 correctness, filesystem durability, or RustFS compatibility.

## Executable tests are the specification

Tests are defined in Rust wherever practical, using the standard Cargo test runner. Existing Python tests may remain where they exercise Python tooling. Prefer small reusable fixtures, independent expected results and behavior-oriented test modules. Independent parameterized cases should be individually discoverable; a stateful integration scenario may assert a coherent sequence in one test. Thin Bash scripts may prepare infrastructure, invoke suites and clean up; they must propagate failures.

**Acceptance is the successful execution of all applicable test suites.** The test code and assertions are authoritative; normal Cargo and CI results are sufficient execution evidence. No separate acceptance manifests, manually maintained test inventories, qualification ledgers, case PASS markers, log-parsing acceptance validators, command receipts, source/log SHA certification, or evidence-only commits. Historical plans and qualification records are archival, not instructions for new testing. Independent review checks that the test code covers the required behavior; do not weaken or remove existing assertions to obtain a pass.

This rule does not change product integrity checks, cryptographic test vectors, pinned dependency/download verification, ordinary version control or standard CI routing. Existing coverage and static-analysis gates remain engineering requirements. A required real-service test must fail rather than silently skip when its prerequisites are unavailable.

## Testing techniques and intended use

| Technique | Primary purpose | Quervant examples |
|---|---|---|
| **Real implementations** | Verify actual behavior and integration | Segment codecs, analyzers, FSTs, postings, BM25, filesystem operations |
| **Fakes** | Exercise real logic under deterministic conditions | `MemoryDirectory`, `FakeObjectStore`, controlled failures |
| **Mocks** | Verify interactions and protocol contracts | Expected ObjectStore calls, retries, cancellation |
| **Fault injection** | Verify failure handling and recovery | Partial writes, corrupted downloads, timeouts, commit interruptions |
| **Real-service integration** | Verify compatibility with external systems | RustFS S3 API, filesystem restart, eventually etcd |

A fake is a working, stateful test implementation of a boundary. A mock is an expectation-driven substitute used to assert calls or arguments. A stub returns canned values without necessarily maintaining state. A fault-injection wrapper can surround a real implementation or fake and fail at specified operations. Do not conflate these mechanisms in PR plans or test reports.

## Mocking standard: `mockall`

- Use **`mockall`** as Quervant's standard Rust mocking crate, as a **dev-dependency** in crates that need interaction tests. Pin the version through the workspace lockfile and verify the current compatible release before adding it. An illustrative dependency declaration is `mockall = "0.15"`; this document does not claim that dependency is already installed.
- Use mocks for narrow, coarse-grained trait-boundary interactions: expected method calls, argument predicates, call counts, retries, and cancellation-related protocol behavior.
- Do **not** mock analyzers, token streams, FST transitions, postings traversal, BM25 scoring, segment codecs, or the query executor in tests intended to establish their correctness.
- Do **not** introduce dynamic dispatch or mock-oriented abstractions into performance-critical production loops merely to make tests easier. Use static/generic dispatch where appropriate.
- Do not add a trait solely to accommodate `mockall` without an architectural justification; test through existing public contracts first.
- A mock-based unit test never substitutes for a required real-boundary integration test.

## Preferred fakes and reusable test support

Prefer a **stateful deterministic `FakeObjectStore`** implementing the same verified provider-neutral contract as the production ObjectStore adapter. It should model object identity, bytes, writes, reads, deletes, and contractually supported conditional operations—not invent consistency or CAS semantics unavailable to the production adapter.

Use `MemoryDirectory` for fast deterministic directory-contract tests; it may also be a supported in-memory backend, rather than a test-only fake. Reuse existing implementations if present. Do not introduce duplicate `Directory`/`ObjectStore` abstractions.

A proposed (not yet implemented) shared layout, justified when several crates need common fixtures:

```text
quervant-test-support/
├── storage/
│   ├── memory_directory.rs
│   ├── fake_object_store.rs
│   └── fault_injection.rs
├── fixtures/
│   ├── documents.rs
│   └── indexes.rs
└── assertions/
    ├── search_results.rs
    └── index_integrity.rs
```

Keep test-only fakes, helpers, and `mockall` out of release runtime dependencies. Production-quality `MemoryDirectory` is an intentional exception when part of the supported Directory API.

## Domain-oriented normalization and fuzzy-search acceptance (v0.1, PR 4 / PR 8)

Domain functionality is optional and schema-configurable. The following are **feature acceptance** requirements once their owning PR is implemented; this documentation-only change does not claim that the tests or features exist today.

| ID | Owner | Scenario | Required assertion |
|---|---|---|---|
| DN01 | PR 4 | ASCII case, root dot and canonical DNS identity | Documented equivalent spellings yield the same canonical key; original value retained. |
| DN02 | PR 4 | IDNA Unicode/ASCII forms and malformed inputs | Explicit versioned IDNA profile; valid equivalents agree and invalid labels/lengths fail with typed errors. |
| DN03 | PR 4 | Reversed-label representation | Deterministic label boundaries and queryable derived key; exact identity unchanged. |
| DN04 | PR 4 | PSL multi-label and private suffixes | Registered-domain extraction follows a documented private-suffix policy and pinned dataset version. |
| DN05 | PR 4 | UTS #39 mixed-script confusables | Versioned skeletons are deterministic; collisions do not imply identical domains. |
| DN06 | PR 4 | Analyzer configuration/version change | Index/query versions agree or explicitly reject/reindex; no silent reinterpretation. |
| DN07 | PR 4 | Optional feature disabled | Ordinary keyword/text fields remain unchanged; no domain-only behavior leaks. |
| DF01 | PR 8 | Exact, substitution, insertion, deletion, transposition | Bounded fuzzy term results match an independent reference evaluator; domain-aware behavior is explicit. |
| DF02 | PR 8 | Registered-domain vs subdomain label variation | Domain-aware matching preserves label boundaries and exact identity separately from similarity. |
| DF03 | PR 8 | Adversarial dictionary/pattern and budget boundaries | Bounded edit distance, expansion, memory, timeout and cancellation; explicit error instead of truncation. |
| DF04 | PR 8 | Unicode/IDNA and skeleton interplay | No accidental equality coercion; stable versioned query/index normalization. |
| DF05 | PR 8 | Real indexed terms, local reopen and applicable RustFS path | Same logical matches and deterministic ordering across storage/reopen; fake-only tests do not satisfy integration acceptance. |

- PR 4/PR 8 must include targeted unit tests, negative cases and real production-path integration tests as applicable; use the repository's workspace-wide 85% coverage gate. Dataset versions, fixture provenance and test commands must be recorded. Advanced weighted similarity and application-specific impersonation scoring are outside v0.1.
- PR 3 storage tests introduce no external test dependencies: a minimal `std`-only executor drives the asynchronous cache/object-store futures, real-filesystem tests use isolated temporary directories plus a spawned subprocess for the restart case, and the RustFS harness foundation in [`tests/rustfs/`](../tests/rustfs/README.md) reports an explicit **SKIP** until the production S3 adapter lands in PR 13. A SKIP is not a pass, and a fake-object-store test is not RustFS conformance.
- PR 3 uses RustCrypto `sha2` for SHA-256 (no custom cryptography; see the `AGENTS.md` policy) and the `futures` crate as a **dev-only** single-thread executor for deterministic cache-synchronization tests; `quervant-core` requires no runtime and never uses Tokio. Cache coordination is waker-based and executor-neutral, so tests park and wake on a `LocalPool` without sleeping. Real-filesystem tests use isolated temporary directories plus a spawned subprocess for the restart case, and the RustFS harness foundation in [`tests/rustfs/`](../tests/rustfs/README.md) reports an explicit **SKIP** until the production S3 adapter lands in PR 13. A SKIP is not a pass, and a fake-object-store test is not RustFS conformance. Cache preparation offloads blocking filesystem work to a bounded worker pool; the A3-IO suite stalls those workers with explicit gates and proves on a single-threaded `LocalPool` that the executor keeps progressing, that queued/running cancellation and shutdown reconcile accounting, and that real `FsDirectory` materialization/eviction/reload still works. The A4 suite proves the offloaded SHA-256 verification and the physical-space ledger: failed-delete retention and bounded retry, temp/destination overlap measured on the real filesystem, restart reconciliation charging orphans without trusting them, scan-failure refusal, unrelated-file/symlink safety and bound preservation under concurrency. The A5 suite proves crash-temporary recovery and fail-closed write reconciliation: exact `.trawler-tmp-*` recognition and cleanup, partial-temp charging, delete-failure retention with bounded retry, indeterminate-probe charge retention, post-rename failure charging without publication, cancellation during a real write, and recovery after repairs.

- PR 6 (`quervant-core::index`) adds the local single-writer lifecycle and is tested by three suites: `tests/pr06_lifecycle_unit.rs` (U01–U17), `tests/pr06_local_integration.rs` (I01–I12, including real-`FsDirectory` separate-process restart entry points), and `tests/pr06_faults.rs` (F01–F16). Failure boundaries are injected by wrapping the **real** `Directory`/`WriteHandle` methods; segment codecs, the analyzer and the manifest are never mocked. A process-restart test proves process-crash recovery, not power-loss durability; power-loss durability rests on the verified `FsDirectory::atomic_write` fsync/rename/parent-sync contract. The RustFS harness still reports SKIP and is not PR 6 evidence.
- PR 6 Amendment 01 adds `tests/pr06_amendment_01.rs` (T01–T07, T10–T14, T16–T18, T20–T22, T25 and an ignored separate-process child for T02) plus focused in-crate tests for writer-lock release retry (T09), PIT session/ordinal exhaustion (T15), and the aggregate/reader-copy budgets (T08, T19). Writer freshness is exercised through stale handles and across a separate process; the aggregate-snapshot budget is proven with a counting `Directory` that asserts **zero** segment opens before rejection.
- PR 6 Amendment 02 adds `tests/pr06_amendment_02.rs` (C01–C12, C14, C15 and an ignored separate-process child for C07). It proves that `commit` and `Index::open_with_limits` enforce the same aggregate encoded-segment ceiling: exact-at-limit commit/reopen succeeds, one-over is rejected with the exact requested sum, multi-generation accumulation is checked, and a rejected commit performs **zero** segment/manifest creates, `CURRENT` writes or syncs while preserving `CURRENT` bytes, generation, pending/flushed state and writer usability. Both `MemoryDirectory` and real `FsDirectory` paths are exercised, with a separate-process reopen.

## Required test layers

1. **Unit tests:** deterministic algorithm tests, boundary/negative cases, parser and analyzer semantics, postings/FST/BM25 reference results, manifest validation, budget limits, and isolated failure handling.
2. **Contract/conformance tests:** a reusable behavior suite run against every relevant implementation of a shared interface (e.g., `MemoryDirectory`, `FsDirectory`, `MmapDirectory`; fake and real ObjectStore adapters for the contract they both claim). Tests must not assume unsupported remote guarantees.
3. **Integration tests:** actual production components and boundary adapters; local filesystem commit/restart/recovery, RustFS S3 upload/read/manifest publication, segment cache materialization/eviction/reload, and analyzer→writer→commit→reader→query. v0.2 adds real distributed service/etcd integration.
4. **Fault-injection and recovery tests:** deterministic interrupted writes, short reads, corrupted segment bytes, incomplete downloads, cache failures, commit publication failures, crash/restart, concurrent reader snapshots, and bounded retry/cancellation behavior as relevant.
5. **Benchmarks:** follow [BENCHMARKING.md](BENCHMARKING.md). Quervant local-only vs Tantivy vs Lucene requires equivalent semantics and correctness gates; RustFS cold/warm/cache tests are separate. Performance results are not substitutes for correctness tests.

For every implementation PR, require relevant **unit tests AND integration tests**. If the changed behavior is purely internal and has no meaningful new integration boundary, the plan must identify the existing integration suite that exercises it and run that suite; do not create a contrived fake integration test. Documentation-only changes may explicitly mark code-test gates not applicable.

## Canonical production-path examples

```text
Local durability:
real analyzer -> real writer -> real segments -> FsDirectory
    -> durable commit -> process/reopen boundary -> real reader -> verified query

Remote durability:
real segment codec -> real SegmentStore/SegmentCache
    -> production S3 adapter -> RustFS
    -> empty-cache reader bootstrap -> verified query

Unit fault injection:
real segment codec -> real SegmentStore/SegmentCache
    -> deterministic failing Directory/ObjectStore
    -> typed failure + no incomplete visible generation
```

A fake ObjectStore validates core failure handling; only the real RustFS integration validates S3 adapter behavior. A restart test using an in-memory Directory does not validate filesystem durability.

## Mandatory coverage and CI gates

[QA execution policy](QA_EXECUTION_POLICY.md) defines the local/hosted split, conservative classifier, single compiler, required check and full qualification schedule implemented by PRE-D01-QA. It becomes effective for new work when the implementing PR merges with verified hosted CI; this document does not claim that acceptance.

- Rust 1.98.1 only; distinct feature regimes remain. Local >=85% line coverage for each changed production Rust crate; hosted >=85% full production workspace coverage and a separate Distributed >=85% report from the same profiles when Rust validation is selected.
- Coverage replaces an ordinary run only when it executes the same suite, features, configuration and topology. No new coverage exclusions without review.
- Execute relevant unit/integration and adversarial real-boundary tests locally. Hosted broad regression is canonical, not a duplicate local workspace campaign. Do not repeat a broad workspace suite locally merely because hosted CI runs it; rerun only the affected package/regime and the owning-plan real-boundary gates. Full standard CI on schedule/dispatch/release; applicable real-service safety gates remain pre-merge obligations.
- Report ordinary test and coverage results and any failing or unavailable gate. Selected CI jobs must succeed; do not maintain a second execution record.

## Deterministic fault and state cases

| ID | Scenario | Required assertion |
|---|---|---|
| S1 | Segment write interrupted | No partial segment exposed to a reader |
| S2 | Segment bytes corrupted | Integrity verification rejects the segment |
| S3 | Manifest publication fails | Previous committed generation remains visible |
| S4 | Cache evicts unpinned segment | Authoritative remote object remains intact; reload works |
| S5 | Reader holds pinned segment during eviction | Existing reader remains valid |
| S6 | Remote download interrupted | Partial cache entry never becomes readable; retry can recover |
| S7 | Cold reader with empty cache | Bootstrap succeeds from committed RustFS objects |
| S8 | Writer commits while readers are active | Readers see complete old or new generations, never mixed state |
| S9 | Retried operation after uncertain outcome | No conflicting committed generation |
| S10 | Query term expansion exceeds budget | Deterministic bounded rejection |

These are reference cases; individual PR plans select relevant cases and add exact fixtures, operation boundaries, and expected error types. Do not claim an unsupported remote conditional-write guarantee.

PR 6 makes the local instances of S1–S3, S8 and S9 executable: `pr06_faults.rs` F01–F05 cover interrupted segment/manifest writes, F06/F14 cover manifest/`CURRENT` publication failure with the previous generation preserved, F08–F11 cover corrupted/truncated `CURRENT`, manifest and segment bytes, F07/F16 cover the indeterminate post-`CURRENT` outcome (`RecoveryRequired`), and I09 covers concurrent readers during a commit. S4–S7 and any remote case remain deferred to PR 13.

## Temporal retrieval acceptance matrix (v0.1)

The time-series requirement is tested against **real index codecs, writers and readers**, not mock scorers. Use fixed UTC fixtures and reference/oracle results:

| ID | Scenario | Required assertion |
|---|---|---|
| T1 | Half-open ranges, empty windows, precision and UTC normalization | Exact boundary membership and stable typed errors for invalid ranges |
| T2 | Duplicate timestamps, missing primary timestamps, deterministic pagination | No duplicates/omissions across pages, stable tie-break order |
| T3 | Time predicate + exact/Boolean/lexical predicates | Correct intersection and ascending/descending top-K |
| T4 | Late and out-of-order event-time data | All eligible records found independent of ingestion sequence |
| T5 | Fixed-duration buckets, count, sum/min/max/avg | Exact reference results including empty/null/overflow semantics defined by the contract |
| T6 | Timestamp-sorted segment creation, merging, deletion | All postings/stored-field/doc-ID references consistent after remapping |
| T7 | Segment min/max pruning and block skipping where applicable | Pruned segments/blocks not read; boundary-overlapping data not dropped |
| T8 | Local restart and RustFS empty-cache reader | Temporal queries and aggregates correct after reopen; irrelevant remote objects not materialized |
| T9 | Cache eviction, interrupted materialization and recovery | No partial or inconsistent temporal results or exposed partial generation |

Benchmark with controlled timestamp distributions (uniform, clustered, skewed, late arrivals), short versus wide windows, filter selectivity, and cold/warm caches. Report actual bytes downloaded, objects and segments touched, p50/p95/p99 latency, throughput, memory and ingestion/merge overhead. A measurable performance claim requires recorded test evidence; correctness is mandatory irrespective of improvement.

## JSON and geospatial acceptance matrix (v0.1)

Use real writers, segment codecs, readers, typed query operators and independent reference/oracle evaluations. Exercise local and RustFS-backed indexes; mocks do not establish query correctness.

| ID | Scenario | Required assertion |
|---|---|---|
| J1 | Nested JSON ingestion, source round-trip, arrays and explicit null | All types, array order, nesting and null/missing distinction retained per documented preservation contract |
| J2 | Indexed JSONPath subset: equality/range/existence/scalar-array membership | Correct matches; unsupported grammar rejected explicitly, not silently scanned |
| J3 | JSON sorting with missing/null/mixed/multivalued paths | Documented deterministic order, stable cursor pagination and type behavior |
| J4 | Same-element nested-array counterexample | Stored structure distinguishes correlated elements; no false positive from flattened postings; future capability remains representable |
| J5 | Schema limits and type changes | Deterministic bounded handling, no uncontrolled field explosion |
| G1 | GeoPoint/GeoJSON validation | WGS84 lon/lat order, finite/range checks and invalid input handling |
| G2 | Bounding boxes, including antimeridian/polar cases | Exact membership and conservative pruning without false negatives |
| G3 | Radius and distance sort | Reference geodesic results, defined tolerance, stable ties and top-K |
| G4 | Point-in-polygon including edges and holes where supported | Exact verification after candidate generation, documented boundary semantics |
| G5 | Multiple points in nested JSON events | Preserved element association for future correlated time/geo predicates |
| X1 | Compound time + JSON + geo + lexical filters | Correct Boolean intersection, sort, pagination and aggregations where supported |
| X2 | Merge/delete/reopen, remote empty cache and spatial/temporal pruning | Correct remapping, no missed documents and no irrelevant segment materialization when metadata proves exclusion |

Benchmark geo selectivity, time-window width, nested-field cardinality, dynamic-schema overhead, local and cold/warm RustFS reads; report bytes fetched, objects/segments touched, latency, memory, indexing throughput and merge cost. Future recursive JSONPath, correlated nested-array execution and transformations require later feature-specific acceptance suites; v0.1 must verify retained structure and extensible format contracts.

## General-purpose primitive acceptance matrix (v0.1)

| ID | Scenario | Required assertion |
|---|---|---|
| P1 | Insert, duplicate key, update, upsert, delete, delete/reinsert | Deterministic logical key/version and visibility behavior across flush/reopen |
| P2 | Crash between refresh, segment write, manifest publication and acknowledgment | Documented refresh/durability guarantees and atomic recovery without partial committed state |
| P3 | PIT reader across update/delete/merge and retention/GC | Pinned snapshot remains consistent; obsolete objects reclaimed only when safe |
| P4 | Search-after pagination with tied scores, missing/null/multivalued sorts | No skips/duplicates within a snapshot; cursor expiry/rejection deterministic |
| P5 | DocValues-like columns across flush, merge, delete, reopen | Typed values, aggregations, basic projections and remapped doc IDs remain correct |
| P6 | Phrase/position postings and Boolean intersections | Exact positional/Boolean semantics with reference evaluator and adversarial token streams |
| P7 | Block/segment skip pruning and query budgets | No false negatives; bounded expansion, memory, bytes and explicit cancellation/errors |
| P8 | Append-event vs mutable-document profile | Same correctness and durability semantics under differing policy/layout choices |
| P9 | Retention expiry and remote object cleanup | Deterministic policy, safe PIT retention, committed-manifest reachability |
| P10 | Format versions and optional feature capabilities | Golden fixtures, incompatible-codec errors and documented upgrade/reindex behavior |
| P11 | Compound relevance + JSON + time + geo + projection | Stable scoring/filtering/sorting and source/selected-field correctness |
| P12 | Local vs RustFS cold-cache recovery and faults | Equivalent committed results, bounded cache/I/O, no stale/torn reader state |

Require deterministic fault injection around acknowledgment/commit and concurrency, production-path integration tests, >=85% automated line coverage, and benchmark reports for postings intersection, sorting, mutation/merge amplification, cold/warm ObjectStore operations, temporal/spatial pruning and both workload profiles. Compare with Tantivy/Lucene and other relevant baselines only where workload/feature semantics are equivalent; record limitations rather than claiming unmeasured wins.

**PR 7 lexical execution (branch pending review).** The P6/P7 rows are exercised by `quervant-core/tests/pr07_{unit,integration,faults,properties}.rs` plus `search/*` unit tests: U01–U19, I01–I10, F01–F12 and P01–P05 with 200 seeded cases for P01–P03. All run through the real `IndexWriter`→`ReaderSnapshot`→`LexicalSearcher` path over `MemoryDirectory` and `FsDirectory`, with an independent in-test oracle for Boolean/phrase/BM25. See [pr-artifacts/pr-7/correctness-matrix.md](pr-artifacts/pr-7/correctness-matrix.md).

## IP, typed membership and grouped analytics acceptance matrix (v0.1)

| ID | Scenario | Required assertion |
|---|---|---|
| S1 | IPv4/IPv6 exact, ordered range and CIDR membership | Correct family-aware binary matching; no text-prefix or geospatial substitution |
| S2 | CIDR /0, host prefix, invalid length, malformed address and IPv4-mapped IPv6 | Boundary correctness; explicit family/normalization policy; typed invalid-input errors |
| S3 | Multi-valued IP fields and Boolean/JSON/time conjunction | Correct any-value membership and no false matches from unrelated values |
| S4 | EXISTS, MISSING, IS NULL, IN, NOT IN across typed and JSON fields | Approved truth tables including null, absent, empty array, mismatched types and negation |
| S5 | Group by one and multiple typed keys with count/sum/min/max/avg | Exact aggregates on matching live documents, deterministic group order and numeric semantics |
| S6 | Exact distinct count, repeated multivalued values, missing/null keys | Explicit per-document distinct semantics and exact counts |
| S7 | Top-K field-value frequency with ties | Deterministic ranking and stable tie-breaker; correct frequency definitions |
| S8 | High-cardinality group/distinct budget, timeout and cancellation | Typed resource errors, no silent truncation or false exact results |
| S9 | Update/delete/merge/retention with PIT snapshot | Aggregate and network predicate results match the snapshot, before and after reopen |
| S10 | Compound IP + JSON + temporal + lexical filters and aggregation | Correct filtering before aggregation; local/RustFS equivalent results |
| S11 | Columnar codec version/merge remapping for IP and group keys | Exact round-trip, compatibility errors and no key corruption |
| S12 | Reproducible security-log-style benchmarks | Correctness-gated IP/CIDR, group-by, distinct and top-K results; record latency, memory, read amplification and cold/warm remote I/O |

Implement production-path unit and integration evidence in the owning PRs (2, 5, 10, 14 and 15). Tests here are **future acceptance requirements**, not evidence of implementation. Do not treat a fake ObjectStore as equivalent to RustFS integration.

## Evidence, failures, and PR completion

Separate **baseline**, **regression**, and **feature-acceptance** evidence. A test existing, a test executing, and a test passing in the required topology are distinct facts. A mock-based passing unit test does not prove a real RustFS integration scenario. A green regression suite does not prove the new feature.

Classify each mandatory failure as introduced regression, feature defect, verified pre-existing deterministic failure, evidenced nondeterministic/flaky failure, or environment/harness failure. Missing infrastructure is **BLOCKED**, not PASS. Report unresolved failures explicitly; retries cannot erase a failed required stability run.

Before marking an implementation PR DONE, verify every applicable local and hosted gate under [QA execution policy](QA_EXECUTION_POLICY.md), including both coverage floors, relevant unit tests, production-path integration, fault/recovery scenarios and documentation. The detailed plan must name the authoritative commands/topology and acceptance evidence. Do not weaken the policy to make a PR pass.

## Instructions for coding agents

- Inspect fresh `main`, the relevant branch, and existing traits/test fixtures before writing tests.
- Choose real implementations first, then stateful fakes for controlled behavior, then `mockall` only for interaction assertions.
- Reuse contract/conformance suites across implementations rather than duplicating superficially similar tests.
- Keep fixtures small, deterministic, versioned where appropriate, and independent of uncontrolled public services.
- Never introduce mock-oriented production abstractions, duplicate storage interfaces, or synchronous test hooks into search hot loops.
- STOP and request a decision if an integration boundary cannot be exercised, the real adapter violates the assumed contract, or mandatory coverage/QA cannot be met.
- Follow [DETAILED_PR_PLAN_AUTHORING_GUIDE.md](DETAILED_PR_PLAN_AUTHORING_GUIDE.md) for executable PR plans and explicit evidence requirements.


## Future advanced text retrieval acceptance policy

For the separately planned substring, autocomplete, and search-as-you-type implementations, use the [advanced text retrieval contracts](decisions/ADVANCED_TEXT_RETRIEVAL.md). Require independent brute-force normalized substring oracles (including token boundaries, short inputs, and multivalues); ranked prefix-suggestion and cross-segment deduplication oracles; and document-level search-as-you-type fixtures for trailing whitespace, stopwords, Unicode, filters, and deletes. Exercise budget exhaustion, cancellation, malformed inputs, reopen/merge compatibility, and golden-fixture preservation where relevant.

Compare correctness before performance; report ingest cost, index footprint, memory and cold/warm p50/p95/p99 latency versus existing bounded glob/prefix baselines. Future implementation PRs must execute the repository's mandatory Rust QA/coverage gates and real Directory integration topology. This section does not create a new v0.1 acceptance gate for unimplemented features.

## PR 15I-A compact mutation-state tests

`crates/quervant-core/tests/pr15i_a_v3.rs` exercises the real production path:
`MemoryDirectory` and `FsDirectory` create/upsert/delete/commit/reopen with a
separate-process child reopen, legacy V1/V2 hand-crafted generations upgraded by
a real commit, V3 sidecar/manifest feature mismatches, PIT across compaction,
no-op commit/compaction, tight `max_mutation_state_bytes`, replay-heavy restart,
129 live segments (ordinals >= 128) and zero-live compaction, plus injected
sidecar/manifest/`CURRENT` failures and a withheld committed sidecar.
`crates/quervant-core/tests/pr15i_a_rustfs.rs` adds four ignored real-RustFS
acceptance tests (cold bootstrap after workspace deletion, batch replay after
restart, compaction with a pinned generation, and a withheld sidecar through the
repo fault proxy) and is invoked by the existing `rustfs` CI job.

Codec coverage U01–U43 and integration coverage I01–I12/F01–F08 are required;
synthetic benchmarks or fake stores are not substitutes for the separate-process
reopen and pinned real-RustFS evidence.

## PR 15I-B compressed STORED v2 (rejected)

The v2 codec tests (`pr15i_b_stored.rs`, `pr15i_b_rustfs.rs`, reader certificate
unit tests and the PR 15I-B controller/verifier tests) were implemented with the
candidate and are preserved in candidate history. The prescribed safe rollback
removed production-facing v2 tests because the format was rejected; the sealed
campaign verifier tests remain under `benchmarks/pr15i_b/`. See
[`docs/pr-artifacts/pr-15i-b/qa-and-review.md`](pr-artifacts/pr-15i-b/qa-and-review.md).

The direct-record experiment added `direct_offsets_tests` and expanded
`stored_blocks_reader_tests` with flat `N+B` boundary, forged-offset,
touched-block and hot-counter assertions. The implementation was rejected at
the performance gate, so its production tests were removed by the safe rollback;
the test design is documented in
`docs/pr-artifacts/pr-15i-b/direct-record-correctness-and-qa.md`.

PR 15I-B residual adds `direct_offsets_tests` residue cases for selected-only
boundary checks, singleton scratch/result counters and forged selected/endpoint
rejection, plus the v2 RustFS suite. The LZ4 winner passed 6/6 real RustFS v2
tests; see `docs/pr-artifacts/pr-15i-b/residual-qa.md`.

## PERF-07-C prepared effective-live acceptance

- **Library filter:** `perf07c_` selects exactly the fourteen prescribed R/Q
  bodies (R01–R10, Q01–Q04). `index::snapshot::verified_state_cache::` also
  contains the existing G1–G5/C15A regression set.
- **Structural counters:** private `cfg(test)` thread-local observations count
  physical bit expansion, `base && mask` intersection and legacy summary recount
  iterations only. They are not allocation, CPU or RSS measurements, and they do
  not count masked BM25 norm/document-frequency work.
- **Controls:** `ForceCLocal` is a scoped test-only bypass of C lookup and
  publication; R07 is executed alone under a 30-second external timeout as a
  deadlock bound. The R08 LOCK-EMPTY and LOCK-READY disposable controls inject a
  blocking initializer acquisition into a detached disposable worktree and must
  fail with the exact bounded timeout diagnostic; they are never delivered.
- **RED:** R01 was committed as `RED_C` on the unoptimized baseline with only
  observations and the witness; the warm repeat must fail as `(9,9,0)` versus
  `(0,0,0)`.
- **Real boundaries:** `perf06_c2_physical::perf07c_i01_real_fs_effective_live_masks_and_pit`
  drives a real `FsDirectory` writer, mutations, a held PIT and compaction.
  `pr15g_b_rustfs::perf07c_rf01_real_rustfs_effective_live_pit_mutations`
  drives a pinned real RustFS service with cold bootstrap, mutations, a held PIT
  and stale-cursor rejection. Both C walks enforce literal page schedules and
  check every continuation cursor's binding, last key, last sort value and last
  score (12 I01 / 4 RF01 checks). Since C-F1, RF01 also performs real local
  compaction, publishes the compacted segment through one absent-key tombstone
  (so the ordinary remote commit is not a no-op) and cold-opens one compacted
  segment at the new generation. The local real-service command is:
  `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1`
  with the documented `QUERVANT_RUSTFS_*` environment.
- **No performance claim:** C makes no latency, throughput or Tantivy-parity
  claim and performs no benchmark acquisition. PERF-07-I owns integrated timing.


C-F1 also corrects the earlier coverage-label misreading: the original
94.32%/88.84% figures were regions/functions, the measured **line** values were
94.01% and 93.64%, and branch coverage was not measured. The C-F1 report and
`evidence/coverage/` carry the header-aware extraction of the final logs.

## PERF-07-D explicit-demand acceptance

- **Library filter:** `perf07d_` selects exactly sixteen bodies: A01–A03,
  S01, R01, X01, Q01–Q08 and B01/B02. The default library inventory is
  1284 (1283 normal passes plus the one existing ignored body); all-feature is
  1326. The physical target is 18 bodies and the real RustFS target is 5.
- **RED witness:** R01 was committed as RED_D with API scaffolding only; the
  first no-score request failed at the prescribed complete-preparation mismatch
  `(1,1,3)` versus `(0,0,0)`. R01 is byte-frozen through the final tested source
  and passes with zero seven-element `score_activity` and one strict cardinality
  proof.
- **Observations:** private `cfg(test)` thread-local counters record actual
  stats calls, field preparations, norm-source/reconstruction branches, length
  lookups, strict-cardinality helper calls, IDF evaluations and BM25 calls.
  They are scoped/reset per attempt and are not timing or allocation claims.
- **Correctness matrix:** A01/A02 cover the demand/error/default matrix; A03
  pins independent cursor digests; S01 covers live summaries, masks and the
  strict proof boundary; X01 exercises private evaluator validation/ledger
  failures; Q01–Q08 cover membership/score differentials, masks, sorting,
  projection, aggregation, resource/cancellation boundaries, real-byte
  corruption precedence, legacy norms and concurrent owners; B01/B02 cover
  batch demand propagation, response-byte retention and pinned cursors.
- **Real boundaries:** `perf06_c2_physical::perf07d_i01_real_fs_demand_mutations_pit_compaction`
  drives a real filesystem writer, mutations, held PIT, compaction and cold
  reopen. `pr15g_b_rustfs::perf07d_rf01_real_rustfs_demand_cold_and_pit`
  drives real pinned RustFS with cold bootstrap, mutations, held PIT, real local
  compaction and tombstone publication. Literal schedules: I01 47 successful
  searches (28 NoScores, 16 CountOnly, 3 Legacy controls), 73 per-hit checks,
  12 NoScores + 3 Legacy continuation checks, one stale rejection; RF01 39
  successful searches (20/16/3), 27 per-hit checks, 4 NoScores + 1 Legacy
  continuation checks, provider pairs 3→3, 4→4, 3→3.
- **No performance claim:** D performs no benchmark or timing campaign and
  PERF-07-I remains the qualification owner.

## PERF-07-E test harness (per-field postings detail)

The E acceptance inventory is `docs/pr-artifacts/perf-07-e/acceptance-inventory.md`;
the binding plans are the two `PERF07E_*` documents in the same directory. The 27
library bodies live in `contract/schema.rs`, `search/plan.rs`,
`search/unified_cursor.rs`, `segment/perf07e_tests.rs`, `search/perf07e_tests.rs`,
`index/perf07e_tests.rs` and the private `execute`/`batch` E submodules. The
real-boundary bodies are `perf07e_i01_real_fs_postings_detail_lifecycle`,
`perf07e_i02_legacy_mixed_default_capabilities_compact` and
`perf07e_rf01_real_rustfs_postings_detail_lifecycle`, sharing
`tests/common/perf07e.rs` (fixture V plus the literal oracle). `RF01` is ignored
by default and runs only against the pinned RustFS image through the documented
service script.

## PERF-07-F bounded execution test harness

The twelve frozen library bodies are registered with the `perf07f_` prefix:

| Body | Location |
|---|---|
| `perf07f_r01_block_boundaries_and_detail` | `search/execute.rs` (`perf07f_tests`) |
| `perf07f_r02_block_error_order_and_resume` | `search/execute.rs` |
| `perf07f_x01_exact_count_all_details_and_masks` | `search/execute.rs` |
| `perf07f_x02_literal_resource_boundaries` | `search/execute.rs` |
| `perf07f_x04_cancel_poll_and_unwind` | `search/execute.rs` (count + Top-K arms) |
| `perf07f_r03_certified_and_fallback_histories` | `segment/reader.rs` (`perf07f_tests`) |
| `perf07f_x03_primary_vs_provisional_candidate_errors` | `search/unified.rs` (`perf07f_tests`) |
| `perf07f_q01_dispatch_and_low_hit_structural_guards` | `search/unified.rs` |
| `perf07f_q02_warm_topk_masked_full_responses` | `search/unified.rs` |
| `perf07f_q03_duplicates_ties_missing_and_owned_fallback` | `search/unified.rs` |
| `perf07f_q04_multisegment_failure_and_recovery` | `search/unified.rs` |
| `perf07f_q05_pit_demand_and_sibling_preservation` | `search/unified.rs` |

Shared `cfg(test)` fixture builders live in `search/perf07f_support.rs`: they
construct genuinely encoded immutable segments for all nine persisted postings
families, the P ∈ {0,1,127,128,129,255,256,257} boundary corpus, the fixed
`{127,128,255,256}` deletion mask, the streaming corpus and one checksum-valid
corruption helper. They are compiled out of every non-test build.

Differential controls are scoped and thread-local: `ForceMaterializedGuard`
disables only the new F producers (the same request then runs the accepted
executor), and `CandidateFaultGuard` injects one explicitly synthetic candidate
error (`INJECTED_PERF07F_CANDIDATE`) at a chosen document id.

Focused commands:

```sh
cargo +1.98.1 test -p quervant-core --lib perf07f_ -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07f_ -- --nocapture --test-threads=8
```

The real-boundary bodies share `tests/common/perf07f.rs` (fixed corpus, literal
oracle, the V01–V12 request bundle) and share only that file:

```sh
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle -- --exact --nocapture --test-threads=1
```

`perf07f_rf01_real_rustfs_bounded_execution_lifecycle` lives in
`tests/pr15g_b_rustfs.rs`, is ignored by default and runs only through
`docs/pr-artifacts/perf-07-f/run-rustfs.sh` against the pinned RustFS image. The
runner modes are `construction` (the single RF01 body) and `terminal` (T04, T05
and T06); `run-rustfs.sh` also validates source identity before and after each
gate and proves task-container absence before exiting.

## PERF-07-G certified block seeking test harness (reviewer fixes verified locally; hosted CI pending)

Current disposition: `PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI` for the
reviewer-fix amendment verified on `fc5a628bc6ef970e83ae319e634e26bf4a05e84b`.
Historical terminal receipts at
`a5a58deadc03b09e9965b6627bbcc389101b85cd` show ten passing registered bodies,
but review of `fe08dd0548d2323670360aeb1f03802858a49a29` found missing prescribed
assertions and evidence inaccuracies. The amended tests require fresh verification;
the old results do not verify them. Historical preterminal G focused receipts were
not retained, so those focused claims are UNVERIFIED. See the
[reviewer correction record](pr-artifacts/perf-07-g/reviewer-fixes.md) and
[correction checklist](pr-artifacts/perf-07-g/correction-checklist.tsv).

The ten frozen library bodies are registered with the `perf07g_` prefix:

| Body | Location |
|---|---|
| `perf07g_s01_sparse_seek_results_and_decode_bounds` | `segment/postings/perf07g_tests.rs` |
| `perf07g_s02_current_conversion_and_terminal_state` | `segment/postings/perf07g_tests.rs` |
| `perf07g_s03_family_geometry_and_sibling_fallbacks` | `segment/postings/perf07g_tests.rs` |
| `perf07g_s04_real_proof_histories_and_identity` | `segment/postings/perf07g_tests.rs` |
| `perf07g_s05_corrupt_prefix_tail_and_proof_refusal` | `segment/postings/perf07g_tests.rs` |
| `perf07g_s06_cancellation_unwind_and_resume` | `segment/postings/perf07g_tests.rs` |
| `perf07g_c01_conservative_visible_counts_and_work` | `search/execute.rs` (`perf07g_tests`) |
| `perf07g_c02_count_limits_and_same_owner_recovery` | `search/execute.rs` |
| `perf07g_q01_filtered_count_fallback` | `search/unified.rs` (`perf07g_tests`) |
| `perf07g_i01_real_fs_seek_and_visibility_lifecycle` | `search/unified.rs` |

Shared `cfg(test)` fixtures live in `search/perf07g_support.rs`: the literal sparse
corpus (`N = 771` physical slots, `P = 257` postings, `doc_id(q) = 3q+1`,
`freq(q) = 1 + q % 3`), its split framing table (`header 56`, `doc 259`, `freq 257`,
`positions 2565`, `directory 120`, payload `3257`, header frequency total `513`,
block tuples `(1,0,0,0,0)`, `(385,128,128,128,1275)`, `(769,256,257,256,2555)`), the
fixed masked view, canonical stream starts, arbitrary-payload rebuilds for the six
corruption rows, and the real-writer schema/documents. The module is compiled out
of every non-test build, and the framing table is asserted from a real encoder with
fixed little-endian offsets before any seek body relies on it.

New test-only observations are recorded at the actual production sites and are
thread-local with an RAII scope that restores the previous counters on drop
(including unwinding): directory probes, document-id reads, successful pairs,
committed jumps, skipped physical rows and first terminal finishes. Positional
payload reads, occurrence materialization and proof publication reuse the existing
B/E witnesses. The corruption rows rebuild outer container integrity, so each
failure is the intended lazy postings error, never a checksum mismatch. Proof
histories are genuine: publication always comes from a real successful traversal,
never from a directly called publisher or a forged key.

Focused commands:

```sh
cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --all-features --lib perf07g_ -- --nocapture --test-threads=8
```

`perf07g_i01_real_fs_seek_and_visibility_lifecycle` is an in-crate real-boundary
body: it writes a 771-document immutable segment through the real `Index` writer
into an owned temporary root on `FsDirectory`, drops and reopens the index, uses
the real guarded snapshot reader and effective-live preparation, compares the
persisted object bytes read from disk with the retained snapshot bytes, commits a
deletion-only generation, and replays the held generation. It is not a fake.

No new local RustFS/S3 campaign applies to G: no remote adapter, segment
materialization, cache identity, persisted format, publication path or remote query
integration changes. The existing real-filesystem PERF-07-F lifecycle body remains
the semantic regression for the public query path:

```sh
cargo +1.98.1 test -p quervant-core --all-features --test perf06_c2_physical perf07f_i01_real_fs_bounded_execution_lifecycle -- --exact --nocapture --test-threads=1
```

Unit and in-crate bodies do not prove remote S3 behaviour; PERF-07-I owns timing and
cross-engine qualification.

## PERF-07-H verified sort-bound pruning test harness (local acceptance complete; hosted CI unobserved)

Eleven library bodies are registered under the `perf07h_` prefix:

| Body | Location |
| --- | --- |
| `perf07h_b01_geometry_binding_and_lifetime` | `segment/column/perf07h_tests.rs` |
| `perf07h_b03_logical_decode_guard` | `segment/column/perf07h_tests.rs` |
| `perf07h_b02_optional_budget_validation_and_release` | `segment/reader/perf07h_tests.rs` |
| `perf07h_q01_pruning_and_complete_response_parity` … `perf07h_q08_snapshot_lifecycle_and_owner_reuse` | `search/unified/perf07h_tests.rs` |

The fixtures are real encoded segments/verified owners. B01 derives every block
endpoint from literal input terms across 27 persisted-size/row-count cells; B02
uses the actual `VerifiedSegmentState::build_cached` budget plus one-shot
allocate/retain test seams; B03 proves the skipped logical decode with the actual
borrowed accessor. Q01/Q03 use real 128-row column-block segments (constructed
with `SegmentBuilder`) and assert the literal 384-vs-512, 192-vs-256 and
128-vs-257 preparation counts. Q04 builds genuine writer-produced segments and a
real `for_test` duplicate-live topology. Q05 reuses the frozen PERF-07-F resource
literals. Q06 captures identical private H-on/H-off poll/phase traces and sweeps
absolute cancellation targets 1..=527. Q07/Q08 cover dispatch, sibling routes,
generation mutation, a held point-in-time vector, typed/geo, aggregation and a
three-slot batch. Q08 also runs the compacted K1 descending probe and prints
`PERF07H_Q08_COMPACTED_PASS pruned=128 ordinary_on=377 ordinary_off=505
total=505`. A01–A15 in `docs/pr-artifacts/perf-07-h/review-fix-verification.md`
map every promised subcase to its focused or terminal receipt.

Scoped controls are thread-local `cfg(test)` RAII guards: the H-disable guard (F
stays active), `BoundsFault::Allocate`, `BoundsFault::Retain`, the existing F
force-materialized and candidate-fault seams, and the existing forced-hash/exact
strategy seams. No process-global toggle or environment variable is used.

Real boundaries:

- `perf06_c2_physical::perf07h_i01_real_fs_sort_bound_lifecycle` — real
  `FsDirectory`, writer, commit, disk reopen, pinned G1, exact deletion/upsert/
  insert mutation, real compaction, no-op commit, held-G1 replay, byte-identical
  original objects and task-root removal. Marker:
  `PERF07H_I01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 root_removed=true`.
- `pr15g_b_rustfs::perf07h_rf01_real_rustfs_sort_bound_lifecycle` — ignored; the
  four-workspace cold-bootstrap lifecycle with provider pairs `(3,3),(4,4),(3,3)`,
  remote generations `1,2,4,1`, re-read original objects and exact workspace
  cleanup. Marker:
  `PERF07H_RF01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 pairs=(3,3),(4,4),(3,3)`.

After the ten-request bundle the compacted view also checks a two-page
descending rank query. Q08 measures 128 avoided preparations and compares the
complete pages with H disabled. I01 and RF01 check the same public winner
and continuation and record `PERF07H_COMPACTED_PROBE_PASS` independently of
the four-view totals and provider pairs.

Focused commands:

```sh
cargo +1.98.1 test -p quervant-core --lib perf07h_ -- --test-threads=1
cargo +1.98.1 test -p quervant-core --all-features --lib perf07h_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07h_i01_real_fs_sort_bound_lifecycle -- --exact --test-threads=1 --nocapture
```

The five existing F reference bodies arm the scoped H-disable guard so they keep
asserting F's own mechanism counts. H-on/H-off parity is tested separately by the
Q bodies. No fake adapter substitutes for the real filesystem or RustFS paths.

## D01 internal RPC foundation acceptance (implemented)

D01 adds the first real service/transport boundary in `quervant-distributed`, so its
acceptance combines unit, contract and real two-process tests.

- **Unit / adversarial (`U01`–`U32`)** live in inline `#[cfg(test)]` modules under
  `crates/quervant-distributed/src/service/` and `src/rpc/`. They cover envelope and
  capability matrices (exhaustive small-domain loops with a literal truth table),
  binding uniqueness, exact-leaf authentication with a published SHA-256 vector,
  the method/role table, limit validation, `grpc-timeout` parsing units and exact
  deadline equality (paused time), permit accounting, shutdown/registration races,
  producer spacing/queue/terminal states and redaction.
- **Wire/contract (`W01`–`W05`) and public API** live in
  `crates/quervant-distributed/tests/rpc_contract.rs`. Wire fixtures are hand-authored
  literal byte arrays decoded with the generated types; expected bytes are never
  produced by the encoder under test.
- **Real cross-process (`N01`–`N19`)** live in
  `crates/quervant-distributed/tests/rpc_process.rs` with support in
  `tests/rpc/{pki,fixtures,process}.rs`. Each scenario spawns a **separate OS process**
  running the production `RpcServer::serve` on an OS-assigned loopback port, reached
  by the production `RpcClient` (or a raw generated stub for wire-conformance cases)
  over real TCP with mutual TLS. PKI is generated at runtime by `rcgen`; no key
  material is committed and no Docker/etcd/RustFS/network dependency is used.
- The single `#[ignore]` test is `d01_child_server`, the child harness entry point
  invoked explicitly by each parent. It is not a skipped acceptance scenario.
- Local terminal verification runs **one** comprehensive affected-package coverage
  execution (`cargo llvm-cov -p quervant-distributed --all-targets --all-features`)
  with the ≥85% per-package floor, then report-only commands plus
  `tests/qa/check_coverage.py`. Because the child is the same instrumented binary, its
  profiles cover the server/transport modules the client-side tests do not execute;
  `coverage-inventory.md` records the per-file rows.
- Hosted CI owns the broad workspace default/all-feature regression. D01 runs no local
  etcd, RustFS, cross-engine or performance campaign; there is no throughput claim.
- D01 proves an authenticated, bounded **transport** boundary. It does not prove
  end-to-end query transport, shard-result streaming, global merge or any W0 gate.

### D01 F1 strict-lifecycle and independent-oracle additions

The reviewed F1 fixup replaced two weak D01 claims with real oracles and added three
boundary contracts. It changes no product scope, wire format or dependency.

- **Independent deterministic client oracle.** The production `ProbeReader` state
  machine is generic over its frame source, so unit cases (`f1_c01`–`f1_c25`,
  `f1_e*`, `f1_v*`) drive the *same* implementation through a bounded scripted
  stream of literal DTO fixtures. A test never builds an expected reply with server
  code. Cases cover every missing/invalid/extra transition, `End`-then-extra/status/
  EOF, exact-deadline equality (paused time, explicit poll barriers), interrupted
  reads (`Closed`, never `Ok(None)`), and method-aware negotiation validation.
- **Real boundary additions.** `f1_n01` proves bounded shutdown under a real stalled
  HTTP/2 consumer (lowered windows, one-slot queue, typed sentinel, owned PID reaping,
  no validated `End` on resume). `f1_n02` proves a cancelled *polled* read on a
  retained production reader with real server-side permit/counter recovery.
  `f1_n03` separates local validation from verified remote rejection at the public
  API with zero-dispatch assertions. `f1_n04` proves authentication precedes
  application `grpc-timeout` parsing. `f1_n05` parses actual production `tracing`
  events captured by a bounded test-only collector installed only in the child
  process, asserting exact field names/values and the absence of key material,
  principal identifiers, spoofed metadata and raw status text.
- **Ownership.** The collector is an oracle, not logging: the library still installs
  no subscriber, and the parent harness never installs one. `tests/rpc_process.rs`
  also bounds its whole STOP exchange (write + sentinel + reap) with one watchdog and
  fails on stderr capture truncation instead of inspecting a prefix.

## Distributed test suites

Run the ordinary Distributed Rust suites and the real-etcd integration suites from the repository root:

```bash
bash tests/distributed/run.sh
```

Run only the real-etcd suites with `bash tests/etcd/run.sh`. This script provisions the pinned official etcd v3.6.17 release, resolves vendored protoc, sets the fixture environment, runs the catalog, coordinator, D04-P1 provisioning, D04-D writer-grant allocation and delayed-acknowledgment enrolment Cargo targets serially, then cleans up the owned temporary directory. D05 enrolment cases are discovered with `--list --ignored` in both the `enrollment_etcd` integration target and the in-crate real fault target; a missing or zero `enrollment_real_*` discovery result in either set fails closed before any case runs, and every discovered case executes exactly once and serially. `bash tests/etcd/run.sh --enrollment-smoke` runs the positive-bind plus conflict/denial integration control and one in-crate lost-acknowledgment/fenced-conflict control with the same pinned setup. Missing infrastructure or a failing Cargo command is a failure; no output parser or separate acceptance certification is involved.

- `crates/quervant-distributed/src/control/tests/`: shared independent MVCC fixtures and functional test modules for admission, catalog pinning, election, guards, membership, placement, telemetry, timing/sessions, and transactions. Command and reply combinations are individually registered Rust tests in `command_outcomes.rs`.
- `crates/quervant-distributed/tests/control/scenarios/`: real authenticated three-member etcd scenarios for bootstrap/election, placement/report/drain, client-path partition/failover, actual Raft member/quorum loss and recovery, incarnation/catalog reconciliation, and scoped mTLS/RBAC. Every scenario owns its infrastructure; fixture code checks identity, deadlines, actual shutdown/reaping and restart identity directly. Additional fixture tests exercise strict deadlines and owned drain cleanup.
- `crates/quervant-distributed/tests/catalog_etcd.rs`: real authenticated single-member etcd catalog integration tests, with independent raw MVCC assertions and checked fixture lifecycle.
- `crates/quervant-distributed/tests/provisioning_etcd.rs`: real authenticated three-member etcd D04-P1 provisioning cases (begin/progress/finish, replay/conflict/stale/missing-authority, scoped RBAC denial and leader replacement). It seeds only a fake ObjectStore pointer as test setup and asserts raw MVCC records/deltas plus zero provider writes/deletes.
- `crates/quervant-distributed/tests/enrollment_etcd.rs`: real authenticated three-member etcd D05 cases. Root is used only for fixture setup, deliberate adversarial mutation and the independent raw oracle; the scoped Coordinator performs the fenced bootstrap/bind/revocation and node credentials prove exact own-key/count point reads, with direct denial for every other owner's principal/leaf/node/denial key, any prefix scan and every enrolment write while raw records stay unchanged. Isolated cases cover empty versus occupied bootstrap, each index-key collision from separately valid roster candidates, reverse-index deletion and same-byte overwrite, stale exact replay after leave/drain/successor epoch, guarded wrong-successor refusal, coordinator replacement and non-leader member restart, with per-key value/lease/version/create/mod revision comparisons.
- `crates/quervant-distributed/src/control/tests/enrollment_real.rs`: the in-crate real fault case forwards the validated `EnrollmentTxn` to the production etcd backend through a test-only one-shot connector, suppresses selected replies after a real apply, pauses before submission while membership leaves, and proves exact durable effects, no resubmission, `StaleAssignment` on lost membership and a real compare-conflict with no QENR write.
- `crates/quervant-distributed/src/control/tests/enrollment.rs`: deterministic D05 model tests for exclusive bootstrap, atomic three-index creation, replay and applied-but-lost reconciliation, restart/reload, capacity, constant five-point-read work, guarded registration and D05 grant/desired denial guards. Expected QENR bytes are assembled independently with `sha2`.
- Existing catalog contract and RPC contract/process tests remain part of ordinary package testing.

Real-etcd scenarios are ignored only in the ordinary service-free Cargo regime and are explicitly selected by the real runner. Do not run an ignored suite as though it had passed. These loopback tests establish metadata/control-plane behavior, not production HA SLOs, a peer-link partition matrix, data-plane readiness, DR or performance.

## D05-A durable incarnation enrolment

D05-A adds `quervant_distributed::enrollment` for the canonical QENR v1 count, binding and append-only denial records plus the immutable operator roster. The trusted Coordinator (constructed with `Coordinator::with_enrollment`) alone bootstraps, enrols and revokes through a dedicated admission-validated transaction route. A binding is three byte-identical unleased indexes (principal, leaf fingerprint and node/incarnation) created at one revision with a counted increment; exact replay, including an applied-but-lost acknowledgment or a replacement leader, performs five exact point reads and no write. A denial is never deleted and blocks fresh admission even after membership loss.

The deterministic model tests prove bootstrap exclusivity, partial-index corruption including non-atomic creation revisions and same-byte overwrites, capacity replay at 65,536, constant five-read work with 1,024 unrelated historical bindings, stale exact replay after leave/drain/successor epoch, applied-but-lost binds whose membership is gone, guarded registration expecting only the operator successor incarnation, and D05 denial-absence guards executed through the actual grant allocation transaction and desired-state write. They do not replace the real etcd case, which owns fixture RBAC and raw MVCC evidence for the pinned topology. The bounded admission path does not audit arbitrary out-of-band deletion or rollback across the entire historical key set, and production RPC/activation/wire publication remain later D05 work.

Operational revocation remains an operator responsibility beyond the durable denial and local admission checks delivered here: out-of-band provisioning and rotation must also remove the peer from the D01 roster, close established channels, retire the per-incarnation credential and fence the relevant D04 writer. Later D05 host/transport work performs those actions; this PR supplies the durable denial, fresh admission rejection and D04-facing denial guards.

## D04-A conditional-update contract and real-RustFS runner

D04-A adds a separate `ConditionalObjectStore` extension to `quervant-objectstore`; it does not change the immutable `ObjectStore` API or standalone publication. The extension provides one coherent versioned read (bytes plus opaque token), strict create-if-absent, and exact-token compare-and-swap. Its `conditional_versioned_update` capability defaults to false and is enabled only by an explicitly qualified configuration. `S3Config::rustfs` does not enable it.

The provider-neutral contract tests are in `crates/quervant-objectstore/tests/d04_conditional_contract.rs`. They cover coherent observations, namespace/key token binding, strict create, stale and competing tokens, distinct confirmed/conflict/rejected/unknown outcomes, transfer limits, descriptor failures, no hidden retry, `Arc` forwarding and fake fault/version transitions. The service-free adapter wire tests are in `crates/quervant-objectstore/tests/d04_s3_wire.rs`: they are ordinary (non-ignored) tests that drive the real `aws-sdk-s3` client against a bounded loopback HTTP/1.1 endpoint and assert the exact request order, conditional headers, literal bodies, bounded reads and typed error mapping. They never validate or implement request signing, and they are not provider qualification. The real-provider tests are in `crates/quervant-objectstore/tests/d04_conditional_rustfs.rs` and are `#[ignore]`d by default.

Run the real provider suite with:

```sh
bash tests/rustfs/run-d04.sh
```

With a complete `QUERVANT_RUSTFS_ENDPOINT`, `QUERVANT_RUSTFS_REGION`, `QUERVANT_RUSTFS_BUCKET`, `QUERVANT_RUSTFS_ACCESS_KEY` and `QUERVANT_RUSTFS_SECRET_KEY` set, the runner uses that service without owning or deleting it. A partial set is an error. Otherwise it starts the existing digest-pinned RustFS compose fixture in a unique project and removes only its own project and volume. The fixture declares no fixed `container_name`, so compose names the container within the unique project and concurrent runs cannot collide. Missing infrastructure, an unhealthy fixture or a failing Cargo test is a failure, never a passing SKIP. A fake-object-store test is not real-provider qualification.

The real-provider suite asserts provider behavior rather than adapter bookkeeping. Token-binding cases obtain and use one token through a single proxy endpoint so only the key, or the logical prefix, differs, and require a typed rejection with zero preflight conditional PUTs. Competing strict creates and competing exact-token replacements require exactly one confirmed winner and one definitive conflict in every unfaulted iteration, read the winner's literal revision bytes back authoritatively before any later write, and then require the stale original token to conflict. The separately fault-injected case remains the only place where an unresolved outcome is expected.

The S3/RustFS acceptance tests remain ignored in ordinary Cargo runs. The objectstore all-feature line-coverage gate is the ordinary roadmap command `cargo llvm-cov --locked -p quervant-objectstore --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`, which executes the service-free contract and wire suites and therefore exercises the production adapter without a provider. `--include-ignored` is not a substitute for that check, and the wire fixture does not substitute for `bash tests/rustfs/run-d04.sh`, which separately qualifies the pinned real RustFS service.

## D04-B storage credential isolation

D04-B qualifies **provider-enforced** authority/data separation on the pinned RustFS 1.0.7 image. It adds test-fixture IAM policies and executable provider tests only; it introduces no production storage API, key constructor, credential broker, rotation mechanism, dynamic grant management or remote GC. Production key constructors remain D04-C/F/G1 work, grant/installation/publication admission remains D04-D/E/G2, and destructive retention remains D14.

### Fixture principals and canonical addressing

One disposable bucket holds two shards in one cluster and one shard in a second cluster, plus a second owned bucket for cross-bucket probes. Keys use the fixture-only canonical shape:

```text
quervant/v1/clusters/<32 hex cluster>/indexes/<16 hex index>/shards/<8 hex ordinal>/
  authority/CURRENT
  authority/intents/g-<16 hex generation>-<32 hex publication-id>.intent
  authority/history/g-<16 hex generation>.commit
  data/index/manifests/<immutable name>
  data/index/segments/<immutable name>
  data/index/state/<immutable name>
```

Three independently attached identity policies (`Version: 2012-10-17`, explicit `Allow` only, default deny) are installed for three non-root users:

| Principal | Reads | Writes |
|---|---|---|
| Publication Authority | CURRENT, intent/history, manifests/segments/state | CURRENT create-only or exact-token `If-Match`; intent/history create-only |
| Writer | CURRENT, manifests/segments/state | manifests/segments/state create-only |
| Reader | CURRENT, manifests/segments/state | none |

Every permitted `PutObject` requires an absent `x-amz-copy-source` and either `StringEquals(s3:if-none-match, "*")` with absent `s3:if-match`, or (CURRENT only) a single quoted nonempty `s3:if-match` tag shape with absent `s3:if-none-match`. The provider enforces equality of that tag to the current ETag during the conditional write. No policy grants `ListBucket`, deletion, version mutation, tagging, ACL, bucket versioning/lifecycle/policy, IAM/STS or admin actions. Because GET on an absent permitted key returns `NoSuchKey` without `ListBucket`, no listing privilege is granted at all; every list attempt, including one scoped to a permitted prefix, is denied.

The test-only policy builder and canonical addressing live in `crates/quervant-objectstore/tests/support/credentials.rs`. The disposable fixture (bucket, users, policies, signed raw requests, owned cleanup) lives in `crates/quervant-objectstore/tests/support/rustfs_fixture.rs`. Fixture identifiers, cluster/index identities and the three IAM secrets are fresh OS-random 128-bit draws rendered as lowercase hex; there is no timestamp, PID, counter or hand-written RNG fallback, and a name collision fails provisioning. The scratch directory is created with owner-only (`0700`) permissions at creation through `tempfile::Builder`, and request-body and curl-config files use `create_new` with mode `0600`. Ordinary raw requests use `curl --aws-sigv4`; the literal `../` traversal probe and its root controls use the vetted `aws-sigv4` signer with curl `path-as-is`. Requests are bounded to ten seconds, retries are disabled, curl enforces `max-filesize` of 1 MiB, and response bodies/headers are read through a 1 MiB helper that rejects missing, non-UTF-8 or over-limit artifacts instead of treating them as provider denials. No request-signing or other cryptographic primitive is implemented by the tests.

### Oracle and scope

Positive controls use the production `S3ObjectStore` and `ConditionalObjectStore` with the scoped credentials. Negative authorization probes use signed raw S3 REST calls, so a cooperative adapter cannot mask a provider-policy defect. Direct authorization denials require the provider response `403 AccessDenied` and an independent root re-read of the exact bytes and ETag/version; attempted creations are proven absent with root. R1 malformed and multipart probes permit the separately stated fail-closed outcomes, which are not IAM-denial evidence. A `412 PreconditionFailed` on a permitted conditional request is reported as a provider precondition conflict, not an IAM denial. Root credentials are used only for provisioning, independent verification and cleanup; they never enter an application store, grant, pointer or log.

The ordinary (non-ignored) `u01`/`u02` tests parse every generated policy and compare it with an independent literal permission table, and reject broad (`s3:*`, `admin:*`), delete, list, metadata, copy-source or unconstrained-condition grants. They validate fixture intent only; they are not provider acceptance.

The `#[ignore]`d real-provider tests are in `crates/quervant-objectstore/tests/d04_credentials_rustfs.rs`:

| ID | Invariant | Coverage |
|---|---|---|
| R1 | I1 | Authority strict create/coherent read/exact-token CAS of CURRENT; Authority CopyObject to an absent pointer and node create/`If-Match`/unconditional PUT are denied with root-confirmed absence or unchanged bytes/ETag; Authority unconditional and conflicting-conditional PUT, and all-principal DELETE, are denied; repeated strict create is 412. The primary scoped raw `If-Match: *` PUT requires direct `403 AccessDenied` and unchanged bytes/ETag; a final raw root wildcard PUT of the same shape requires `200`, new bytes and changed ETag. Quoted lone star, empty, weak, unquoted and both comma-list raw PUT forms require direct `403`; internally quoted raw PUT permits `400` syntax rejection or `403`. Wildcard multipart initiation permits `400`/`403`/`412` or guarded initiation whose part fails or whose completion gets direct `403` after a successful part; wildcard completion from a valid-token upload requires direct `403`; comma-list completion permits `400`/`403`. Duplicate headers are fail-closed evidence and can fail before IAM. Stale multipart CURRENT completion is 412; unconditional completion is 403. |
| R2 | I2 | Authority-only intent/history read and create-only write; Writer and Reader strict creates of the absent exact keys, plus Authority CopyObject to the absent intent/history keys, are denied with root-confirmed absence; node read/write/delete denied; Authority overwrite, copy and delete attempts denied; repeated and competing strict creates have one winner and one conflict; occupied, absent and unconditional multipart completion cases cannot create or replace intent/history bytes/ETags |
| R3 | I3 | Writer-only create-only manifest/segment/state uploads; Authority/Reader writes denied; unconditional, `If-Match` and delete attempts denied; repeated/competing creates have one winner |
| R4 | I4 | Each role reaches its permitted keys; sibling shard, second cluster, second bucket and every list prefix (including permitted and empty prefixes) are denied with sentinels unchanged |
| R5 | I5 | Present bytes/token are coherent and the token is shown to be the provider ETag; absent permitted keys are `NotFound`/`NoSuchKey`; forbidden absent keys, proxied denials, malformed replies and timeouts are typed failures, never absence |
| R6 | I6 | Root creates and lists a detached enabled user and exact single-action control policy; Authority, Writer and Reader must receive direct `403 AccessDenied` for deleting either eligible target and for attaching an existing Authority policy to that user. Root compares both records after each attempt, then removes both controls with successful root requests and verifies absence. Existing create, attachment and bucket-policy denials remain. |
| R7 | I7 | CopyObject, multipart initiation/completion and `UploadPartCopy`, full-key batch delete with a valid `Content-MD5`, version delete, tagging, ACL, bucket versioning/lifecycle, conflicting conditional headers, unconditional writes and encoded/relative path variants built from the full canonical filename (including `.seg`) are probed against root-observed state. Copy-part first requires a root `200` with a structurally parsed `CopyPartResult` ETag or a definitive `501 NotImplemented`; only the supported branch requires direct scoped `403 AccessDenied` for Writer segment, Authority intent and Authority exact-token CURRENT copy-part. The unsupported branch makes no IAM claim for copy-part. The Writer batch delete must return HTTP 200 with exactly one parsed per-key `AccessDenied` naming the exact full key and no `Deleted` entry, while a root-only one-key control on a separate disposable canonical key returns HTTP 200 with that exact key in `Deleted` and root then observes `NoSuchKey`. |

R7 and R2 record one deliberate provider behavior: a multipart upload initiated with the create-only precondition is an alternate create path, but the provider enforces `If-None-Match` against the destination. An already-occupied name is rejected at initiation (412); a name occupied after initiation is rejected at completion (412). Completion without the precondition is denied. R2 exercises that behavior separately for a fresh intent and a fresh history key. R7's copy-part control first verifies scoped reads of the exact source, checks the root source bytes and ETag, and sends signed `PUT ?partNumber=1&uploadId=...` with `x-amz-copy-source`. Its root request must establish either supported copy-part or definitive pinned-provider `501 NotImplemented`; a successful root copy-part alone is no scoped authorization evidence. If supported, three separate conditioned scoped uploads must produce direct `403 AccessDenied`, with the two new keys absent and CURRENT bytes/ETag unchanged. R1 additionally probes Authority's replacement branch: its IAM string operators admit the shape of one quoted nonempty tag, and the provider conditional write enforces equality to the current ETag. The scoped wildcard raw PUT requires direct `403 AccessDenied` with unchanged bytes/ETag, while a final root wildcard PUT of the same request shape must replace CURRENT with new bytes and ETag. Quoted lone star, empty, weak, unquoted and both comma-list raw PUT forms require direct `403`; internally quoted malformed PUT permits a definite `400` syntax rejection or `403`. Wildcard multipart initiation permits `400`, `403`, `412`, or guarded initiation whose part fails or whose completion gets direct `403` after a successful part; wildcard completion from a valid-token upload requires direct `403`, and comma-list completion permits `400` or `403`. Duplicate headers can fail before IAM. A stale exact ETag at completion is 412 while completion without `If-Match` is 403. A statically generated policy is compared with the provider-installed document after normalizing order-insensitive IAM arrays. Every successfully initiated multipart upload in R1, R2 and R7 is registered in a test-only guard immediately after the upload ID is parsed; the normal path requires a root abort result of 200/204 before disarming, and `Drop` makes one bounded best-effort abort attempt during unwinding so an assertion failure cannot silently orphan an upload. The guard never reports panic-path cleanup as successful. The suite therefore demonstrates that multipart cannot replace an existing protected object, not merely that an incomplete upload was left uncompleted.

Pinned-provider qualification: RustFS 1.0.7 implements standard HTTP wildcard semantics for `If-Match: *` ("any current representation exists"). The Authority CURRENT replacement policy admits a single quoted nonempty tag shape through IAM string operators; the provider enforces equality to the current ETag. R1 now requires direct `403 AccessDenied` for the primary scoped wildcard PUT, unchanged root-observed bytes/ETag, and a root `200` wildcard replacement control with new bytes and ETag. Quoted lone star, empty, weak, unquoted and both comma-list raw PUT forms require direct `403`. Internally quoted malformed PUT permits definite `400` syntax rejection or `403`; wildcard multipart initiation permits `400`, `403`, `412` or guarded initiation whose part fails or whose completion gets direct `403` after a successful part; wildcard completion from a valid-token upload requires direct `403`, and comma-list completion permits `400` or `403`. The permissive branches do not establish IAM denial. The prior full runner passed six D04-A and seven D04-B real tests (R1–R7), including R6 eligible detached-user/policy deletion and attachment denials and R7 bypass probes; it preceded the stricter wildcard oracle and root control. When R7's root copy-part control returns a valid `200 CopyPartResult`, the test requires direct `403 AccessDenied` for Writer segment, Authority intent and Authority exact-token CURRENT copy-part requests, followed by checked aborts and root state checks; its separate definitive `501 NotImplemented` branch establishes only route unavailability. Root copy-part success alone is not scoped authorization evidence. An earlier R7 run recorded root literal traversal as `400 InvalidArgument` / `Invalid object key`, a provider key-path rejection rather than IAM proof. The passing R7 test accepts the scoped literal PUT only on direct `403 AccessDenied` or the same definitive path rejection, and independently confirms unchanged canonical segment bytes and ETag; the passing runner output does not identify which scoped branch occurred. Generic non-2xx responses, signature failures and transport errors are not authorization evidence. This is single-instance fixture evidence, not production readiness, multi-node behavior, credential rotation or discharge of FP-002/GC-002.

### Runner

```sh
# Complete D04 acceptance: D04-A conditional + D04-B credentials, serially.
bash tests/rustfs/run-d04.sh

# Focused development: D04-B R1 only, with the same owned/external service setup.
bash tests/rustfs/run-d04.sh --credential-smoke

# Focused R6 then R7 boundary run, each exact ignored Rust test once.
bash tests/rustfs/run-d04.sh --credential-boundary-smoke
```

The five-variable all-or-none `QUERVANT_RUSTFS_*` contract, unique digest-pinned compose project, authenticated readiness wait and owned-project cleanup are unchanged. For the owned fixture the runner now draws a fresh 256-bit root secret from Python's standard `secrets` module, passes it only through the environment (never a command line or log), and discards both Compose `up` streams; a startup failure reports only a fixed credential-free error while the owned-project cleanup trap still runs. After `/health` succeeds, the runner also requires a signed request to succeed because RustFS can report liveness before storage/IAM quorum is ready. Missing infrastructure, an unhealthy fixture or either failing Cargo target is a non-zero failure, never a SKIP-success. The hosted `rustfs` job invokes `bash tests/rustfs/run-d04.sh` once, so the extended runner also extends hosted coverage without a duplicate job or trigger.

The credential suite is `#[ignore]`d in ordinary Cargo runs and does not affect the objectstore all-feature line-coverage gate, which remains the ordinary service-free `cargo llvm-cov` command. Local success of R1–R7 against the pinned image qualifies this fixture configuration only: it does not assert production readiness, multi-node RustFS behavior, credential rotation, malicious valid-content uploads, destructive GC, or completion of FP-002/GC-002.

## D04-P1 catalog provisioning metadata

D04-P1 adds the fenced metadata-only provisioning lifecycle. It implements
lifecycle tags 4/5, QCAT kinds 6–8 (progress bitmap, initial grant allocation,
initial recovery control), the dedicated provisioning transaction route and the
Coordinator `begin`/`confirm`/`finish` operations. It does not create or mutate
ObjectStore objects: the only provider call is one bounded 512-byte read of the
exact initial QPUB pointer. No grant, publication, activation or readiness
result exists.

Executable acceptance:

- `crates/quervant-distributed/src/catalog/provisioning_tests.rs` covers
  lifecycle tags/placement predicates, the distinct provisioning operation id,
  golden independently assembled QCAT bodies for kinds 6–8, canonical bitmap
  lengths/tail bits for 1/8/9/1024 shards, foreign/noncanonical/reserved-value
  rejection and the receipt lifecycle-pair matrix.
- `crates/quervant-distributed/src/catalog/tests.rs` covers rename in
  `Provisioning`/`Provisioned`, replacement/deletion rejection after Begin and
  the exact provisioning key/digest layout.
- `crates/quervant-distributed/src/control/tests/provisioning.rs` covers I1–I6 on
  the independent MVCC model and a real `FakeObjectStore`: exact Begin records,
  one-bit progress with missing-only domain creation, established-domain
  non-rewrite, missing/invalid/oversized pointer rejection, corrupt-domain
  fail-closed behaviour, ambiguity/replay reconciliation, complete-set Finish,
  typed deadline with no write, bounded bitmap sizes up to 1024 shards, placement
  survival across lifecycle changes/rename and scheduler invalidation, and the
  provisioning transaction route's exact admission bounds (including the
  unchanged ordinary three-write policy).
- `crates/quervant-distributed/tests/provisioning_etcd.rs` is the real etcd
  integration target described above.

Run with Rust 1.98.1 and the pinned vendored `protoc`:

```sh
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --all-features --lib provisioning
cargo test --locked -p quervant-distributed --all-features --test catalog_contract
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
bash tests/etcd/run.sh
```

The fake ObjectStore is test setup only; the real provider-backed initialization
runner is delivered by D04-P2 (`bash tests/distributed/run-publication.sh`). A
1024-shard Finish scan may exceed the absolute 10-second budget on real etcd and
must surface as a typed deadline with no Finish write (the in-memory model
completes the full 1024-shard set).

## D04-C publication pointer types, keys, QPUB codec and pure transitions

D04-C adds `quervant_distributed::publication` as a deterministic structural layer: validated shard-scoped identities, canonical ObjectStore key constructors, the bounded QPUB v1 pointer codec and pure non-mutating transitions. It performs no ObjectStore, etcd, RPC, credential, activation, retention or GC I/O and proves no durable publication, provider CAS, authorization or historical provenance.

The executable native acceptance is:

- `crates/quervant-distributed/src/publication/tests.rs` covers K1–K3 (canonical keys and collision separation), I1–I3 (typed identities, deterministic pair encodings, stale recovery-generation grants), C1–C8 (golden vector, all reachable optional combinations, truncation/append, 512-byte cap, tags/shard, checksum versus checksum-correct invalid fields, provider-free layout), T1–T8 (owner/publication/recovery transitions, counter exhaustion, preservation and revision progression) and N1–N4 (exact structural replay and the absence of a publish no-op).
- `crates/quervant-distributed/tests/publication_contract.rs` is the public-only production-type vertical slice. It uses the exported module, actual `ObjectKey` values and real `ContentDescriptor`s; it does not construct private records or require a service.
- The fixed 88-byte initial QPUB v1 fixture in C1 was independently calculated with Python `hashlib`; the checksum and truncation cases are product-metadata checks, not test certification. Tests use fixed literals, independent expected field tables and round-trip/metamorphic assertions. No property-test dependency or second production codec is used.

Run with Rust 1.98.1 and the pinned vendored `protoc`:

```sh
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --all-features --test publication_contract
cargo test --locked -p quervant-distributed --all-features --lib publication::
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
```

D04-C has no partial I/O, timeout, cancellation, task concurrency, network retry or in-process crash point; those operational cases are N/A for this structural PR and remain owned by D04-E/G2/H/I. The native tests do not establish provider conditional-write behavior, IAM enforcement, historical confirmation, cross-store recovery, writer activation or destructive GC. Hosted FULL regression, including real etcd/RustFS jobs, is regression evidence rather than D04-C feature acceptance. The ordinary all-feature coverage command above is the affected-package coverage run and must remain at least 85% line coverage.

## D04-P2 durable authority initialization on real etcd and RustFS

D04-P2 adds `Coordinator::initialize_provisioning_shard`. It takes the existing non-cloneable Coordinator session and one absolute deadline, re-observes the current leader, catalog binding and per-shard progress, and permits a provider create only when a fresh `Commit` plan confirms the exact bound `Provisioning` operation and an unset bit. The exact canonical `pointer_key(shard)` and byte-for-byte `PublicationPointer::initial(shard)` bytes are derived internally; caller-supplied keys, bytes or provider tokens are not accepted. An unqualified `ConditionalObjectStore` is rejected before any provider mutation.

After one bounded `read_versioned`, an exact existing pointer proceeds without a write and a definitive absence permits exactly one `create_if_absent`. Any subsequent `Ok`, `Conflict` or `OutcomeUnknown` is followed by one fresh bounded versioned read, and only an exact decoded initial pointer permits the existing guarded etcd progress transaction through `confirm_inner`. A conflict with an absent pointer is a failure, never a second create; an unknown outcome with an absent or unreadable pointer stays `AmbiguousWrite`; a present noninitial, foreign, malformed or oversized pointer is `InvalidAuthority` and is never overwritten. A set bit or `Provisioned` lifecycle never authorizes pointer recreation or raw metadata repair. `finish_provisioning` remains the sole finalizer and continues to require the complete bitmap, every exact domain and every initial pointer.

Deterministic coverage is in `crates/quervant-distributed/src/control/tests/provisioning.rs`: `initialize_*` cases exercise the capability gate, absent/exact/invalid pointer images, read/corrupt/timeout/rejected-create faults, unknown and conflict reconciliation, exactly-one-create calls, stale/expired leadership, wrong operation binding, confirmed-bit/domain inconsistency and read-only replay after `Provisioned`. These fake-ObjectStore tests cover branches and call counts; they are not real-provider acceptance.

Real-boundary acceptance is `crates/quervant-distributed/tests/publication_etcd_rustfs.rs`, selected only through:

```sh
bash tests/distributed/run-publication.sh
```

The no-argument form is the mandatory combined entry point, and requires Rust/Cargo 1.98.1 and Linux x86_64. It installs the pinned official etcd v3.6.17 fixture into an owned temporary directory, exports `QUERVANT_D02_REAL_ETCD=1` and `QUERVANT_D03_REAL_ETCD=1`, resolves the pinned vendored `protoc` after `cargo fetch --locked`, and invokes `bash tests/rustfs/run-d04.sh --publication`. The optional `--integration-smoke` form uses the same service/toolchain checks and invokes `--publication-smoke`, which discovers every D04-I case and executes only R2. The RustFS runner retains its complete five-variable external-service contract (or its owned digest-pinned compose project), authenticated readiness, owned cleanup and existing modes. `--publication` runs the native target serially and propagates failure; a missing binary, partial environment, zero executable result or failed Cargo run is non-zero, never SKIP-success.

The target reuses the D04-B test-only policy builder and signed `Http` helper by module path. It creates fresh owned bucket/user/policy names and secrets with OS randomness, combines the Authority policy statements for the exact catalog cluster/index and one or two shard ordinals, verifies the attachment, and proves a positive scoped read/create. Root credentials are fixture-only for provisioning, independent QPUB/ETag and raw-etcd observations, deliberate missing/corrupt state and owned cleanup. The production operation receives only a bucket-root `S3ObjectStore` with `conditional_versioned_update` explicitly qualified; the canonical key is absolute and no shard prefix is applied. A forwarding wrapper counts versioned reads, ordinary gets, puts, strict creates, CAS and deletes and can hold, park or alter an acknowledgment only around the real call. Its one-shot pre-create pause signals arrival and waits for a bounded release before forwarding, so a parked call is never counted as a provider submission.

The real cases assert independently assembled initial QPUB bytes and root ETags, raw generation-1 progress/grant/recovery records and MVCC state, negative noninitial/foreign/malformed/oversized images with unchanged ETags, an unqualified adapter rejection before mutation, a confirmed bit with a missing pointer or raw domain, a lost create acknowledgment reconciled from the real object, and a crash window: the first Coordinator is dropped after an actual RustFS create and before etcd progress, its lease is revoked, and a newly elected successor converges from fresh observations without a second create. They additionally establish both pre-admission rejections (`InvalidLifecycle` before `Begin`, `OperationConflict` under a different bound operation) with zero provider reads/mutations; two initializers parked at independent absent-pointer pre-create boundaries after A's lease revocation, where exactly one strict RustFS create wins, B commits the single guarded progress transaction after its leader record and A never reports success; partial-domain completion where one independently seeded canonical domain per shard survives with every raw MVCC field unchanged while only the missing domain and bit are created; noninitial grant and recovery records, a confirmed shard with a root-deleted recovery record, and a restored noninitial recovery record under a new immutable MVCC revision, each rejected as `CorruptMetadata` without production repair; and a complete bitmap Finish that rejects a root-deleted pointer with `MissingAuthority` and a root-deleted recovery domain with `CorruptMetadata`, unchanged progress/domains/pointers/ETags and no receipt or provider mutation before the restored exact state provisions once. The runner sets an explicit bounded `RUST_MIN_STACK` for the combined orchestration future; this is a harness resource bound, not a product requirement or a weaker assertion.

Local success is fixture evidence for the pinned single-instance RustFS configuration and the two-shard initialization path only. As the historical D04-P2 qualification limit, that result did not establish arbitrary S3 endpoints, production credential provisioning, controlled restore, all 1024 shards under real-service latency, grant allocation or owner installation, generation publication or writer activation, or out-of-band pointer/metadata rollback resistance. D04-D grant allocation, D04-E owner installation and D04-G2 generation publication were separately delivered later and are documented above; the D04-H per-shard recovery-generation primitives were also delivered separately but do not provide complete disaster recovery, and D04-I activation and D14 rollback/GC remain future.

## D04-E operational owner installation

D04-E adds `Coordinator::install_owner<S: ConditionalObjectStore>(shard, grant_id, objects) -> ControlResult<OwnershipInstallation>`. It is a trusted, Coordinator-initiated control-plane operation, not a node-facing RPC. The method reads only `pointer_key(shard)` with one bounded versioned read (512-byte transfer limit), then takes a fresh pinned catalog/control anchor and admits only the exact latest durable grant for the current desired writer, incarnation, assignment revision and frozen schema/routing binding under the matching unleased `NORMAL` recovery gate at the pointer and allocation generation. The request's `grant_id` selects the durable record; it is never authorization by possession. Missing authority is `MissingAuthority`, malformed/foreign/closed/future-generation authority is `InvalidAuthority`, a superseded or no-longer-desired request is `StaleAssignment`, malformed durable records are `CorruptMetadata`, and counter exhaustion is `LimitExceeded`.

The pure `PublicationPointer::install_owner` transition remains the only construction path for the proposed successor. A matching complete owner is an exact replay (`Transition::Unchanged`) and returns the observed owner/revision with no CAS after all fresh admission checks. A changed transition encodes the canonical QPUB and submits at most one exact-token `compare_and_swap` on the originally observed provider token. A definitive preapplication `Rejected` maps through the existing provider error mapping. Every submitted outcome -- a provider-confirmed `Ok(())`, a definite conflict or `OutcomeUnknown`, a dropped/late future or a deadline after possible submission -- follows one reconciliation rule: at most one further bounded versioned read, and no success fallback from the provider acknowledgment. Exact requested ownership in a structurally valid pointer is reported only after one fresh pinned admission for the same shard/grant/generation within the absolute and local-proof deadlines, and its returned owner is compared with the exact attempted owner. A higher observed owner is `StaleAssignment`; a same-epoch mismatch, wrong state/generation or invalid pointer is `InvalidAuthority`; a definite conflict with an unchanged base is `Conflict`; an unchanged base after an applied or unknown outcome, missing/unreadable follow-up or insufficient confirmation time is `AmbiguousWrite`; a fresh admission that proves grant/assignment supersession is `StaleAssignment` and a replaced leader is `NotLeader`; definitive `CorruptMetadata`, `MissingAuthority` and `InvalidAuthority` are retained. At the finisher, a submitted success that observes the absolute deadline or local proof expired before return is `AmbiguousWrite` with no retained session, while an expired pre-submission exact replay remains `Deadline`; a tagged submitted error keeps its definitive typed outcome and is never rewritten as `Deadline`. A late response is never treated as confirmation, and no path creates, deletes, blind-overwrites, refreshes a second token, writes etcd, publishes a generation, enters recovery or activates a writer.

`OwnershipInstallation` is exported from `control::types`/`control::mod` with private `InstalledOwner` and observed `PointerRevision` fields and read-only getters. It reports observed ownership only; it is not an activation token and does not prove that the same invocation performed the CAS. Provider tokens and replacement bytes stay private to the Coordinator.

Deterministic coverage lives in `crates/quervant-distributed/src/control/tests/allocation.rs` under `installation_*`. T1–T8 exercise initial and higher-epoch installs with a full committed descriptor, exact replay and same-epoch conflict, superseded grants/changed assignment/incarnation/frozen binding/unprovisioned index, missing/malformed/foreign/oversized/closed/future-generation authority and counters, leadership loss before admission and after submission, applied-`Ok(())` confirmation with unreadable/leader-revoked/superseded/higher-owner outcomes, both CAS orders through two actual Coordinator installations, conflict/unknown/lost-ack/cancellation-before-and-after-submission, and adapter/shard qualification. Dedicated finisher cases supply a real fake-backed observed installation and exercise the production installation finisher with an injected deadline: an expired submitted success is `AmbiguousWrite` with no session, an expired pre-submission exact replay is `Deadline` with no session, a live submitted success retains the session and observed owner/revision, and tagged submitted errors keep their type after expiry. A forwarding `GuardedObjectStore` around the fake provider counts submissions and holds one-shot pre-CAS/post-CAS boundaries; it never implements a competing CAS or writes the competing pointer. These fake tests cover branches and counts and are not real-provider acceptance.

The public-only `tests/publication_contract.rs` test proves the exported result type and the approved method signature without constructing private state.

Real-boundary cases R1–R4 live in `tests/publication_etcd_rustfs.rs` and run through the existing combined runner:

```sh
bash tests/distributed/run-publication.sh
```

R1 provisions, allocates, installs and replays against real etcd and pinned RustFS, asserting independently assembled QPUB bytes, root-observed ETags, the exact grant, a seeded complete committed descriptor and unchanged raw etcd records with no replay CAS. It then installs a real higher-epoch successor over that committed pointer through one scoped-store CAS and verifies the complete committed generation, manifest descriptor, publication ID and intent descriptor survive byte-for-byte with unchanged etcd. R2 exercises both provider CAS orders through two actual Coordinator contender installations and one-shot pre-CAS pauses. It requires the raw etcd record map to be unchanged while the old invocation is parked before its CAS, takes a fresh raw etcd baseline after election, writer reassignment and successor-grant setup, and requires raw records to be byte-identical across each contender release and each successful installation. Each store's real CAS and versioned-read counts are asserted with zero create/put/delete, and every successful CAS must change the independently assembled QPUB bytes and the root-observed ETag (revisions 2 then 3 old-first, revision 2 successor-first). An installed successor makes the old exact-token CAS conflict and remain stale with final bytes/ETag and raw etcd unchanged, while the old-first CAS may serialize first and still cannot report success after leadership replacement. R3 supersedes the latest grant, changes the node incarnation and revokes leadership at controlled boundaries; an already submitted request's CAS may apply but the invocation returns `NotLeader` under the replaced leader, while a later fresh-token stale attempt is rejected with no CAS. R4 forwards the real CAS then suppresses its acknowledgment, drops the waiting future or returns `Ok(())` with an unreadable reconciliation. Dropping a waiting invocation abandons its local proof and cannot reconcile itself; a later fresh Coordinator invocation can observe and confirm the owner under current admission. The injected read fault returns before adapter forwarding, so that attempt is not provider evidence; R4 confirms the applied bytes independently with root credentials. Ambiguous outcomes remain `AmbiguousWrite`, no duplicate CAS is submitted, and the read-only confirmation leaves the final bytes/ETag and raw etcd unchanged. Root credentials remain fixture-only for provisioning, independent bytes/ETag and raw-etcd observations, deliberate seeding and owned cleanup; the production operation receives only the scoped Authority `S3ObjectStore`.

Local success qualifies the pinned single-instance RustFS fixture and the exercised etcd topology only. It does not prove arbitrary S3 providers, multi-node provider behavior, D04-G publication history, D04-H controlled recovery-gate evolution, D05 writer activation or D14 rollback/GC safety. The affected-package coverage command remains `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`.

## D04-F core external publication preparation

D04-F adds a cluster-neutral core seam for an externally authorized Publication Authority. It does not change the standalone `RemoteIndexWriter`, the remote `index/CURRENT`, the local `CurrentPointer` v1 codec, or any segment, binary manifest or mutation-state byte.

`quervant-core::remote` now exports:

- `RemoteGeneration` (positive generation plus exact manifest `ContentDescriptor`), `RemoteBaseGeneration::{Empty, Committed}`, `PreparedGeneration`, and `PreparationOutcome::{NoChange, Prepared}`. The external manifest key is derived internally as `index/manifests/g-<16 lowercase hex generation>-<64 lowercase hex SHA-256>.manifest` under the caller's data prefix; no caller-supplied manifest path is accepted.
- `ExternalPublicationWriter::open_from_base` with guarded `insert`, `apply`, `apply_batch`, query-mutation, `flush`, `refresh`, `reader`, `pin`, `prepare_commit`, `confirm_publication`, `confirmed_base` and `close`. It never writes a remote pointer, never lists storage, never deletes and never infers `Empty` from a missing authority pointer.
- `verify_remote_generation` and `ExternalGenerationReader::open_exact`, which independently verify and materialize exactly one caller-selected generation using the existing bounded transfer, verified `SegmentCache`, `Manifest::decode`, schema/feature/sidecar checks and `Index::open_with_limits`.

Preparation is bounded: a preflight validates the decoded manifest, the expected codec schema, every canonical descriptor-derived segment/sidecar key, every per-segment and aggregate snapshot bound, the mutation-state sidecar bound, the checked temporary-disk total (segments plus manifest plus sidecar plus the local `CURRENT` ceiling, refusing overflow), the pinned-segment cache capacity and the capability-dependent read-back transfer limits **before the first external PUT, GET or HEAD**. The transfer limits are per object and inclusive at equality: every declared segment must fit the verified cache's per-object response ceiling, and when the store does not advertise range reads the manifest, optional mutation-state sidecar and every segment must each fit the aggregate response ceiling. That no-range comparison is never a sum of objects, and it does not apply when range reads are advertised because large objects are then transferred in bounded chunks. An over-budget or overflowing candidate is rejected with `IndexError::ResourceLimit`, performs zero remote operations, leaves any remote pointer untouched and remains `RecoveryRequired` because its local commit already advanced. An exact-at-limit candidate is admitted. Each segment and sidecar is then read and length/digest verified immediately before its own create-if-absent upload, and the manifest is uploaded last. No whole generation is retained. A `Created` or `AlreadyPresent` acknowledgment is the storage-side exact-content verification under the ObjectStore contract, which requires the adapter to verify length and digest before acknowledging creation; an occupied key with different bytes is a typed conflict and is never overwritten.

A storage acknowledgment alone is not sufficient to report `Prepared`. After the immutable uploads succeed, preparation independently reads the exact uploaded manifest, sidecar and segments back from the store and materializes them through the same bounded transfer, canonical-reference checks, verified `SegmentCache`, local `CURRENT` v1 installation and `Index::open_with_limits` validation used by `verify_remote_generation`. Only that successful read-back returns `Prepared`. Any read-back error, integrity/length mismatch or cancellation leaves the already-advanced writer in `RecoveryRequired` and never creates a pointer, performs a HEAD probe or rebases implicitly; the writer must be closed and reopened from a newly externally validated base.

The external lifecycle is fail-closed. A `NoChange` preparation performs no local commit, no object write and no remote request. Once a local commit advances, the writer is synchronously recovery-required before the first await, so a dropped preparation future cannot leave a reusable advanced writer. One prepared candidate blocks every further local operation (`IndexError::PublicationPending`); only an exact base-plus-candidate confirmation resumes local use, while a mismatched confirmation poisons the writer. Local confirmation is a local transition only: it is not historical proof of publication and not continuing distributed write admission.

Every exclusively created external workspace is owned by the handle that created it. The guard removes only that exact child directory, never the shared workspace root or a pre-existing path, and it is released on ordinary drop, `close`, an initial-open error, a materialization error and future cancellation after the index, pins and cache handles are dropped first. Process crashes and operating-system refusal to delete are outside a Rust `Drop` guarantee.

Service-free acceptance lives in `crates/quervant-core/tests/d04_external_publication.rs`. A thin operation-recording/fault-injecting `ObjectStore` wrapper over `FakeObjectStore` delays, gates or truncates external I/O and records keys, but never fakes indexing, codecs or decoding. The T1–T9 cases cover: explicit base selection and exact hydration with no substitution; `NoChange` and accepted replay; pending-state blocking and mismatch poisoning; dropped preparation after local commit, upload error, key conflict and corrupt local candidate bytes; independent verification plus cold exact open; malformed schema, unsupported feature, segment metadata and corrupt sidecar failures; noncanonical segment/sidecar references rejected before dependency fetch; missing/partial/corrupt objects; exact and one-over limits including checked-add overflow, cache capacity and no-range oversize; competing same-generation candidates with distinct digest-addressed manifests, identical-byte reuse and untouched `authority/CURRENT` and `index/CURRENT`; and standalone first/second/no-op commit, conflict behavior and byte-for-byte local CURRENT v1. The F1 cases additionally prove that every exclusively created writer, exact-reader and verifier child is owned: ordinary drop, `close`, `close`/drop while pending, an initial-open error, a parked manifest read, a parked partially materialized segment read, and a future dropped before its first poll all remove only that child, a retained snapshot still answers in memory, and a sibling sentinel plus a deliberately pre-existing collision directory survive. The F2 cases prove preparation's read-back boundary: `Prepared` is returned only after bounded GETs of the exact digest-addressed manifest and every declared sidecar/segment, an injected manifest error or truncated segment/sidecar after successful PUTs is a typed storage/integrity failure that poisons the writer (a later independent verifier may succeed, but the writer still needs close and a newly validated base), and dropping preparation while parked at the first read-back GET leaves `RecoveryRequired` with no pointer action. The F1 preparation-budget cases build a deterministic two-segment candidate with a real mutation-state sidecar and prove, with independent literal size arithmetic, that a temporary-disk capacity or cache capacity one byte below the decoded requirement is rejected as `ResourceLimit` with zero remote PUT/GET/HEAD/DELETE and no pointer change while the writer is `RecoveryRequired`, and that exact-at-limit capacities still reach `Prepared` only after the read-back and open as the literal expected live/deleted keys. Additional F1 cases prove the read-back transfer admission: a cache per-object response ceiling one byte below the largest real segment is rejected before the first remote operation with the exact typed limit and zero PUT/GET/HEAD/DELETE, while equality is admitted and still performs the exact manifest/sidecar/segment read-back before an exact reopen answers the expected documents. Without range reads, a manifest, sidecar (using a deterministic single-segment fixture whose sidecar exceeds its manifest) or segment one byte over the aggregate response ceiling is likewise rejected per object before the first remote operation with the exact typed limit, untouched `authority/CURRENT`, no `index/CURRENT` and a `RecoveryRequired` writer. A no-range ceiling exactly equal to the largest declared object is admitted through exact whole-object read-back and reopen, and a range-capable store admits a segment larger than the aggregate ceiling through multiple bounded range GETs before the same exact read-back and reopen. Expected document keys, literal remote key strings, pointer bytes and file existence are independent oracles derived from the fixture input and the documented addressing convention.

Real-boundary cases are `#[cfg(feature = "s3")]` `#[ignore]` tests in the same target: R1 verifies and cold-opens an exact prepared generation and requires a wrong descriptor to fail while the good generation exists; R2 prepares two candidates for the same successor generation, reads both literal distinct digest-addressed manifest objects, and proves the seeded `authority/CURRENT` sentinel and remote `index/CURRENT` are untouched. R3 is the existing `pr13_remote` standalone suite, rerun on the same service after the shared-helper extraction. Root fixture credentials validate behavior, not provider IAM; D04-B owns IAM qualification.

The complete `bash tests/rustfs/run-d04.sh` run executes the existing D04-A and D04-B objectstore targets, then the D04-F core target and the standalone remote target, serially against the same owned-or-supplied service. A focused development mode runs only one positive real core case:

```sh
bash tests/rustfs/run-d04.sh --core-preparation-smoke
```

The smoke mode discovers the named executable case, fails on a missing runtime, unhealthy service, missing target or failing test, and never reports a passing skip. `--include-ignored` coverage is not a substitute for either mode.

D04-F routes standalone hydration and external preparation through the same bounded materialization helper, so `TransferStats` now counts the manifest and mutation-state sidecar GETs in addition to segment GETs. The affected real RustFS provider pairs are therefore `3→3, 4→4, 3→3` (one manifest, one sidecar and one, two and one segments respectively); repeated queries still add zero provider GETs. This is test-accounting wording for current behavior, not a change to any historical measurement.

A second focused development mode runs the whole `pr15g_b_rustfs` target after requiring the PERF-07-E/F/H cases, so the exact cold-transfer totals are reproducible locally:

```sh
bash tests/rustfs/run-d04.sh --standalone-counter-regression
```

It does not add an automatic CI trigger; the hosted `rustfs` job already executes that target once in its separate core-remote step.

D04-F does not implement operational distributed publication: authority `CURRENT`, publication intent/history, admission, CAS and historical reconciliation were subsequently delivered by D04-G2 and are documented below; Search Node activation, distributed mutation admission and destructive GC remain later D04/D05/D06/D14 work. Local confirmation is not a durable acknowledgment.

## D04-G1 durable publication metadata

D04-G1 adds the immutable QINT v1 publication-intent and QHIS v1 generation-history records, bounded strict create/confirm helpers, one bounded coherent `CURRENT` observation with validated committed-intent proof, generation preservation and a read-only reconciliation engine. The public surface is `quervant_distributed::publication::{PublishAttempt, PublicationIntent, PublicationHistory, MetadataError, AuthorityObservation, ReconcileOutcome, create_or_confirm_intent, read_authority_observation, preserve_current_history, reconcile_attempt}`, re-exported from `publication/mod.rs`. `PublicationHistory` remains a public codec value, but there is deliberately no public history-write helper: a QHIS record can only be created from a validated observation of the store that receives it.

`PublishAttempt` binds the exact shard, recovery generation, grant, expected pointer revision, remote base, candidate generation/manifest and publication identity; `PublicationIntent` adds the actual installed owner and is the only value that derives the exact committed `CommittedGeneration` (its intent descriptor is the SHA-256 descriptor of the exact QINT bytes). The scoped identity is `(shard, candidate generation, PublicationId)`; the same identity with different complete bytes is `IdentityConflict`, never a replacement. QINT is exactly 206 bytes for an empty base and 255 for a committed base; QHIS is exactly 174 bytes. Both use the audited RustCrypto `sha2` crate, reject inputs above the approved 512-byte cap before parsing and require exact length, canonical tags and a domain-separated checksum. Constructing these values performs no admission, no authentication and no durable publication.

`create_or_confirm_intent` derives the canonical key and descriptor internally, requires `conditional_versioned_update` before I/O, submits at most one `create_if_absent` with `TransferLimits::new(512)` and then performs one bounded exact-key read. An applied, conflicting or unknown create confirms only when those bytes are the identical canonical record; different valid bytes under the same scoped key are an identity conflict; corrupt or oversized bytes fail closed; an unknown outcome without a readable object remains unknown. The helper never puts, compare-and-swap, deletes, lists or retries implicitly, and a deadline exhausted before submission submits nothing while a deadline after possible submission remains unknown. The private QHIS create/confirm path applies the same single-create/single-confirm rule but is reachable only through preservation.

`read_authority_observation` performs one bounded `read_versioned` of `pointer_key(shard)` and returns the decoded QPUB plus that read's `ObjectVersion`. When a committed generation is present it reads the exact generation/publication intent key, checks the 512-byte bound, canonical QINT decode, exact intention descriptor, derived committed equality, `expected_revision + 1 <= observed revision`, and `intent.recovery_generation <= pointer.recovery_generation`. A publication advances the pointer by exactly one revision and preserves `Normal`, the recovery generation and the installed owner, so when the intent's checked publication revision equals the observed revision the observation must additionally see `Normal`, `pointer.recovery_generation == intent.recovery_generation` and `pointer.owner == Some(intent.owner)`; any deviation is `InconsistentAuthority` and yields no confirmed-commit proof. When the observed revision is strictly later in the same recovery generation the only legal explanation is a preserved-descriptor owner installation, so the observation requires `Normal` and an installed owner whose epoch is strictly greater than the intent owner's; an absent, regressed, conflicting or unchanged owner is `InconsistentAuthority`. A later recovery generation may change state and owner while preserving the exact committed descriptor, nor does any cross-generation owner equality apply; the observed revision must nevertheless contain every transition that generation gap requires. The checked floors are: a later recovery generation needs at least `published + 2d - 1` revisions in `Recovering`, `published + 2d` in `Normal` with no owner and `published + 2d + 1` in `Normal` with an owner, where `published = intent.expected_revision + 1` and `d` is the recovery-generation distance. Every commit above generation one additionally reads its exact `generation - 1` QHIS and the QINT bound by that record's publication identity, requires the successor's committed base generation and manifest to equal the predecessor descriptor exactly, and requires the successor's expected revision to contain every transition that separates the predecessor's publication revision from the successor's: equal complete owners need `successor.expected_revision >= predecessor.expected_revision + 1`, a strictly higher successor owner epoch needs one extra revision for the owner installation, and `d > 0` crossed recovery generations need `predecessor.expected_revision + 1 + 2d + 1`. A lower successor owner epoch, an equal epoch with a different complete owner or a recovery regression is `InconsistentAuthority`, and every floor computation uses checked arithmetic. The predecessor proof is one hop and nonrecursive for both current and historical commits; generation one requires an empty base and performs no extra read. `AuthorityObservation` has private fields, no public constructor and read-only `shard`/`pointer`/`version` accessors. `preserve_current_history` returns `None` with zero writes when the input `CURRENT` has no committed generation. Otherwise it re-observes the supplied target store with a fresh bounded observation before any create and requires that store's validated complete `CommittedGeneration` (generation, manifest, publication identity and intent descriptor) to equal the input observation's verified descriptor; a valid empty or different target `CURRENT` is `InconsistentAuthority`, and `MissingAuthority`, `MissingMetadata`, `CorruptRecord`, `RecordTooLarge`, `Deadline`, `UnsupportedStore` and provider failures propagate unchanged. Only then is the exact generation-indexed QHIS record created or confirmed. The extra observation costs one more coherent `CURRENT` read plus its required immutable-record reads, provider tokens are deliberately not compared across reads, and no G1 path writes `CURRENT` inside preservation.

`reconcile_attempt` is a trusted read-only primitive, not an authorized node endpoint. It observes `CURRENT`, reads the original intent key (absent is admissible; a valid different record is `IdentityConflict`) and then applies this fixed outcome table:

| observed generation | revision vs. original | target record | outcome |
|---|---|---|---|
| below (including empty) | greater | exact or absent staged intent/manifest ignored | `Rejected` |
| below (including empty) | equal | exact or absent staged intent/manifest ignored | `OutcomeUnknown` |
| below (including empty) | lower | exact or absent staged intent/manifest ignored | `InconsistentAuthority` |
| equal | any | exact current committed + bound intent | `CommittedCurrent` |
| equal | any | different valid winner + bound intent | `Conflict { winner }` |
| above | any | exact QHIS + bound intent | `CommittedHistorical` |
| above | any | different valid QHIS + bound intent | `Conflict { winner }` |
| above | any | missing/corrupt history or intent | error (never success/rejection) |

Before the table, a valid original-intent record under the same scoped key with different complete bytes is `IdentityConflict` in every row, and corrupt or oversized required bytes are an error. A recovery-generation or owner-epoch regression is `InconsistentAuthority`. Intent-only and staged-manifest states never confirm and never change the revision-fencing rule. A historical winner above generation one must also prove its own immediate predecessor QHIS, bound QINT, exact base and chronology through the same one-hop rule as a current commit. The historical proof also requires the observed revision to contain every intervening generation publication, every crossed recovery barrier pair and the state-dependent owner installation, while still keeping complete-owner equality only within one recovery generation; these bounds use checked arithmetic and read no intervening intent or history. Missing `CURRENT` is `MissingAuthority`; missing required intent/history is `MissingMetadata`; corrupt bytes are `CorruptRecord`; a malformed contradictory image is `InconsistentAuthority`. Every call is read-only: no history creation, `CURRENT` mutation, compare-and-swap, grant check, admission, activation or deletion.

Deterministic native acceptance:

- `crates/quervant-distributed/src/publication/metadata_tests.rs` covers T1 (independent golden field assembly, empty/committed base, exact lengths, maximum legal numerics), T2 (invalid successors/grants/owners plus every prefix truncation, trailing byte, changed magic/version/reserved/base tag/algorithm/zero fields, checksum corruption, wrong shard and 513-byte input, with no storage I/O for rejected input), T3 (intent absent create, identical confirmation, different valid same-key record, corrupt stored record, unqualified store; history created and identically confirmed only through `preserve_current_history`, with a distinct-`PublicationId` fixture switching `CURRENT` to a different validated commit that must conflict at the occupied QHIS key without overwriting it), T4 (before-write rejection, applied-then-lost acknowledgment, unknown/absent, unknown/unreadable, applied-but-absent and conflict-but-absent inconsistency, expired deadline before submission, cancellation before and after possible submission), T5 (initial `CURRENT` preserves nothing without an extra target read; owner/recovery transitions preserve one identical QHIS and staged candidates cannot enter preservation; a two-store fixture proves cross-store preservation creates nothing and propagates the typed target read error, while same-store preservation and later owner/recovery pointers retaining the exact commit succeed), T6 (missing/corrupt intent, foreign shard, changed pointer bytes, descriptor/derivation/revision/recovery mismatches, three same-revision regressions — different complete installed owner behind the identical committed descriptor, recovery-generation-2 `Normal` images without the intent's generation, and a `Recovering` image at the matching recovery generation — plus four later-same-recovery-owner regressions (unchanged owner, lower owner epoch, different owner at equal epoch and an ownerless recovery-generation-2 image), each requiring `InconsistentAuthority` from both `read_authority_observation` and `reconcile_attempt` with no history record and zero guarded create/put/swap/delete calls; legal strictly-higher-owner and recovery-generation-2 `Normal` publications as positive controls; and checked later-recovery floors one below and exactly at every `Recovering`, ownerless-`Normal` and owner-installed-`Normal` minimum, including a two-barrier `Recovering` case that isolates the check and an overflowing barrier computation), T7 (exact current and later historical positives; identical manifest under another publication ID conflicts with the exact winner and the same scoped identity with changed owner is an `IdentityConflict`), T8 (different winner conflict; current generation two with intact, missing, corrupt, alternative-base, late-revision, later-recovery and owner-order predecessor proof; a zero-gap owner change where the predecessor publishes at revision 3 under epoch 1 and the successor is bound to epoch 2 but expects revision 3, rejected from both the current observation and the historical branch of a valid third generation; the legal boundary that installs epoch 2 at revision 4, admits the successor at 4 and keeps confirming both historical generations; historical generation-distance and later-recovery revision floors with an exact positive and a short counterexample; checked predecessor and later-recovery arithmetic overflow; generation-three historical fixture where breaking the generation-one QHIS or QINT fails both generation-one and generation-two historical branches while the current third generation stays valid; missing/corrupt history and winner intent; history binding; impossible historical chronology on a three-generation fixture) and T9 (equal revision unknown, greater revision rejected, lower-revision and owner/recovery regression inconsistency, empty-generation states, later conflict signals do not retroactively confirm). A forwarding guard store counts every get/versioned read/create/put/swap/delete and parks one-shot pre/post-create boundaries; assertions use stored bytes and provider call counts independently of the production branching code.
- `crates/quervant-distributed/tests/publication_contract.rs` exercises the same public surface with real `FakeObjectStore` state and asserts exact canonical bytes, `CommittedCurrent`/`CommittedHistorical` outcomes, identity conflicts and byte-for-byte unchanged `CURRENT` with no put or delete.

Run with Rust 1.98.1 and the pinned vendored `protoc`:

```sh
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --all-features --lib metadata_
cargo test --locked -p quervant-distributed --all-features --test publication_contract
```

Real-boundary acceptance lives in `crates/quervant-distributed/tests/publication_metadata_rustfs.rs` and is selected only through the D04 runner. It reuses the existing `tests/support/publication.rs` owned bucket plus scoped Authority `S3ObjectStore` fixture; root credentials are test-only for provisioning, QPUB/history seeding, deliberate corruption and independent bytes/ETag reads. Seeded `CURRENT` values are test state setup built with the existing pure transitions; G1 never writes `CURRENT`.

```sh
bash tests/rustfs/run-d04.sh --metadata-smoke   # D04-G1 R1 only (development)
bash tests/rustfs/run-d04.sh                    # complete D04 acceptance
```

R1 creates the exact QINT record through the scoped Authority, verifies root bytes and ETag, confirms it without changing the ETag and rejects different content without overwriting while `CURRENT` is still absent. It then fixture-seeds the legal first-generation `CURRENT`, preserves the QHIS from a validated observation, confirms the identical record without changing its ETag, and rejects a different valid history for the same shard and generation by creating a distinct-`PublicationId` QINT, fixture-seeding its legal first-generation `CURRENT`, observing it and requiring `IdentityConflict` at the occupied key. Every G1 call is followed by root checks that the original QHIS bytes/ETag and the seeded `CURRENT` bytes/ETag are unchanged. R2 forwards a real strict create through a counting wrapper that suppresses the acknowledgment and requires confirmation from the exact stored bytes, then shows an unknown outcome without a provider submission never confirms and leaves no object. R3 seeds exact `CURRENT` states with root, preserves the predecessor, preserves the identical record across an owner transition, reconciles exact current and later historical attempts, then — with the restored first-generation `CURRENT` — requires an absent-intent current-generation challenger with a distinct publication identity to conflict with the exact winner and a same-scoped-key attempt with a changed valid owner to be an `IdentityConflict`, root-checking unchanged `CURRENT` bytes/ETag and unchanged original-intent bytes/ETag after each G1 call. It then seeds a bound epoch-2 generation-one QINT published at revision 3 under epoch 1 and a later same-recovery epoch-2 owner installation at revision 4; observation and reconciliation must both return `InconsistentAuthority`, with root-verified unchanged `CURRENT` bytes/ETag and unchanged new QINT bytes/ETag, before the original first-generation pointer is root-restored and the successor phase runs. R4 has two explicit fixture phases. It first creates the generation-one QINT, fixture-seeds its legal first-generation `CURRENT`, preserves the first-generation QHIS through a validated observation and only then creates the generation-two intent and root-seeds generation-two `CURRENT`. With generation two current, it deletes and corrupts the generation-one QHIS and the bound QINT in turn, requiring the generation-two observation and reconciliation to fail with `MissingMetadata` or `CorruptRecord`, restores the exact bytes and confirms again; it root-replaces the generation-one QHIS with the matching history of a separate valid generation-one QINT whose different manifest contradicts the generation-two base and requires `InconsistentAuthority`; it preserves the prior current-intent corruption, missing-current-intent and same-scoped-identity assertions. It then adds the zero-gap owner-change counterexample: a distinct generation-two QINT bound to epoch 2 with expected revision 3 and the exact first manifest base, plus a fixture-only generation-two `CURRENT` built by pure transitions that installs epoch 2 first, publishes the first descriptor under it at revision 3 and the new second descriptor at revision 4. Observation and reconciliation must return `InconsistentAuthority` with zero G1 put/CAS/delete and root-observed unchanged `CURRENT` and new-QINT bytes/ETag. The original generation-two pointer is root-restored and the intact current/historical results are rechecked. Finally it preserves the intact generation-two QHIS, creates the generation-three QINT and root-seeds generation-three `CURRENT`. Missing or corrupt generation-one QHIS or QINT then fails historical generation-one reconciliation through an absent-intent challenger and historical generation-two reconciliation through the missing predecessor proof, while generation-three observation and current reconciliation stay valid. Each record is restored and the intact historical/current positives return. Every required case fails closed, no G1 put/CAS/delete occurs while `CURRENT` bytes/ETag stay unchanged, and root credentials remain fixture-only for provisioning, QPUB/history seeding, deliberate corruption, independent bytes/ETag reads and owned cleanup. The runner resolves and checks the pinned vendored `protoc` (`libprotoc 31.1`) before the Distributed target, verifies every named case is discoverable, runs the whole target serially exactly once in the complete run and treats a missing case or failed Cargo result as non-zero. `tests/qa/test_workflow.py` asserts this discovery/execution contract and that no new CI job or trigger appears.

## D04-G2 fenced generation publication

D04-G2 composes the delivered G1 metadata primitives into the operational publication path. The public surface is `quervant_distributed::publication::{NodeEnrollment, PublicationCaller, CallerError, PublicationVerifier, PublishError, AdmissionFailure, canonical_data_prefix}` plus `control::Coordinator::{publish_generation, reconcile_publication}`; the trusted `recover_publication` entry point is crate-internal. No transport, RPC, service wiring or activation is added.

`PublicationCaller` is sealed: it has private fields and exactly two forms, and both constructors are crate-internal. The node form is minted only inside the crate by `PublicationCaller::node(&Principal, &NodeEnrollment)` from a D01-authenticated principal whose role is `SearchNode` and whose identifier matches a trusted enrolment binding to one exact node/incarnation; `NodeEnrollment::new` is likewise crate-internal. `Principal` has no public constructor, so no request field, grant identifier, etcd row or certificate subject can mint a caller, and an external API consumer cannot pair a principal with an arbitrary node/incarnation binding. The recovery form is minted only by the crate's trusted control-plane `recover_publication` path. Production node issuance stays closed until D05 supplies durable incarnation enrolment; there is no public arbitrary-node constructor, replacement factory or test-only forgeable production constructor.

`Coordinator::publish_generation` requires the local leader proof and, in order: a fresh pinned catalog/control admission that reuses the D04-E installed-owner checks and additionally requires the `Provisioned` lifecycle and an exact sealed-caller node/incarnation match; a coherent G1 `CURRENT` observation, so a caller outside the admitted incarnation is denied before any authority metadata is read; exact observed state/generation/owner/revision/committed-base agreement with the request; the pinned catalog schema descriptor matching the frozen version/hash and reconstructing through `SchemaDescriptor::to_schema`; independent core `verify_remote_generation` on the canonical shard `data` prefix with trusted `IndexLimits`/`RemoteConfig` bounds; `preserve_current_history` for a committed predecessor; one `create_or_confirm_intent`; a repeated fresh pinned admission plus local leader/lease and deadline re-check; and exactly one `compare_and_swap` bound to the originally observed `ObjectVersion`. It never rebases, refreshes the token, retries the swap, deletes, claims, writes etcd, activates a writer or interprets a future recovery generation. An already committed target is never re-submitted: only the G1 oracle decides whether it is current, historical, a different winner, fenced or unknown, and that shortcut first requires the exact canonical persisted QINT and, for a node caller, the persisted owner before any G1 outcome access.

Every submitted outcome, including a provider `Ok(())`, is followed by one bounded read-only `reconcile_attempt`. Structural evidence remains definitive; transport, deadline, absent-observation and uncertain outcomes are reported as `PublishError::OutcomeUnknown`, never as a rejection. `reconcile_publication` accepts the complete original intent and requires either the intent's own authenticated node/incarnation or the internal recovery form. Before any `CURRENT` or history access it derives the exact canonical QINT key from the supplied shard, checked committed generation and publication identity, performs one bounded exact-key read and requires canonical re-encoding plus complete equality with the supplied intent; a node caller must also match the persisted owner node/incarnation before any other persisted field is compared. Absence is an unknown outcome with no winner, a foreign persisted owner is `NotAuthorized(NotEnrolled)`, same-owner different complete bytes are an `IdentityConflict`, and malformed, oversized or unavailable records retain their typed errors. Only an exact match enters the G1 oracle with no latest-grant, owner, eligibility or leadership admission. No path accepts a caller-supplied pointer image, object key, owner as proof or storage token.

Deterministic acceptance lives in `crates/quervant-distributed/src/control/tests/publication_g2.rs`, `crates/quervant-distributed/src/publication/publish_tests.rs` and the existing D04-G1 suites. The publication rig drives the real Coordinator driver over the independent in-memory MVCC model and a counting/fault-injecting forwarding store that also carries a real `ExternalPublicationWriter` prepared generation:

- T1: a valid node caller publishes; the recovery form, wrong node, wrong incarnation and role/enrolment failures are refused before any provider write or etcd write.
- T2: a valid first generation plus missing allocation, mismatched allocation/gate generation, non-`Provisioned` lifecycle, stale grant, stale incarnation, owner mismatch, revision mismatch, base mismatch, stale leader and zero/overflow successor, each rejected with no create and no CAS; a foreign node and a wrong incarnation on an otherwise admissible later generation are denied before any `CURRENT`, intent or history GET/versioned read/HEAD and with no mutation, including when the bound predecessor history is malformed; the admitted caller does surface that corruption as a typed metadata error; semantic rejections retain the leader proof while `NotLeader` abandons it; an unqualified adapter is refused before I/O.
- T3: a parked exact-token publication is fenced by a real takeover in a fixed interleaving; the final pointer is the takeover's and the invocation never retries or rebases.
- T4: a real prepared candidate verifies; missing segment, corrupt manifest, non-canonical manifest placement, wrong schema, exact-at-limit and one-over-limit manifest bounds all fail before metadata and CAS.
- T5: generation one creates only its intent; generation two preserves the exact QHIS before its intent and CAS; conflicting history, an unconfirmed history create and a conflicting intent block the CAS; cancellation before the intent create and before the CAS never advances `CURRENT`.
- T6: an applied CAS with a lost acknowledgment confirms from the exact read-only proof; a submission that did not apply stays unknown at the unchanged revision; an unreadable post-submission reconciliation is unknown; a previously persisted rival intent under the same generation is a conflict with no new CAS, while an unpersisted rival under an already committed generation is unknown with no CAS and no winner disclosure.
- T7: re-submitting an original attempt after a later generation proves historical success with zero writes; missing and corrupt history are errors; a complete `CURRENT` that merely claims a higher generation without its bound intent is not a committed outcome.
- T8: a stale original incarnation reconciles its own persisted intent read-only after takeover; a foreign node is unauthorized; the internal recovery path succeeds; authorized reconciliation of inaccessible history is a typed error; absent same-node, foreign-owner, same-owner-different-intent, corrupt and unavailable persisted-intent cases return unknown or their typed errors with only the scoped exact QINT GET, no `CURRENT`/history read, no winner disclosure and no write; none of these write metadata, CAS, delete or change etcd.

The crate-internal real-boundary cases live in `crates/quervant-distributed/src/control/tests/publication_g2_real.rs` and are selected only through the D04 runner. They are in-crate because the sealed caller cannot be minted from an external integration-test crate. They reuse the existing owned three-member etcd fixture, the owned bucket plus scoped Authority `S3ObjectStore`, and the forwarding fault wrapper; root credentials are test-only for provisioning, candidate uploads, deliberate corruption and independent byte/ETag/etcd observations. R1 prepares real core generations and publishes generations one and two, asserting exact QINT/QHIS/QPUB bytes, a changing root-observed pointer ETag, one CAS per generation, no deletes and no etcd writes. R2 parks the real CAS around an actual owner takeover and models a closed-gate pointer/gate state in both orders, requiring exactly one publication CAS and no stale overwrite. R3 injects an applied-lost CAS acknowledgment, an unknown non-applied submission and an unreadable post-submission reconciliation, then proves historical success after a subsequent generation with root-observed intent/history, a foreign-node denial and a typed inaccessible-history error. It also submits an otherwise admissible generation-three attempt through a caller outside the admitted node/incarnation and requires `NotAdmitted(Incarnation)` before every scoped GET, versioned read, HEAD, PUT, create, CAS or delete, with unchanged root-observed `CURRENT` bytes/ETag and raw etcd image. It additionally presents a same-node intent with a distinct publication ID after the real later generation whose exact QINT root credentials confirm absent; the result is unknown with no winner, only the scoped exact QINT read, no `CURRENT`/history read, no scoped mutation and unchanged root-observed `CURRENT` bytes/ETag and raw etcd image. R4 corrupts and then removes a real segment on RustFS and requires rejection before any intent create, CAS or pointer change.

```sh
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --all-features --lib publication_g2_
cargo test --locked -p quervant-distributed --all-features --test publication_contract
cargo test --locked -p quervant-distributed --all-features --doc
bash tests/distributed/run-publication.sh
```

The combined runner installs pinned etcd 3.6.17, resolves and checks the pinned vendored `protoc` (`libprotoc 31.1`), and runs the existing D04-P2/D/E integration target and then the D04-G2 lib cases serially against the same owned RustFS service. It verifies every named G2 case is discoverable and treats a missing case, a missing prerequisite or a failed Cargo result as non-zero; it does not add a CI trigger. `tests/qa/test_workflow.py` asserts that discovery/execution contract.

D04-G2 is not writer activation and not recovery. Local success qualifies the pinned single-instance RustFS fixture and the exercised deterministic fault switches only. It does not establish arbitrary S3 providers, multi-node RustFS, out-of-band pointer rollback resistance, compromised Authority credentials, D05 enrolment/activation, D04-H recovery barriers/state transitions or D14 retention/GC; a modelled `Recovering` pointer is test state, not a new recovery operation. The retain-all protection mode keeps every remote object, intent and history record. The affected-package coverage command remains `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`.

D04-G1 is metadata-only. Local success qualifies the pinned single-instance RustFS fixture and the exercised two- and three-generation states only. It does not establish arbitrary S3 providers, multi-node RustFS, out-of-band pointer rollback resistance, compromised Authority credentials, authenticated G2 admission, independently verified D04-F dependencies, the one publication compare-and-swap, writer activation, recovery-gate evolution or destructive D14 retention/GC. The retain-all protection mode keeps every remote object, intent and history record. The affected-package coverage command remains `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85`.

## D04-I cross-component publication correctness

D04-I qualifies the already delivered publication path across component
boundaries. It adds test fixtures, integration scenarios, bounded deterministic
model exploration and runner routing only; it changes no production publication
semantics, activation, enrollment, ingestion, retention, restore or provider
support.

The test-only `PublicationFixture` now provisions separate scoped Authority,
Writer and Reader identities from the existing D04-B `policy_document` and
signed `Http` helper. Each policy attachment is independently verified before a
denial is interpreted. A positive Writer create/read on the immutable data
prefix is required, and the same Writer must fail to create
`authority/CURRENT`. A positive Reader read of committed data is required, and
the same Reader must fail to create immutable data. After real initialization
the fixture also proves the occupied-pointer case it previously did not: with
the identity policy re-verified and the Writer data path still working, one
signed raw Writer `PUT` to `authority/CURRENT` carries the live quoted
`If-Match` token and distinct bytes and must be denied directly by the provider
(403 `AccessDenied`) with unchanged root bytes and ETag. A root conditional
replacement of a separate disposable object with the same header shape must
succeed, so a signing or header fault cannot satisfy the denial. That probe runs
after `real_rig_with` installs an owner for the integrated R2–R6 cases and after
R1 initializes shard zero's pointer; it never root-replaces `CURRENT`. Root
credentials remain fixture-only for provisioning, independent observations,
deliberate fault setup and owned cleanup. The integrated `RealRig` constructor
uses one indexed-and-stored `body` text field with the `standard_folded`
analyzer. Preparation uses the scoped Writer store, publication uses the scoped
Authority store, and a fresh `ExternalGenerationReader` opens the selected
committed generation through the scoped Reader store in empty per-reader
workspaces. Existing numeric-schema
R–cases and their behavior are retained.

Crate-internal `publication_i_real_` cases run only through the combined runner.
Each independently assembles expected QPUB/QINT/QHIS bytes and ETags from fixed
test identities, actual prepared manifest bytes and the established RustCrypto
`sha2` library; a matching upload or digest alone is never a durability oracle.

- R1/I1: from unprovisioned state, interrupt provisioning after shard zero's
  pointer/allocation/gate initialization, resume with a successor Coordinator,
  and finish only after both shards have their exact initial QPUB, explicit
  empty allocation and `NORMAL` generation-one gate. No grant or committed
  document exists before Finish, and Finish does not rewrite shard zero's
  confirmed bytes or ETag.
- R2/I2: Writer A publishes `alpha`; A prepares a second candidate; Writer B is
  installed from a newly allocated higher-epoch grant and reopens the exact
  committed generation. A's stale incarnation and stale grant are refused before
  provider mutation, B publishes `beta`, the complete generation-one descriptor
  is preserved, and old/fresh readers see exactly `alpha` and `alpha,beta`.
- R3/I3: two distinct real successors are prepared from one base, the forwarded
  CAS is parked at the one-shot boundary, and both legal orderings (owner change
  before the old CAS, and competing publication at the same base) are exercised.
  Exactly one candidate wins, candidate keys and loser data remain distinct and
  unchanged, the loser never submits a refreshed second CAS, and a fresh reader
  sees only the winner.
- R4/I4: one forwarded CAS applies while both its acknowledgment and the
  single post-CAS proof read fail, so the call returns `Err(OutcomeUnknown)`
  rather than a premature confirmation. Independent root reads prove the exact
  generation-one QINT and QPUB and a changed pointer ETag with no predecessor
  QHIS. A successor Coordinator then publishes generation two from that exact
  base; both intents, the first QHIS, the second QPUB, changing ETags, one
  winner and the old/fresh readers (`alpha`; `alpha,beta`; absent `gamma`) are
  asserted. Only afterwards is the original persisted intent reconciled, and
  only as `CommittedHistorical`, with byte-identical QPUB/QINT/QHIS, an
  unchanged pointer ETag, zero reconciliation mutations and an unchanged raw
  etcd image. A nonapplied unknown submission, a wrong-owner caller, missing
  history and corrupt history remain exercised. Expected QINT/QHIS/QPUB bytes
  are always assembled independently, and no false confirmation occurs.
- R5/I5: a durable recovery operation is interrupted around the cross-store
  boundary, Coordinator leadership is lost and a successor is elected. Failover
  may change only `/quervant/v1/control/` records; the recovery gate, allocation,
  pointer revision and committed documents remain exact, and the successor
  resumes the same operation identity to one logical completion. The successor
  additionally receives the *earlier* valid operation while the later
  operation's `FENCING` gate is durable: the production gate comparison returns
  typed `OperationConflict` with zero forwarded provider CAS, no other provider
  mutation, byte/ETag-identical root `QPUB`, and byte/version-identical gate and
  allocation records and unchanged etcd image, after which the successor still
  resumes the matching operation. That is the durable-gate guard; the pure
  `PublicationPointer` operation guard is a separate control.
- R6/I6: the recovery barrier is exercised with the publication CAS both before
  and after the Begin barrier. Ordinary grant/install/publication is refused
  while closed, a lost Begin acknowledgment reopens only after post-barrier core
  verification and allocation reset, a stale high-epoch old-generation grant is
  refused, and a valid new-generation writer publishes the checked successor.
  Exact document sets are asserted after each barrier; sleeps are never the
  outcome oracle.

The bounded deterministic `publication_i_model_` suite is branch-local. Every
explored branch replays its own durable bytes from one of two captured base
catalogs (desired writer incarnation one and two) into a private
`FakeConnector`/MVCC model, elects its own coordinator, and seeds the exact
`QPUB`, durable recovery gate and grant allocation of that branch. No branch
borrows a grant, a pointer or mutable control state from another branch. The
suite drives the real `CoordinatorDriver::allocate_writer_grant` and
`CoordinatorDriver::install_owner` operations and the actual four
`PublicationPointer` transitions. `Allocate` decodes the durable `grant_key`
record and compares recovery generation, epoch, grant identity, writer node,
incarnation, assignment revision, frozen schema/routing binding and MVCC
version; a new grant advances the allocation exactly once with one grant
transaction, and an exact replay returns the same record with no transaction
and no version change. A real writer restart must change the desired
incarnation before the next grant carries it. It explores one shard, two writer
identities, at most two committed generations, at most two recovery
generations, at most two owner epochs per generation, traces of at most eight
transitions and a fixed event order. States are deduplicated by the complete
canonical state: pointer bytes, durable allocation and gate bytes, desired
writer and leader state, every unresolved withheld installation acknowledgment
as a bounded collection keyed by exact successor revision, the exact
QINT/QHIS identities, outstanding attempts per writer identity,
acknowledgments and confirmation state. The model asserts I2–I6,
revision/generation monotonicity and committed-descriptor preservation after
every explored step, wraps both event execution and post-step assertions in
shortest-trace/state diagnostics, and still requires effect and non-effect
assertions for rejected or withheld events.

Leadership is exercised rather than counted. A branch at the successor leader
replays its own election of Coordinator 1, expires that exact observed fake
lease with the shared MVCC `Model::expire`, and elects Coordinator 2 at a
higher term over the same connector. Failover requires a live exact grant
replay first, then the superseded Coordinator 1 submits the same valid grant
operation and must return the typed `ControlError::NotLeader` with no grant
transaction, unchanged `QPUB` bytes and provider token, unchanged allocation
and gate bytes and versions, and an unchanged raw etcd image; the successor
then replays the durable grant with no transaction and can allocate the
restarted writer's new grant. An unchanged owner replay is a separate witness:
it submits zero CAS, advances no revision or provider token, and never marks a
takeover or lost installation acknowledgment. A changed installation while a
publication is outstanding, after a committed publication, or with a withheld
acknowledgment is marked only when the installed owner actually differs, one
CAS was submitted and exactly one revision advanced. The withheld
acknowledgment records the exact grant, intended owner and complete successor
pointer in a bounded collection keyed by that successor pointer revision: a
second changed-owner lost acknowledgment is an independent record and never
overwrites the first unresolved one. A bounded observation performs exactly one
real versioned authority read and removes only its unique exact match, so an
earlier pending installation survives a later owner's observation and an
unmatched observation resolves nothing, with zero writes and unchanged pointer,
gate and allocation on either path. A later different owner is therefore never
treated as a historical installation receipt.

Positive controls reach both legal CAS serialization orders, a current and a
historical confirmation, a completed recovery, a re-verified already-confirmed
attempt, and a lost-acknowledgment generation-one attempt that stays pending
across a successor's publication and then confirms from the exact QHIS. A
focused four-event trace also continues from the durable `FENCING`
interruption point: `BeginRecovery` accepts an already-durable matching
gate without rewriting its bytes or the allocation, advances exactly one
pointer revision, clears the owner and retains the exact operation before
`VerifyPostBarrier` and `FinishRecovery` reopen admission and reset the target
domain; a direct `Begin` from `NORMAL` remains valid and produces the identical
successor. Negative controls reach a durably `FENCING` gate with an unchanged
`NORMAL` pointer that rejects the owning allocation and installation
operations with typed `InvalidAuthority` (each paired with an identical
`NORMAL`-gate success), the pure `PublicationPointer` operation guard rejecting
a foreign operation identity while the durable gate still names the correct one
(`OperationMismatch` with unchanged pointer and gate; the durable-gate comparison
itself is exercised by real R5), a
recovering pointer that rejects installation and publication with
`InvalidState`, an actually allocated generation-one high-epoch grant that
reaches `RecoveryMismatch`, a wrong owner (`OwnerMismatch`), a mismatched
finish (`RecoveryMismatch`), and withheld installation/publication that would
have been `Changed` but mutate nothing. Reconciliation invokes the production
read-only `reconcile_attempt` over a branch store seeded with the canonical
QINT/QHIS records, requires zero writes and byte-identical authority, and
compares the typed outcome with the independently derived durable fact: only
an exact current or historical result confirms, an unresolved attempt stays
outstanding and unconfirmed, and a different winner or fenced token is a
definitive nonconfirmation. A required later-generation history whose
canonical image is missing returns `MissingMetadata` and a corrupt-magic image
returns `CorruptRecord`; both are fail-closed `ProofUnavailable` facts that
leave that same applied attempt outstanding, unconfirmed and not definitively
rejected. Restoration is performed *from each returned faulted successor*: on a
clone of each, clearing only the disposable proof fault must expose bytes equal
to the canonical generation-one QHIS encoding with the same attempt still
pending immediately before the transition, and reconciliation then yields
`CommittedHistorical`, removes only that exact outstanding attempt, records
exactly one new confirmation, no unconfirmed entry and no store write. Retaining
either fault keeps its original typed error and the pending attempt, and a
pristine-predecessor shortcut or lost pending state fails a visible
pre-transition assertion. The single reconciliation update boundary classifies
the complete typed result, including the exact conflict winner, before *any*
canonical state or witness change, and the explored `Reconcile` event performs
no collection mutation beforehand. The no-false-confirmation control injects a
test-local wrong `CommittedCurrent` verdict and a `Conflict` naming a descriptor
other than the independently stored winner into that same boundary and requires
rejection before any confirmation, outstanding removal, nonconfirmation or
witness change, while actual unknown, current, historical, conflict and
rejected outcomes retain their distinct effects; production code and protected
evidence are not modified for it.

Routing:

```sh
# Mandatory combined runner: inherited publication/recovery plus D04-I R1–R6.
bash tests/distributed/run-publication.sh

# Optional incremental real-boundary feedback: only D04-I R2.
bash tests/distributed/run-publication.sh --integration-smoke

# Focused in-crate model suite.
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --lib publication_i_model_ -- --test-threads=1
```

The combined runner retains Rust/Cargo 1.98.1, Linux x86_64, the pinned etcd
3.6.17 owned fixture, the pinned vendored `libprotoc 31.1`, the all-or-none
five-variable `QUERVANT_RUSTFS_*` contract (or the owned digest-pinned compose
project), fail-closed discovery of every named case, serial execution, owned
cleanup and non-zero propagation. The full run executes the existing D04-P2/D/E
target, the D04-G2 lib cases and then the D04-I lib cases; the smoke mode verifies
every named D04-I case is discoverable and runs only the exact R2 test. The
existing `rustfs` CI job still invokes the combined runner once for FULL; no new
job, PR-branch push trigger or required-status change is introduced.

Limits: the real cases qualify the pinned single-instance RustFS fixture and the
exercised three-member etcd topology only. The deterministic model supplements
those checks; it is not a proof about arbitrary S3 providers, multi-node RustFS,
out-of-band rollback, D05 activation or D14 retention/GC/restore. Those residual
risks retain their existing owners and gates. D04 is not marked complete by this
work.

## D05-E publication-authority application admission

D05-E adds the transport-independent application boundary between an
authenticated D01 Search Node call and the existing D04 publication and
read-only reconciliation operations. Nothing here is writer activation,
recovery administration, grant issuance or a new wire endpoint; E2 still owns
the mTLS transport.

The native `publication_service_*` cases live in
`crates/quervant-distributed/src/control/tests/publication_service_native.rs`.
They use the real D01 leaf-fingerprint authenticator, the D05-A pinned MVCC
connector, the real D04 Coordinator and a forwarding in-memory provider. N1
covers verified leaf, SearchNode role, method capability/version, exact target
scope, revocation and complete-binding failures with a paired positive control
before the counted dispatch. N2 proves D04 still rejects a changed grant, a
closed gate, an invalid candidate and stale live membership after outer
acceptance, with zero CAS and an unchanged pointer. N3 proves the original
unrevoked owner reconciles only its own exact intent after a takeover, with no
`CURRENT`/history read before persisted-intent authorization and zero writes.
N4 separates applied-but-lost, definite conflict, preapplication rejection,
deadline and cancellation outcomes and binds the complete attempt or intent,
correlation ID and capability. N5 asserts the exclusive turn, immediate
overload, due-renewal priority, permit release and post-cancellation proof
reacquisition. The bounded-issuer cases separately park the actual current and
historical pinned connector read, cancel admission or expire the effective call
budget, and require the precise redacted `Cancelled`/`DeadlineExceeded` refusal
with zero D04 invocation, zero provider mutation, released Coordinator turn and
permits, and a paired later success. The reconciliation pre-dispatch cases arm
a test-only one-shot stop after the final liveness check and before the D04
future is polled: service-token cancellation and advancing the paused clock to
the effective deadline require the typed `Cancelled`/`DeadlineExceeded` refusal
with zero provider GET/versioned-read/HEAD/PUT/create/CAS/delete, unchanged
pointer and raw etcd image, released permit and Coordinator turn, incremented
pre-dispatch rejection and unchanged started-invocation count. A paired exact
intent confirms `CommittedCurrent`, counts one started reconciliation, observes
the exact QINT and CURRENT reads and performs zero writes; missing QINT returns
typed `OutcomeUnknown` with one started invocation, only the exact QINT read and
no mutation; a wrong-owner refusal leaves the started count unchanged. The
dropped-dispatch case aborts a
publication at D04's pre-CAS barrier, requires immediate outer refusal without a
second dispatch or CAS, verifies a failed renewal leaves admission closed, then
renews and dispatches a new attempt once. The service-entry capacity case uses
five distinct authenticated SearchNode bindings and durable enrolments at the
configured four-per-principal and sixteen-global limits: it holds four calls for
one principal, refuses its fifth while another principal enters, holds sixteen
across four principals, refuses a fifth principal's call, requires zero
Coordinator/provider work on refusal, and verifies permit release after task
abort or barrier release with subsequent admission.

The real `publication_service_real_*` cases live in
`crates/quervant-distributed/src/control/tests/publication_service_real.rs` and
run under the same owned three-member etcd and pinned RustFS services as the
D04-G2 cases. R1 publishes generation one with the original leaf, then performs
a real takeover: node 1/incarnation 2 is registered and durably enrolled, the
fixture Coordinator scheduling path reassigns the writer, leadership is restored
to the enrollment-enabled service, and the epoch-2 grant and owner are allocated
and installed through the service's test-only Coordinator access. It asserts the
installed owner, revision and preserved generation-one committed descriptor,
publishes generation two through the sealed service with the second authenticated
leaf and exact grant, and then historically confirms the original intent after
live membership is gone. Root observations compare exact independently assembled
QPUB and QINT/QHIS bytes and ETags before and after reconciliation, the raw etcd
binding/denial image, one CAS per publication, zero reconciliation writes, and
fresh old/new Core reader documents. R2 keeps the wrong-leaf, wrong-role,
wrong-target, foreign-grant and revocation refusals with a paired old-leaf
publish and a new-leaf publication after the same real takeover; the stale old
leaf is refused `Forbidden` at the outer issuer with unchanged dispatch count,
unchanged root QPUB/QINT/QHIS bytes and ETags, unchanged raw etcd image and zero
provider access. R3 covers applied-but-lost acknowledgment, wrong intent bytes
and a foreign persisted owner, then establishes intact historical confirmation
before root-writing deliberately corrupt QHIS bytes, requires exact root-observed
corrupt body/ETag and `Failed(Metadata(CorruptRecord))` with unchanged pointer,
intent, corrupt history, raw etcd image and zero writes, and restores the intact
QHIS to confirm again. R4 holds the real CAS at a deterministic barrier while a
second call and renewal contend, requiring immediate overload, due-renewal
priority, one dispatch and eventual permit cleanup.

```sh
cargo fetch --locked
PROTOC="$(python3 tests/etcd/protoc-path.py)"; export PROTOC
cargo test --locked -p quervant-distributed --all-features --lib publication_service_ -- --test-threads=1

# Combined runner: inherited publication/recovery/reader plus D05-E R1-R4.
bash tests/distributed/run-publication.sh

# Optional incremental real-boundary feedback: only D05-E R1.
bash tests/distributed/run-publication.sh --authority-smoke
```

The combined runner keeps the fail-closed named-case inventory for the D05-E
real cases and treats a missing case, missing prerequisite or failed Cargo
result as non-zero. D05-E does not claim E2's cross-process mTLS endpoint,
writer activation, recovery/restore, GC or provider behaviour beyond the pinned
RustFS fixture.


## D05-G authenticated Search Node lifecycle observation evidence

D05-G adds the separate read-only `SearchNodeLifecycle/ObserveSlot` mTLS surface
(protocol v1, required capability 5), the closed reader/writer/released/
unavailable observation contract, actual-owner observation over the installed
reader and writer cells, a Coordinator transport with fresh D05-A enrollment,
pinned server leaf, one shared four-permit bound, bounded channel reuse and
mandatory Coordinator-only admission. Same-key concurrent misses coalesce
through the per-key lock held across TLS connect, post-connect checks and
cache publication, so one physical connection serves the overlapping calls;
late RPC failures evict only the exact cached entry they used and never remove
a newer healthy publication.

| Evidence | Command |
|---|---|
| Focused owner, codec, TLS, role, reply-validation, revocation and resource-bound unit/socket cases | `cargo test --locked -p quervant-distributed --all-features --lib lifecycle` |
| Real cross-process G01–G03 cases | `control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement`, `..._g02_writer_confirmation_handoff_and_release`, `..._g03_auth_replay_revocation_and_bounds` |
| Combined real etcd + pinned RustFS acceptance | `bash tests/distributed/run-publication.sh` |
| Incremental real lifecycle smoke | `bash tests/distributed/run-publication.sh --lifecycle-smoke` |
| Sanitized runner result protocol tests | `python3 -m unittest discover -s tests/qa -p 'test_*.py'` |
| Affected-package coverage | `cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85` |

The combined runner discovers each G01–G03 complete test name from the ignored
Distributed lib inventory, rejects empty, missing or duplicate discovery, and
executes each case exactly once serially with the inherited D04/D05 real cases.
`--lifecycle-smoke` uses the same owned three-member etcd and owned-or-external
pinned RustFS service setup but selects only the three lifecycle real cases.
G01 exercises a real Empty reader, production first commit, exact committed
reopen, replacement while an old pin remains, physical Core-open/QPUB counters,
root QPUB bytes/ETag and a fresh searchable Core document. G02 exercises an
installed writer grant/owner on an Empty base, real publish plus separate Core
confirmation through the production Authority service, effective committed base,
successor incarnation grant/owner handoff, delayed release while a pin remains
and independent raw grant/QPUB/Core document observations. G03 exercises real
Coordinator mTLS success, wrong-role and wrong-pin denial, repeated negotiation,
faulted stale/malformed replies after a received request, cancellation,
four-call saturation, fresh enrollment revocation on an established channel,
checked child drain and unchanged QPUB/object/etcd state across probe paths.
Each real Search Node OS child is launched from the absolute test executable with
an explicit clean environment containing only `QUERVANT_G_REAL_CONFIG` (an
absolute mode-0600 config with the selected Reader or Writer scoped S3
credential, node/etcd TLS identity, public CA and endpoints) and the fixed
`RUST_MIN_STACK=33554432`. The child compares environment names only (also
tolerating the nonsecret `__LLVM_PROFILE_RT_INIT_ONCE` marker that the LLVM
coverage runtime injects inside the instrumented test child itself, never
forwarded by the parent) and emits
the fixed nonsecret `GR_ENV_REJECTED` code before reading config, creating a
runtime or binding a socket on any extra entry, without reading or printing a
rejected value. Parent startup diagnostics render only recognized fixed child
codes and bounded process status; stdout/stderr lines are drained with bounded
line lengths and never interpolated into diagnostics. Deterministic OS-child
controls cover the inherited-privilege rejection (without a secret marker in
output), the clean allowlist pass and secret-bearing failure summaries. Each
parent fresh Core reader owns its disposable cache directory together with the
reader: the cache exists while the reader is open, the reader drops before the
directory is closed on normal completion or unwind, and the cache path is absent
after each of the four G01/G02 opens. Test-child command responses use only
fixed error categories (`INVALID_COMMAND`, `OWNER_FAILURE`, `RELEASE_TIMEOUT`),
are bounded to 32 lines of at most 4,096 bytes each, discard response lines for
`REFRESH`, fail closed on unknown error payloads as `MALFORMED_CHILD_ERROR` and
on a 33rd line as `CHILD_RESPONSE_OVER_BUDGET`, and parent command/refresh
diagnostics render only an allowlisted command verb and a fixed category.

Directly journaled runners use `CODEGRINDER_CHECK_ARTIFACT_DIR` when supplied:
they validate it as an owned private directory, write sanitized per-case
evidence to `cases.json` and an exact four-field `result.json` through a
mode-0600 temporary regular file with `fsync`, atomic no-replace link, temporary
unlink and final single-link regular-file/schema verification. Earlier evidence
is never overwritten. Without the variable the runners retain a private
temporary workspace/result and remove it on exit. Synthetic QA children construct
a private environment copy with `CODEGRINDER_CHECK_ARTIFACT_DIR` removed rather
than forwarding the parent check's directory. The combined publication runner
invokes its RustFS child without forwarding that variable, so the child uses its
own private standalone output and cannot overwrite the parent result. Every
delegated mode, including `--integration-smoke`, requires a readable private
child `cases.json` and compares the validated rows in one pass against that
mode's complete expected case roster (1 integration, 1 authority, 1 authority
RPC, 9 reader, 7 writer, 8 writer-F2, 3 lifecycle, 8 host, 3 Active and 99 full
publication cases); the parent copies child rows only after checking that every
expected ID appears exactly once with `PASS` and no unexpected, duplicate,
failed, error or unrun row exists. A zero-exit child with an absent, malformed
or incomplete proof yields `TEST_FAILURE` with safe diagnostics; a nonzero child
propagates `TEST_FAILURE` or `ENVIRONMENT_FAILURE` only when its private result
matches the observed exit and its case evidence is valid, otherwise the parent
reports `UNKNOWN`/3. Child output is drained incrementally through a bounded
allowlisted sanitizer, so raw credential-bearing output is absent from retained
stdout/stderr and artifacts while safe case IDs, outcome counts and fixed
failure summaries remain. A failed output sanitizer is always
`UNKNOWN`/`OUTPUT_FILTER_FAILED`/3 and stops dependent execution before any
child status is interpreted. Outcomes distinguish `PASS`, explicit
source/harness `TEST_FAILURE` (missing, duplicate or zero mandatory cases or a
wrong selected case count), explicit prerequisite `ENVIRONMENT_FAILURE`
(including invalid CLI usage) and `UNKNOWN` for unmarked ordinary exits or a
child failure without independent cause evidence, with the actual process exit
preserved. Real evidence is limited to the pinned single-instance RustFS and
owned three-member etcd fixture; no throughput or latency claim is made. An
authenticated observation can become stale immediately, so D05-D2 still
rechecks authority and D05-H2 owns activation evidence.

## D05-G2 host supervision and process acceptance

D05-G2 adds the production `quervant-search-node` and `quervant-coordinator`
binaries over the typed `host` composition module. Each binary accepts one
absolute operator-owned private JSON version-1 config path, rejects unknown
fields and any unrecognized inherited environment name before reading config,
validates identities, rosters, scoped credentials, TLS pins and resource limits
before binding a listener, and then owns one bounded supervisor task set.

Deterministic native host tests cover strict config and trust validation
including exact enrollment-fingerprint binding of every node TLS leaf, private
config/root paths, stable-inode nonblocking exclusive `flock` root ownership,
symlink and replacement refusal, bounded residue accounting, shutdown
settlement, 100 completed stable reader/writer cycles with zero extra physical
opens or workspace churn, and the 1/2/4/5-second capped retry backoff with
separate instruction and renewal scheduling. A parked-open host regression
proves that absent keys and every desired reader `Drain` identity close new
admission synchronously before any awaited replacement work while held pins and
charges remain until physical release; a controlled early-drop quarantine
control proves the lock-contention oracle detects a premature release. The
shared trusted Coordinator mutation entries acquire the exclusive turn before
rechecking renewal admission and live proof, so a Due transition between an
earlier check and lock acquisition defers with zero etcd/provider mutation.
The Search Node refactor shares one guarded `NodeAgent` mutex and one completed
proof source across the reader and writer authorities; only the dedicated
membership task drives `NodeAgent::tick`, one second after each completed
successful tick. Stable reconciliation reuses installed handles and channels
without physical opens or hydration; capacity, queue and cleanup accounting
remain in the local owner and never discount unresolved residue. Shutdown
settles within the bounded join budgets and, when a task or physical cleanup
remains unsettled, moves the root lock with the remaining owned tasks/runtime
into one process-owned quarantine task that releases only after verified
settlement, never issues leave or success while uncertain, and otherwise keeps
process ownership until OS termination.

Real host cases run in the existing combined runner
(`tests/distributed/run-publication.sh`) through `tests/rustfs/run-d04.sh` with
the owned three-member etcd fixture, pinned RustFS fixture, mTLS PKI and an
independent Core document oracle. R1 starts both production binaries as separate
OS processes and observes reader Empty, installed writer Empty, first commit and
committed reader evidence over actual host mTLS, plus an independent scoped Core
reader. R2 verifies concurrent-root refusal with no etcd side effect, proof-loss
termination without silent re-registration, and a fresh successor principal,
certificate and incarnation. R3 verifies enrollment revocation closes admission
and settles owned local cleanup without touching remote data or QPUB. R4
verifies a restarted Coordinator requires fresh probes before elective placement
mutation. R5 uses a private self-spawned observer child running the same
`run_search_node` implementation and bounded latest-snapshot frames to await 100
actually completed host reconciliations, checking exact owner/task/peak, reader
and writer open/QPUB/evidence counters, forwarded proxy provider calls,
workspace byte identity, healthy-channel counts and zero added physical
`Endpoint::connect` dials once each active per-endpoint factory slot is warm,
before the Coordinator disconnection/restart corroboration; its real node-only
etcd transport outage phase also checks completed retries, separate logical
connector and physical-dial attribution, cached RPC failures that add no dial,
bounded spacing and unchanged identity. Two additional real R05 control cases
run the same outage child path in isolated one-shot modes armed only after a
completed recoverable view failure and retry: one forces the selected reconnect
slot to miss and performs an extra genuine authenticated `Endpoint::connect`
attempt, and the other omits exactly one real reconcile wait; the selected
capture must reject them with the specific late per-attempt physical-dial or
`DelayTooShort` oracle while live/epoch/enrollment, QPUB/ETag, physical handles
and workspace effects remain unchanged. R6 starts from an empty same-root child,
proves slow-bootstrap lease continuity without activation, publishes a real
generation and waits for the child's own nonempty committed workspace artifact,
kills that child, retains and byte-verifies the residue across a fresh enrolled
incarnation on the same root while proving no positive report/probe or new
physical admission, and keeps independent QPUB/object/sentinel observations
unchanged. R7 provisions a valid second Writer principal scoped only to shard 1,
proves its permitted shard-1 access and direct RustFS `AccessDenied` on target
shard-0 CURRENT, routes the production child through the byte-forwarding proxy
to require an actual forwarded upstream 403 with zero writer activation and
unchanged remote state, then verifies matching scoped credentials activate
through the same proxy. R8 runs an owned reconcile task whose blocking section
survives Tokio abort past the shutdown budget while a second OS Search Node
observes `HOST_ROOT_LOCK_BUSY` with no registration/leave, then verifies clean
quarantine settlement or retained lock until process death and a fresh
incarnation on the same root. R9 configures one in-flight provider call, parks
the first forwarded CURRENT GET, proves a second provider call does not arrive
until release, and verifies both role paths recover without quarantine. R10 runs
the seven selected worker completion/panic outcomes only after an exact
authenticated pre-fault `SlotProbeResult::Empty` check with a nonzero operation
generation, re-probes immediately before each trigger, rejects a mismatched
operation generation while the real `ReportedEmpty` remains visible, rejects a
post-fault positive probe, and closes a bounded exact-live-key transition watch
at a fresh raw etcd revision barrier to reject new positive reports while
accepting only contract-valid nonpositive transitions and the expected clean
leave DELETE. An isolated owned test-only key watch control verifies that a
copied positive live-record PUT is rejected as `PositiveReport` while a legal
release PUT and clean DELETE pass. The
integration target `host_process` additionally launches both binaries with
clean environments, proves privileged inherited environment rejection,
wrong-role leaf rejection and the separate configuration-level one-over
resource-limit rejection before listener/registration side effects, root
contention, and verifies both processes can share the authenticated etcd control
plane; runtime resource bounds are exercised by the live host cases.
`--host-smoke` verifies all G2 discovery and executes exactly R05, both R05
negative controls, R06, R08, R09, R10 and the stalled cached-control-channel
recovery case.

The crate-internal real case
`control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation`
uses the production `EtcdFactory` and `Store` over the owned authenticated
three-member etcd fixture and the opaque loopback TLS relay with a bounded
one-shot downstream hold. It proves a warm read reuses one installed generation
with zero physical dials and matches the independent raw etcd record. A pending
read whose response is held past the caller deadline preserves the original
`Deadline`, and the next read performs exactly one new authenticated physical
dial and returns unchanged authoritative bytes; pre-dispatch invalid input adds
no dial. A submitted transaction timed out with its acknowledgment held keeps
`AmbiguousWrite`, applies exactly one raw-observed mutation (record version one,
one revision advance), and reconciles read-only with no replay. A stalled lease
renewal keeps the original granted lease id and positive raw TTL/live record,
rewrites no live report, registers no fresh node authority, and forces exactly
one redial for the next read-only proof. The case's oracle is limited to this
pinned etcd topology and proxy boundary; deterministic native tests separately
cover pending timeout/task-cancel generation matching, stale guard races,
pre-dispatch/unpolled drops, completed-response deadline checks, cold-miss
serialization and mapped transport/authentication failures.

The combined runner fails closed on empty, missing, duplicate, skipped or failed
G2 selections, preserves every inherited D04/D05 case and retains the private
artifact protocol. When sanitized Cargo output names exactly the selected failed
test and one allowlisted repository-relative Rust panic source location, the
runner records that exact safe case ID with `ASSERTION_FAILED`, stores the path
and line/column as sanitized per-case evidence, prints a concise fixed-code
summary and classifies the demonstrated test/source panic as `TEST_FAILURE`; a
bare libtest `FAILED` line, ambiguous ordinary Cargo exit, timeout, signal or
command-launch failure remains `UNKNOWN`, and evidenced prerequisite or
infrastructure failures remain `ENVIRONMENT_FAILURE`. The
parent gives its delegated RustFS child a separate
validated private auxiliary artifact directory, ingests the child's sanitized
per-case outcomes and exact result instead of inferring PASS entries, and keeps
transient raw files only until safe diagnostics are retained. This qualification is for the pinned single-instance RustFS
and owned etcd fixture only; each Coordinator host serves one configured
Authority shard scope, and no public mutation/query, enrollment, recovery,
general administration, Active lifecycle, arbitrary S3 provider or throughput
claim is included.

## D05-H format-1 Active compatibility and real-runner artifacts

D05-H decodes the reserved format-1 `Active` lifecycle tag (6) and
`(ACTIVATE, Active)` receipt pair without adding any production transition or
producer. Readers and control admission accept `Active` only where completed
`Provisioned` authority is required and still require the exact schema/routing
binding, grant, owner, enrollment, credential, recovery gate and recovery
generation evidence. Activation evidence and the production cutover remain
separate later work.

The real etcd and RustFS runners select the ignored Active cases explicitly and
fail closed when a selected case is missing, duplicated, skipped or not
executed exactly once:

- `tests/etcd/run.sh` selects
  `active_real_catalog_views_rename_and_refusals` and
  `active_real_grant_allocation_and_missing_domain`; its optional
  `--active-smoke` mode runs only those two cases with the same owned pinned
  etcd/protoc setup while preserving `--enrollment-smoke` and the no-argument
  suite selection.
- `tests/rustfs/run-d04.sh --publication` selects
  `active_real_owner_transfer_publication_and_history` plus the in-crate
  `control::tests::publication_g2_real::active_real_publication_recovery_barrier`
  and `local::reader_real::active_real_reader_writer_observation` cases;
  `--active-smoke` runs only those three Active cases with the same owned
  etcd/RustFS fixture. `tests/distributed/run-publication.sh --active-smoke`
  delegates to that mode and checks the child's individual sanitized case
  outcomes rather than inferring PASS from the child exit status.

Both `tests/etcd/run.sh` and the existing RustFS/combined runners use
`tests/qa/run_artifact.py` for private directory validation, allowlisted child
output filtering, private per-case `cases.json` evidence and an atomic
single-link mode-0600 `result.json` containing exactly `version`, `outcome`,
`exit_code` and `reason_code`. The private case artifact is bounded to 65,536
bytes and the result to 16,384 bytes. When `CODEGRINDER_CHECK_ARTIFACT_DIR` is
supplied it is used as-is and earlier evidence is never overwritten; otherwise a
private standalone directory is created and removed after the exit result is
recorded. Successful Cargo test commands in the RustFS runner are validated in
one bounded pass against the exact expected roster: exactly one complete libtest
summary whose passed count equals the unique executed `ok` identities, zero
failed/ignored/measured cases, no failed/ignored case lines, no sanitizer
suppression marker and no missing, duplicate, wrong or additional identity. The
legacy credential, core-preparation, metadata, standalone-counter and default
D04 modes pin the current target's mandatory names from source, resolve one
discovery listing per target (cached across required names), and compare
whole-target runs with the discovered ignored set. A sanitizer failure is
`UNKNOWN`/`OUTPUT_FILTER_FAILED`/3 before any child status is interpreted.
Missing, duplicate, skipped, ignored or failed mandatory cases never report
PASS; an exact allowlisted repository panic location may classify as
`TEST_FAILURE`, while a bare failed line, timeout, signal or ambiguous Cargo
exit remains `UNKNOWN` unless an independent prerequisite failure establishes
`ENVIRONMENT_FAILURE`.

## Publication failure diagnostics

Start with the failed check’s `result.json` and `cases.json`. The RustFS
and etcd runners also try to create `diagnostics.json` in that private
directory for failed Cargo tests. Exact tests use the selected identity.
Broad targets require a single observed failing case. Conflicting case
identities prevent attribution. The combined publication
runner validates the report against the single failed child case before
copying it out of the temporary fixture and emitting a bounded summary on
stderr. This makes the original observations available to the planner in a
normal Codegrinder run. Standalone runs keep the summary on stderr and clean
up private temporary files. No additional probe or rerun is needed to collect
these observations.

Version 1 records the selected case, **Cargo** exit code (which can differ
from the classified runner exit), elapsed seconds and available memory,
disk and inode snapshots where available. Resource numbers are sampled at
failure and cannot establish peak consumption or rule out an earlier outage.

Read `observations.failure` first. The shared filter observes the live
libtest stream for every test family, including cases without custom
instrumentation. It retains only bounded categories and coordinates.

- `kind` distinguishes assertions, failed unwraps and other panics.
  `no_panic` means no panic header was observed. `multiple_panics` omits
  location and value attribution. `process` can identify a compile error
  or a signal reported by Cargo. A signal alone cannot establish its cause.
- When present, inspect `source` at `line` and `column` in the failed
  candidate. The filter handles crate-local Rust `#[path]` module names.
  It reduces a single run of parent components within the crate and checks
  both the source directory and destination file without following symlinks.
  Absolute, escaping or unresolved module paths cannot supply a location.
- `left`, `right` and `variant` provide allowlisted discriminants when
  recognized. Numbers are reduced to zero or nonzero. Unrecognized
  comparison values become `other`. Inspect the assertion for the meaning
  of each operand. The filter never copies the message or Debug payload.

The normal exact-test classifier still needs a matching failed case and a
unique safe panic location. Diagnostic fields grant no permission to
classify, skip, retry or pass a check. A broad target failure stays
unclassified even when the report contains a panic location. Existing
test-specific observations supplement the generic evidence.

| Observation | How to interpret it |
| --- | --- |
| `probe` | Distinguishes the initial empty writer wait from recovery after restoring control traffic. Compare the last actual response with the last call error, domain and gRPC codes. Only a call error increments `errors`. A successful unavailable reply increments `unavailable`. |
| `transport` | Lookup, RPC, connect and control proxy byte deltas during the wait, plus final cached channels and free permits. A null byte count means no proxy was attached. |
| `service`, `host`, `writer`, `child` | After the R06 deadline, read-only child snapshots share two seconds. Check admission, cleanup, dispatch, reconciliation and installed writer state. Missing replies have a fixed reason. These observations can lag the failed probe. |
| `host_exit`, `activation` | On failed host shutdown, inspect the exit code or signal, forced termination flag, stderr capture status and first allowlisted marker. R5 distinguishes error cleanup at gate arrival or completion from shutdown after revocation assertions passed. |
| `prepare` | Identifies the test document stage and typed commit error, including storage operation and I/O category where available. |
| `bootstrap`, `lease`, `shutdown` | Last slow-bootstrap checkpoint, observed lease TTLs and whether the dirty child exited successfully and stderr collection completed. |

These are untrusted troubleshooting hints. The test-only writer sends
bounded records to an isolated private file for each invocation. The runner
discards successful-case observations and validates field names, bounded
integers and fixed tokens before persistence and again on relay. The optional
report uses the same private single-link, no-replace installation as the
result and is limited to 16 KiB. Missing or rejected diagnostics cannot
change an outcome. Raw errors, credentials, host paths, service frames, object
keys and panic bodies stay out of the report. A killed runner or a failure
before a test starts may leave no observations.

Use the exact phase and error class to investigate the first failing
operation. Check whether the affected code is in scope before proposing a
repair. Preserve the original assertions, deadlines and complete verification
roster. A later successful replay cannot explain the earlier failure.

## D05-H2 read-only activation evidence and runner selection

D05-H2 adds a crate-private, read-only activation-evidence evaluator in
`quervant-distributed` (`control::activation`) plus native cases N1–N12. The
evaluator binds one exact `Provisioned` index/provisioning operation and one
proposed activation operation to a fresh pinned catalog/control anchor, scans
the complete per-index grant and recovery domains in bounded pages (at most 32
records per page, 16 pages across both pre/post scans), performs bounded QPUB
reads and authenticated G2 lifecycle probes, and then revalidates the fresh
anchor, control bytes/MVCC identities, membership, enrolment/denial state,
domain records and complete QPUB pointers before returning private,
non-cloneable evidence. It performs no catalog, control, domain or ObjectStore
mutation, adds no public activation method or Active producer, and is bounded by
the existing 10-second operation budget and leader lease safety margin. The
planned H3 guard shape is preflighted without submission (at most 80 compares
under the 96 ceiling and a checked 256 KiB envelope); D05-H3 still owns the
actual fenced transaction, replay/ambiguity handling and revision-plus-one range
guards.

Native tests cover Empty/committed bases, degraded one-of-two readers,
single-field negative controls, swapped replies/reports, first/last page faults,
parked-probe mutations, controlled-clock expiry/cancellation, maximum
128-shard/16-node work bounds, guard preflight limits and fresh retries. Real
cases R1–R3 exercise actual Search Node and Coordinator child processes,
authenticated three-member etcd and pinned RustFS: R1 observes two shards (one
Empty, one committed) with real mTLS handles and independent raw etcd/QPUB/Core
oracles; R2 runs degraded one-of-two reader eligibility and a missing-role
refusal with exact physical call counts and zero evaluator metadata/ObjectStore
effects; R3 parks an authenticated probe while a fixture-boundary denial change
causes refusal. `tests/rustfs/run-d04.sh --publication` and the no-argument
`tests/distributed/run-publication.sh` select every H2 real case exactly once,
and both runners expose `--activation-evidence-smoke` for the focused R1 case.
All runners retain the private artifact protocol, fail closed on empty, missing,
duplicate, skipped or failed cases and preserve the inherited D04/D05 rosters.

The evidence is an observation, not an atomic cross-store snapshot, a durable
transition or a promise of continued readiness. D05-H3 must fence its write and
actual users must recheck eligibility; out-of-band rollback, deletion and
disaster recovery remain D14 responsibilities. The real cases qualify only the
pinned etcd/RustFS topology, not arbitrary S3 providers or throughput.

## D05-H3 fenced activation transition and runner selection

D05-H3 implements the fenced `Provisioned -> Active` catalog transition in
`quervant-distributed`. The catalog owns a narrow activation payload plan built
from the validated, pinned `ActivationCatalogContext`: the next canonical meta
version is computed with checked arithmetic, the Active index preserves every
non-lifecycle field while advancing its entry version once, and one immutable
Activate receipt binds the exact `activate_digest`, index, current name and
frozen schema version/digest. Existing tag bytes and unprovisioned tombstones
remain unchanged; `Activate` is not added to the ordinary catalog command path.

The dedicated private `ActivationTxn` route extends the existing etcd control
backend. H3 consumes one private H2 `ActivationEvidence` by value, keeps its
desired-state guards unaltered, adds exact mod-revision guards for index, name,
schema and provisioning progress, absence guards for the operation key and each
distinct participating denial, and exactly two bounded `mod_revision <
anchor_revision + 1` range guards for the per-index grant and recovery prefixes.
Each range guard uses a checked exclusive `prefix_end` and the real etcd
comparison is encoded with `with_range(end)` and `CompareOp::Less`; point-key
compares and unchecked prefix guards are rejected. Route validation
independently enforces canonical key grammar, exact compare kinds/counts, exact
participant set, two precise prefixes, both range bounds equal to the consumed
anchor's checked successor, every pinned equality revision at or before that
anchor, exactly three durable unleased Put destinations (meta, Active index,
operation receipt), canonical decoded record relationships, the empty failure
branch, 96 compares and the actual 256 KiB encoded-size ceiling; submission
also requires the supplied read revision to equal the transaction anchor before
any backend call. H2's source and domain records are not rescanned or
re-probed between evidence collection and submission.

A trusted activation call first classifies an existing receipt or Active state
with fresh pinned reads. An exact Activate receipt for a valid Active index is a
read-only replay; an already valid Active index under a different unused
activation operation id is a read-only no-op that creates no receipt and does
not advance the catalog version; the same operation id with changed index or
provisioning input is `OperationConflict`. The provisioning progress binding is
validated even for no-op outcomes. A fresh Provisioned index collects H2
evidence once, immediately submits its consumed transaction under the same
10-second operation/deadline and lease limits, and checks the reply's native
cluster id, revision and local deadline. A definite failed compare performs one
fresh pinned read to distinguish an exact winner or typed prerequisite change
from `Conflict`, and never resubmits the consumed evidence. Any submitted
unknown acknowledgment performs at most one bounded fresh pinned receipt/index
observation: an exact committed Activate receipt and valid Active record confirm
replay, while absent, unreadable or inconsistent evidence remains
`AmbiguousWrite`. Local leadership loss never authorizes a new submission; a
later explicit turn always starts from fresh receipt/control/H2 observation.

The production Coordinator host JSON accepts one local `activate_index`
instruction carrying exact index, provisioning operation and activation
operation ids. Configuration rejects malformed or zero ids, extra fields,
out-of-scope indexes and missing guarded lifecycle inputs before any work. The
instruction worker calls through the sole `PublicationService::trusted_turn`
lock and renewal admission path using the configured `LifecycleTransport` and
`ObjectStorePointerReader` as production H2 inputs. No node RPC or external
activation surface is added. Confirmed new commit, exact replay and valid
Active no-op advance the instruction; incomplete prerequisites wait for a fresh
explicit turn and uncertainty uses the existing bounded 1/2/4/5-second retry
cadence with fresh observation. Quiet host ticks never synthesize activation.

Native acceptance covers T1–T11 and route-validation negatives: exact three-write
raw map deltas and QPUB preservation, refusal with unchanged raw maps for
incomplete bitmaps/domains/roles/reports/identities, degraded one-of-two reader
eligibility, expired proof/compaction/cancellation non-submission, actual typed
128-shard/16-node compare shape (80 compares, two range ends, three writes),
post-H2 first/last grant/recovery mutation rejection with disposable
range-guard-removal and raised-bound negative controls plus direct validator
and store-level anchor/bound/read-revision negatives, and an unrelated-prefix
positive control,
independent denial/state/catalog/leader guards, post-H2 denial and
leader-lease removed-guard negative controls proving every unaffected guard
holds, the canonical wire transaction fails with zero three-write delta, a
test-only wire transaction omitting only the relevant guard family commits
exactly three writes, and the repaired typed route rejects that weakened shape
before backend submission, concurrent single-winner
submission, zero-work replay/no-op, changed-input conflict even on Active, and
dropped-acknowledgment reconciliation versus absent/unreadable-receipt
ambiguity. Real cases R1–R8 run over the owned authenticated three-member etcd
v3.6.17 and pinned RustFS fixtures with real mTLS Search Node processes,
scoped credentials and root-only raw etcd/RustFS verification: R1/R2 invoke the
production host instruction for two-shard Empty/committed and degraded
one-reader activation, R3 refuses a missing role before submission, R4 parks
the real transaction after H2 to mutate first/last grant/recovery keys plus an
unrelated-prefix positive control, R5 inserts the exact participant denial
after H2, and R6 revokes the selected leader lease after H2; R5/R6 verify the
forwarded typed transaction carries the canonical denial or leader
mod/value/lease guards, prove the root-observed fault precondition, require
exactly one actual inner etcd activation submission returning a failed compare,
and prove zero of three catalog writes and unchanged QPUB. R7 races a successor
with a dropped acknowledgment and verifies raw catalog
version/Active bytes/one immutable receipt, exact replay, changed-input conflict
and different-id no-op, and R8 runs normal publication, historical reconcile,
recovery barrier and a new-grant owner transfer on the truly transitioned
index. Existing H2 and inherited D04 cases remain selected.

`tests/etcd/run.sh` discovers the ignored in-crate
`activation_transition_real_etcd_*` cases from the lib target and executes each
exactly once. `tests/rustfs/run-d04.sh --publication` and the no-argument
`tests/distributed/run-publication.sh` select every new combined H3 real case
exactly once in addition to all inherited rosters. The combined runner relays a
bounded concise failure summary directly to stderr from validated child
`cases.json` records only, preserving safe case identity, status, error code,
repository-relative source and numeric line/column when available while
excluding raw child output, forged markers and unsafe paths. The runner artifact
contract, private standalone behavior, `CODEGRINDER_CHECK_ARTIFACT_DIR`
precedence, sanitized per-case evidence, atomic single-link mode-0600
`result.json` and fail-closed empty/missing/duplicate/skipped/failed handling
are retained; QA synthetic tests cover the new roster entries,
missing/duplicate activation case discovery and the validated failure relay.

D05-H3 qualifies only the pinned single-instance RustFS and owned three-member
etcd topology. Active is an admission record, not a cross-store generation
vector, continuing readiness guarantee, or protection against out-of-band
metadata deletion/rollback (D14 responsibility). No vector, query fan-out,
external activation RPC, arbitrary S3 provider or timing claim is included.

## D06-PRE-A0-A fixture capacity admission and shared reservation ledger

`tests/fixture/` now contains the standalone admission contract consumed by
later D06 fixture work. It is test tooling only: there is no qualification CLI
and the existing `tests/qa/run_artifact.py`, `tests/etcd/run.sh`,
`tests/distributed/run-publication.sh` and `tests/rustfs/run-d04.sh` runners and
result protocols are unchanged.

`tests/fixture/budget.py` defines immutable `Allocation`,
`CompetingReservation`, `FixturePortion`, `TargetScope` and `FixturePlan`
records; host observation records `FilesystemIdentity` (including directory
device, inode, mount ID, mount point and validated filesystem type),
`PathObservation`, `CgroupObservation` and `HostObservation`; and the typed
`AdmissionError` with stable non-secret codes. `validate_plan()` requires one explicit nonnegative
byte limit for every I1 category (`setup`, exactly three `etcd_members`,
`provider_data`, `provider_writable_layers`, `workspaces`, `scratch`,
`diagnostics`, `overlap`, `retry_retention` and `cleanup`), a non-empty
`no_writer_reason` for any zero category, explicit `build`/`image`/`cache`
reservations, process-memory, buffer and tmpfs-growth bounds, explicit
prefix-closed target cgroup ancestors, and positive disk and memory safety
margins. `PlanSummary` retains every validated allocation reference while
counting one unique allocation per ID for the cap. Repeated references for one
ID must have the same category, logical identity, byte bound and zero-writer
reason; changed identity or bound is refused. Every plan integer is validated
in `0..2^64-1`, and checked addition/multiplication rejects overflow even at the
Python boundary.

The I1 fixture formula is the checked sum of unique allocation limits across the
ten mandatory categories, including all three etcd members and explicit
overlap, retry-retention and cleanup allowances; `total == 20_000_000_000`
admits and any larger total returns `CAP_EXCEEDED` before a reservation write.
Separate build/image/cache reservations are reported independently and never
enter the fixture total, but they compete in filesystem headroom. The pure
`calculate_envelope()` result exposes the fixture total, per-filesystem fixture
bytes, separate competing bytes, total host-memory demand and the demand for
each applicable cgroup. `calculate_envelope()` consumes resolved filesystem
identities and proves that all references for one allocation ID resolve to the
same directory by `(st_dev, st_ino)`; different mount IDs can represent a bind
alias, while a shared device alone never proves one. Verified aliases charge the
canonical allocation path once; distinct allocation IDs remain additive even on
one device. The D05 logical workspace charges are not treated as allocated
bytes or RSS estimates.

`tests/fixture` exports the package-level portion and release-record API,
including `FixturePortion`, `ObservedBacking`, `CompetingRecord` and
`ChildPortionRecord`, alongside the plan, observation, ledger and verifier
records.

`RealHostReader` is the default probe and can be replaced only for deterministic
QA through the `HostReader` protocol. Each planned backing reference is resolved
to its real path, mount identity, filesystem type, `st_dev` and directory
`st_ino`, and available bytes are computed with checked `f_bavail * f_frsize`.
Missing paths, unreadable mount data, overlays without a verified host backing,
unbound remote filesystems, unknown/untrusted filesystem types, changed
identities or filesystem types, missing observations, inconsistent alias
capacities or filesystem types on a shared device and unknown values are
refused without a reservation write. Remote provider allocations must name an
explicit local host backing path rather than infer provider capacity from the
client host. Host `MemAvailable` and every
explicitly mapped cgroup v2 `memory.max`/`memory.current` value are read in the
same probe; a verified `max` cgroup is interpreted through the known host
availability, never through an invented unlimited capacity, and an unverified
unlimited value is refused. Only a proven true cgroup v2 root (`/`) may lack
both root memory files: when both root reads are `FileNotFoundError`, a fresh
streaming `/proc/self/mountinfo` proof requires exactly one `cgroup2` mount at
`/sys/fs/cgroup` with mount root `/`, a non-symlink directory at that exact path
with inode 1, and a matching directory device identity unchanged before and
after the proof. That root marker is transient with absent limit and current
values (never a fabricated current reading), and admission uses the already
checked host `MemAvailable` as the root headroom. Both the root fallback proof
and the backing/coordination mount probes require complete mountinfo records:
each newline-terminated record has exactly one separator, at least six left
fields (positive ASCII-decimal mount and parent IDs, ASCII-decimal major:minor
device numbers, nonempty absolute root and mount point except the kernel nsfs
`mnt:[<digits>]` root identity, and nonempty mount options) plus zero or more
optional left fields, and exactly three nonempty right fields (filesystem type,
source, including valid `none`, and super options). Malformed unrelated or matching records are rejected rather than
skipped: the root fallback refuses as `UNKNOWN_CGROUP`, backing admission as
`MOUNT_UNREADABLE`, and coordination bootstrap as `LEDGER_FS_UNTRUSTED`.
Non-root paths, partial or malformed root files, permission or other I/O
errors, unreadable, ambiguous or changed proof, and unverified observations
still refuse as `UNKNOWN_CGROUP` without reservation rows. The proof is scanned
at most once for `/` per observation and never once per child cgroup.

Backing and coordination mount selection uses the visible filesystem of the
opened directory rather than mountinfo text order. Each mountinfo snapshot
rejects duplicate mount IDs and indexes complete validated records by their
positive mount ID. For a canonical resolved directory path, the probe opens it
with Linux `O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW`, reads that
descriptor's own `/proc/self/fdinfo/<fd>` with a 4096-byte limit plus one
overflow byte, and requires exactly one newline-terminated positive
ASCII-decimal `mnt_id` field. The selected snapshot record must contain the
resolved path at a path-component boundary and its major:minor device must
match the opened directory's `fstat` device, which must be a directory. The
first backing snapshot obtains available blocks and fragment size through
`fstatvfs` on the same descriptor, and both the directory and fdinfo
descriptors are closed on success and every failure path. Stacked mounts at
one mountpoint therefore resolve to the record named by the opened directory's
mount ID: a covered trusted record cannot admit a visible overlay or remote
filesystem, and a covered untrusted record cannot override a visible trusted
record. Missing, duplicated, oversized, malformed, unreadable, duplicate-ID,
device-mismatched, path-inconsistent or otherwise unavailable evidence fails
closed as `MOUNT_UNREADABLE` for backing admission and as
`LEDGER_FS_UNTRUSTED` for coordination validation/bootstrap before any anchor
or database file is created. Overlay, unbound remote, unknown or inconsistent
filesystem types, changed before/after or outstanding identities and aliases
that disagree on a shared device's filesystem type or free space keep their
existing `UNRESOLVED_OVERLAY`, `EXTERNAL_BOUND_REQUIRED`, `UNKNOWN_CAPACITY`,
`IDENTITY_CHANGED` and `INCONSISTENT_CAPACITY` refusals without reservation
rows. Both before and after snapshots validate the type and must agree. Because Linux may reuse a
mount ID after unmount, each admission still takes two fresh snapshots and
compares all observed identities rather than caching a mount ID; bootstrap and
ordinary constructor validation each take one fresh snapshot for the
coordination directory, and the root cgroup proof retains its separate strict
single-mountpoint scan. This selection requires Linux `/proc/self/mountinfo`
and `/proc/self/fdinfo`; absence or inconsistency fails closed with no textual
or prefix-only fallback.

Admission requires a caller-supplied, canonical, owned, non-symlink private
coordination directory (no group/other access) on a verified durable local
filesystem from the coordination-only allowlist `ext2`, `ext3`, `ext4`, `xfs`,
`btrfs`, `zfs` and `f2fs`; a coordination path under
`CODEGRINDER_CHECK_ARTIFACT_DIR` fails closed. Volatile `tmpfs`/`ramfs`,
`overlay`, remote, unknown or unreadable visible coordination filesystems
return `LEDGER_FS_UNTRUSTED` before any anchor or database file is created or
opened, for both `bootstrap()` and ordinary construction; established rows are
left intact. The broader backing mount policy still admits `tmpfs` and `ramfs`
only with adequate declared memory growth. First use is explicit through
`FixtureBudgetLedger.bootstrap()`, which refuses an already established
directory, creates a private regular anchor with exclusive creation and
directory sync, creates and initializes the private `budget-ledger.sqlite3`
database with SQLite `FULL` durability, and binds an unpredictable anchor
identity plus the database file identity before syncing the directory. Ordinary
`FixtureBudgetLedger(...)` opens only an established anchored database with
SQLite `mode=rw` (never creating an empty replacement), revalidates the anchor
and file identity around connection setup, and validates the bound metadata on
every open. Missing, partial, mismatched, symlinked, replaced or old unanchored
ledgers fail closed without recreating, deleting or migrating state. `FixtureBudgetLedger.admit()` uses one SQLite `BEGIN IMMEDIATE`
transaction with full synchronous commits and a finite busy timeout. Inside
that transaction it validates current ledger state, reads outstanding charges
and all persisted alias/competing identities, performs exactly one fresh host
probe (including every outstanding path), verifies each outstanding path still
matches its originally observed identity before any remap or insertion, checks
headroom for the complete path, and inserts the owner row, canonical fixture
charges, verified alias identities and competing reservations atomically.
Nested subreservations perform one ledger transaction and no host reprobe.

Every persisted byte and identity value uses canonical eight-byte big-endian
BLOB encoding, and ledger schema version 3 persists each alias and competing
charge's validated filesystem type plus the root owner's declared
`tmpfs_growth_bytes` as a canonical u64 BLOB (child rows carry no independent
growth charge). Reads reject legacy integer/text storage, malformed lengths,
unknown or conflicting alias/device types, a root growth below its unique
persisted memory-backed fixture and competing charges, a root memory total below
its declared growth, unexpected child growth and arithmetic overflow as typed
`LEDGER_CORRUPT`/`OVERFLOW` refusals, and use checked Python arithmetic rather
than SQLite numeric `SUM`. Existing version-2 databases and metadata fail closed
as `LEDGER_CORRUPT` without type guessing, migration, deletion or rebootstrap.

After alias proof and before headroom or insertion, admission computes the
minimum memory-backed growth by checked addition over each unique fixture
allocation ID and each distinct competing reservation whose observed backing
type is `tmpfs` or `ramfs`, across all devices. A declared `tmpfs_growth_bytes`
below that minimum returns `TMPFS_GROWTH_UNDERDECLARED` without writing rows or
silently increasing the plan; a larger declaration remains subject to the
ordinary host and cgroup headroom and margin checks.

Per filesystem, admission requires

`new fixture bytes + new competing bytes + outstanding ledger bytes + disk safety margin <= available bytes`.

Each outstanding allocation is counted once through its canonical charge path
after all its aliases pass identity continuity; competing charges are counted
separately. For memory and each applicable cgroup it requires

`process memory + buffers + tmpfs growth + outstanding owner memory + memory safety margin <= headroom`.

Equality is admitted; one byte short returns `DISK_HEADROOM`,
`MEMORY_HEADROOM` or `CGROUP_HEADROOM` as appropriate. A verified unlimited
cgroup uses host availability as its effective headroom, so host memory remains
the binding limit. Conservative double counting of outstanding charges or
already consumed free space may reject a run but cannot over-admit it.

Owner capabilities and distinct delegated child capabilities are generated with
the standard-library `secrets` module and are never rendered in reprs, errors or
runner output. `subreserve()` requires a nonempty caller idempotency key scoped
to the immediate parent, a canonical set of named fixture portions and one
combined memory portion. Each named portion names only a root-verified alias for
its allocation. Repeated identical `(parent, caller key)` content returns the
same child handle; changed content conflicts. New children check all direct
sibling sums and the requested fixture and memory portions against the immediate
parent's remaining portions (root charges/memory for the root, the child's own
portions for descendants). Children never add a second global disk or memory
charge.

Owner states are `active -> sealed`. Sealing is transactional and stops all new
nested charges. Release first requires a verifier tied to the sealed owner and
revision and receives the root resources with all original alias identities
(including their persisted filesystem types), competing charges with their
original identities and types, and all child envelopes. A
rejecting, unavailable or stale proof retains every charge and child row, and
no PID- or time-based expiry exists. Only after a successful revalidated proof
does one transaction delete child rows deepest-first, aliases, fixture and
competing charges and the root, so completed owners are not retained and later
validation work scales with current live reservations rather than historical
runs. Old handles after deletion receive `OWNER_INVALID` without a tombstone
table. Corrupt or ambiguous ledger rows are kept intact and fail closed with
`LEDGER_CORRUPT`; interrupted or aborted transactions recover without partial
rows. `validate_plan()`/`calculate_envelope()` cover the pure model, while the
disposable-ledger QA cases in `tests/qa/test_fixture_budget.py` cover I1-I5,
review-1 F1-F6, review-3 F1, review-4 F1/F2 and review-9 F1/F2, including
exact/one-byte boundaries, verified and rejected aliases, ordinary and verified
true-root cgroup admission and refusal paths, complete and truncated mountinfo
records for both the root proof and backing/coordination probes, visible
durable/volatile coordination selection before file creation, proof failure and
scan counts, injected-marker refusal, cgroup fallback, cross-process
serialization, nested child envelopes and direct package exports, outstanding
identity and filesystem-type continuity, tmpfs/ramfs growth refusal and exact
headroom, mixed devices, alias uniqueness, persisted type/growth validation and
schema-2 fail-closed behavior, failed and interrupted release, process exit,
bounded row materialization and transaction recovery.

```sh
python3 -m unittest discover -s tests/qa -p 'test_fixture_budget.py' -v
```

This admission ledger owns arithmetic and reservation charges only, not
measured usage, mount/runtime enforcement, peak sampling, worker cleanup or
real proof verification. Those trust and recovery boundaries remain with
A0-B (physical limits and mount verification), A0-C (sampling and peak
accounting), A0-D (worker cleanup and real release verifier) and A0 (runner
integration). Capacity can change after preflight and noncooperating host
writers need the later A0-B/A0-C controls; these deterministic tests do not
claim that any real fixture run is bounded by its plan arithmetic alone.

## D06-PRE-SYNC-B distributed synchronization wait audit

This section records the wait audit behind the R05 progress watchdog and the
closed `sync_wait` advisory diagnostic. It changes test observation only; it
does not change production host reconciliation, scheduling, protocols, explicit
timing contracts, subprocess ownership or shutdown.

### Wait audit findings and dispositions

| Path / symbol | Operation-tied observation | Classification | Disposition |
|---|---|---|---|
| `crates/quervant-distributed/src/host/tests/real.rs::wait_for_cycle_snapshot` | One expected `QVCYCLE` snapshot (single-target baseline/outage/retry-control observations) under an absolute deadline | Bounded polling of one transition | Retained for existing single-target callers; its existing deadline and malformed/EOF tests remain |
| `crates/quervant-distributed/src/host/tests/real.rs::host_real_r05_stable_cycles_and_coordinator_disconnection` | 100 additional completed reconcile cycles by the live host child (deliberately paced at 250 ms per successful cycle) | Previously a brittle 45 s aggregate deadline for a multi-progress operation | Replaced by `wait_for_stable_cycles`: 8 s inactivity watchdog renewed only by a strictly advancing, validated snapshot, plus an independent 180 s overall bound; all post-wait workspace, provider, lease, epoch, identity, disconnect/restart, retry-control and cleanup assertions retained |
| `crates/quervant-distributed/src/host/tests/real.rs` `acquire`, `wait_node_live`, `wait_node_leave`, `wait_assignments`, `wait_reader_report`, `wait_leader`, `wait_pointer_owner`, `wait_node_live_for`, `wait_assignments_for`, `wait_reader_report_for`, `wait_shard_handles` | Raw etcd/control-view state transitions with an explicit predicate | Bounded polling of one or more observable transitions under a monotonic deadline | Retained; predicates and effective budgets unchanged |
| `crates/quervant-distributed/src/host/tests/real.rs` R06 slow-lease / expiry / pause loops, R02 post-proof-loss delay, R10 quarantine observation | Actual lease TTL expiry, activation quiescence or absence of mutation over a deliberate window | Legitimate explicit timing contract or deliberate pacing/negative observation window | Retained; no blanket timeout extension |
| `crates/quervant-distributed/src/host/tests/integration_i.rs` pre-dispatch marker wait and child phase waits | Exact marker file or child stats/QV frame transition | Bounded polling of one transition by deadline | Retained |
| `crates/quervant-distributed/tests/rpc_process.rs` fixed-count 25 ms loops (N09, N11, N13, N15, N17, N18, F1-N01, F1-N02, F1-L02, F1-L03) | Child-server `SNAPSHOT` counter state after drop/cancel/deadline/connection release, or stable stall-barrier observations | Fixed-count polling used to prove async transitions | Replaced by `wait_for_snapshot` with a monotonic deadline and operation-tied predicate; effective safety budgets preserved (2.5 s, 3 s, 5 s, 6 s and 500 ms barrier window) |
| `crates/quervant-distributed/tests/rpc_process.rs::n14_server_deadline_terminates_an_active_stream`, `n15_client_deadline_and_explicit_drop_cancel_the_stream`, `n17_idle_tcp_peer_is_released_by_the_handshake_timeout`, N18 200 ms no-dispatch window | Explicit server/client deadline contract, handshake-timeout contract and negative dispatch window | Legitimate explicit timing contract or deliberate pacing | Retained; assertions and timeouts unchanged. N17's completion predicate requires `peak_connections = 1` and `active_connections = 0` within the same 6 s budget so the initial zero state cannot satisfy the wait before peer admission |
| `crates/quervant-distributed/tests/rpc/process.rs::await_ready`, `snapshot`, `stop_inner` | Bounded protocol-line framing until readiness/stats/stop sentinels under `READY_TIMEOUT`/`STOP_TIMEOUT` | Bounded protocol framing, not time polling | Retained |
| `crates/quervant-distributed/tests/control/fixture.rs` `wait_cluster_ready`, `wait_member_ready`, `wait_agreed_leader`, `wait_no_quorum`, `exact_retry`, `snapshot_retry`, `await_client_certificate_rejection`, `ExactKeyWatch::wait_progress_at_or_beyond`, `ExactKeyWatch::close_and_join` and module timeout-contract tests | Raft readiness/leader/quorum/raw retry or structured log evidence tied to an explicit budget | Bounded polling of one transition or explicit timeout contract | Retained; `RAW_BUDGET`, `STARTUP_BUDGET`, `LOG_EVIDENCE_BUDGET` and controlled-paused tests unchanged |
| `crates/quervant-distributed/tests/support/reader_real.rs` `wait_held_readers_result` / `wait_records_gone_result` and `tests/control/reader_report_real.rs` cleanup-refusal loop | Owner snapshot reader-slot/record/cleanup state | Bounded polling of one transition under an explicit deadline | Retained |
| `crates/quervant-distributed/tests/support/writer_real.rs::wait_real` | Generic predicate helper | Fixed-count 1000 x 20 ms polling (unused helper) | Converted to a 20 s monotonic deadline loop preserving the existing effective budget |
| `crates/quervant-distributed/tests/rpc_process.rs` and `host/tests/real.rs` other sleeps | Backoff, pacing between lifecycle ticks, or deliberate observation windows | Deliberate pacing | Retained; not used as proof of completion where an observable-state wait exists |

### R05 stable-cycle wait contract

`wait_for_stable_cycles` operates on the existing `FrameSource` and
`HostCycleSnapshot` `QVCYCLE` wire format. It checks
`baseline.cycles.checked_add(100)` before waiting and uses Tokio monotonic time.
Both budgets start after the accepted baseline: 8 seconds of inactivity cover
one existing 5-second child request cap plus scheduling slack, and an
independent 180-second overall bound allows the required 25 seconds of cycle
pacing plus substantial real-service work while leaving fixture cleanup
separately bounded. Each read uses the earlier deadline and rejects a frame
received at or after that deadline.

The wait processes at most 4,096 bounded lines of at most 4 KiB each in one
task with O(1) retained snapshot state and no new remote call. Benign non-`QV`
output is skipped without renewing inactivity; malformed or unknown `QV`
frames, `QVDONE`, oversized frames, EOF/closed stream, read errors, duplicate
or regressing cycles, the line cap and invariant violations fail promptly. A
positive cycle jump is legal because the child watch is latest-value.

Only a strictly advancing snapshot that satisfies every observed invariant
renews the inactivity watchdog. Every accepted snapshot requires unchanged
baseline records, tasks started, reader/writer Core opens, healthy channel
count, slot/peak values and physical dials; zero queued/unsettled tasks and
pins; and cycle-consistent control-view attempt/completion, reconcile
attempt/completion and reader/writer QPUB counters. Integer addition and
subtraction are checked before use. Invariants are evaluated before target
completion, so a later recovery frame cannot erase a transient observed
violation. The post-wait R05 workspace, provider-call, lease, epoch, identity,
Coordinator disconnection/restart, retry-control and cleanup assertions remain
unchanged.

### Framing disposition

`BoundedFrameReader::next_line_at` accepts only newline-terminated frames. Empty
EOF remains `Ok(None)`; complete LF and CRLF lines keep their existing parsing;
the 4 KiB cap is checked before accumulation. Nonempty EOF without an LF returns
a safe closed/unterminated error containing only the bounded byte count and the
sanitized frame kind, never the fragment text. `map_stable_line_result` maps that
condition to `closed_stream` with the existing bounded `sync_wait` fields, while
`read_prefixed_line`, `SelfChild`, `TestFrameSource` and capture consumers fail
before parsing or predicate invocation. Child frame producers in the host tests
already write newline-terminated `QV` frames; `ScriptedFrameSource` remains a
controlled-time timing oracle rather than a framing oracle.

Frame-kind and frame-I/O diagnostics use closed vocabularies. The static
`FrameKind` enum recognizes only the exact protocol/test tokens already emitted
or consumed by these tests (`ARM`, `MARK`, `SNAP`, `TRIGGER`, `SELECTION`,
`HEAD`, `STAT`, `HOSTOBS`, `STATUS`, and the `QV*` test frames such as
`QVCYCLE`, `QVCMD`, `QVCAP`, `QVATT`, `QVEND`, `QVTRIG`, `QVPROBE`, `QVDONE`,
`QVINS`, `QVASSIGN`, `QVI`, `QVOK` and their inspected peers) with an exact
separator or end of token; every unknown, prefixed-lookalike, malformed,
non-ASCII or overlong first token renders as `unknown`. No arbitrary child
bytes are copied into a rendered `kind=`. `FrameReadError::Io` and child-command
write/flush errors retain only a closed `FrameIoCategory` token and a bounded
byte count, never the raw `std::io::Error` message. Direct bounded-reader,
single-target, capture, command and self-child tests prove unknown tokens and
injected I/O markers never enter rendered or retained failure text while exact
known tokens, complete LF/CRLF frames, exact 4 KiB frames and positive controls
remain accepted.

The actual-duplex negative control sends a parseable target `QVCYCLE` without an
LF; it fails on the pre-fix candidate by accepting the target at the baseline
plus 100 cycles, and after repair reports `closed_stream` with `frames = 0` and
no accepted last-valid snapshot. A complete preceding valid cycle followed by an
incomplete target retains only the preceding cycle, and identical LF and CRLF
target frames remain accepted. Single-target and capture cases reject incomplete
frames before their predicates/parsers run, including an incomplete `QVEND` and
`QVCAP` header; complete captures remain accepted. Direct bounded-reader cases
cover empty EOF, LF/CRLF, the exact 4 KiB boundary, one byte over cap, a trailing
CR without LF and safe error text that never exposes fragment bytes, and a
`SelfChild` shell control confirms no fragment leakage.

### N17 admission-before-release

`n17_idle_tcp_peer_is_released_by_the_handshake_timeout` first records a fresh
server baseline with `active_connections = 0` and `peak_connections = 0` and
asserts that this initial zero does not satisfy its wait predicate. After
sending the partial TLS peer it waits within the existing single 6-second budget
for one snapshot with the monotonic `peak_connections = 1` and
`active_connections = 0`, then performs the existing valid-client negotiation and
cleanup. A fast admit-and-release satisfies the predicate, while the pre-fix
`active_connections == 0` predicate could complete before the raw peer was
admitted and leave the valid client to hit its connection deadline. Other
`wait_for_snapshot` callers were audited and do not accept an equivalent
pre-operation default state for the transition they prove; production timeout
contracts, delays and budgets are unchanged.

### Advisory diagnostic vocabulary

A stable-wait failure emits one bounded `sync_wait` observation through the
existing private test-diagnostic writer before a fixed safe panic. Diagnostic
write failure cannot change the test verdict or cleanup. No raw frame,
arbitrary error, path or panic text is serialized.

Closed `phase`: `stable`.

Closed `reason`: `inactivity`, `overall_expiry`, `duplicate_or_regression`,
`malformed_frame`, `oversized_frame`, `unknown_qv_frame`, `closed_stream`,
`read_error`, `frame_cap`, `invariant`.

Closed `invariant`: `none`, `cycle_overflow`, `records`, `tasks_started`,
`queued`, `unsettled_tasks`, `pins`, `reader_core_opens`, `writer_core_opens`,
`authority_channels`, `peak_reader_slots`, `peak_writer_slots`,
`peak_materialization_slots`, `control_physical_dials`,
`control_view_attempts`, `control_view_completions`, `reconcile_attempts`,
`reconcile_completions`, `reader_qpub_reads`, `writer_qpub_reads`.

Numeric fields are clamped to `0 <= value < 2**63` for the validator without
affecting assertions: target/baseline cycles, explicit `last_valid_present`
(0 or 1) and bounded last-valid cycle, view, reconcile, QPUB, authority,
physical-open, slot/peak, physical-dial and resource counters, plus `frames`,
`elapsed_ms` and `idle_ms`. Missing last-valid observation is explicit
(`last_valid_present = 0` with zero counters). The validator in
`tests/qa/publication_diagnostics.py` revalidates this closed schema at both
the direct and relay boundaries. Absent, malformed, unsafe or oversized
advisory diagnostics never change the exact four-field `result.json`, exit
status, per-case outcomes, no-replace publication, standalone cleanup or
runner classification.

The closed `case_probe` advisory kind records test-local phase/outcome evidence
for F2 diagnostics without production instrumentation or extra remote reads.
Its closed `phase` set is `authority_t1_second_publish`,
`authority_t3_second_publish`, `authority_t5_second_publish`, `writer_publish`,
`placement_setup`, `placement_negative`, `placement_local_open`,
`placement_guarded_drain`, `placement_cleanup`, and the R09 milestones
`r09_one_setup`, `r09_one_parked`, `r09_one_bound`, `r09_one_release`,
`r09_one_settlement`, `r09_one_cleanup`, `r09_two_setup`, `r09_two_parked`,
`r09_two_bound`, `r09_two_release`, `r09_two_settlement` and
`r09_two_cleanup`; its closed `outcome` set is `begin`, `complete`, the fixed
publication categories (`committed_current`, `committed_historical`,
`conflict`, `rejected`, `outcome_unknown`, `cancelled`, `failed_*`,
`unknown_result`), and the fixed `call_error_*` categories for typed
control/RPC errors. T1/T3/T5 second-publication assertions report the
exhaustive `PublicationCallResult`/`ReconcileOutcome` category and never format
`Debug` response content; writer publication records the typed call result
before its existing `expect`/`CommittedCurrent` assertion; placement D2 records
bounded phase milestones before and after setup, negative no-owner checks,
local-owner open, guarded drain and cleanup. The same closed schema is
revalidated at the direct helper and relay boundaries, and advisory retention
failure cannot change the original test verdict or result protocol.

### R09 phase diagnostic contract

`run_r09_case` emits the same closed `case_probe` events for its one-permit and
two-permit variants at six existing boundaries. `begin` is emitted immediately
before the existing phase work and `complete` only after those existing
assertions succeed:

- `setup`: before `prepare_rig` through installation of the proxy delay rule.
- `parked`: child start through the observed GET, enrolment and reader
  assignment.
- `bound`: HEAD command through the one- or two-permit assertions.
- `release`: the existing release notification.
- `settlement`: the DONE frame, settled counters, forwarded HEAD, reader report
  and upstream GET assertions.
- `cleanup`: before graceful stop through `proxy.stop` and `rig.finish`.

The second variant's `r09_two_setup` `begin` replaces the first variant's final
`r09_one_cleanup` `complete` as the retained last event, because the advisory
parser retains only the last snapshot per kind. A failure inside a phase leaves
that phase's `begin` as the last retained event until its assertions complete.
The full successful sequence is 24 small JSON lines, well within the existing
16,384-byte observation cap even with other retained events; it adds no service
request, polling iteration, per-frame event or task. The existing runner owns
the private observation file and cleanup, and malformed, missing, forbidden,
oversized or non-writable advisory evidence cannot change the verdict, exact
four-field `result.json`, exit status, per-case entry or cleanup. The advisory
helper never fabricates `result.json`; the unchanged parent publication runner
continues to own the journaled artifact directory and result protocol.

The native test
`host::tests_real::r09_probe_phase_events_are_closed_and_survive_failure`
exercises the exact emission seam in an isolated child process with a private
mode-0600 observation file. The negative child completes the one-call sequence
and the two-call `bound` milestone, then fails deliberately with a fixed safe
sentinel before `two_release`; its parent requires exit 101, the exact ordered
closed events, `r09_two_bound complete` as the last phase, no later phase, no
sentinel in the observation file and cleanup of the private file and directory.
The positive control emits both complete sequences with exit 0. These controls
prove the producer and validator only; a synthetic diagnostic cannot establish
the cause of the historical R09 failure below.

### Causal limits

The historical D05-G2 R05 failure cause was not established from the available
evidence, and the shared panic location and total Cargo duration did not prove
which phase stalled or whether the 45-second aggregate limit was reached. One
unchanged-candidate `bash tests/distributed/run-publication.sh --host-smoke`
diagnostic passed all eight host-smoke cases including R05 and both R05 retry
controls; that is non-reproduction for that single run only and does not
explain or discharge the historical failure. The deterministic paused-time
negative control proves that the old 45-second aggregate wait rejects a valid
100-cycle stream delivered over 100 seconds; it is not evidence that the
historical failure took that path.

### Retained F2 failure classifications

Before review, one default-feature all-targets coding run retained six separate
`authority_rpc_native` failures and one full publication run retained one real
placement failure. These identities and observations remain distinct:

- `authority_rpc_native_t1_mtls_authentication_revocation_and_fresh_channel`:
the second publish's `CommittedCurrent` assertion failed at line 1496; the actual
returned outcome was not retained. Classification: UNKNOWN historical failure.
- `authority_rpc_native_t3_roundtrip_reply_validation_and_message_limit`: the
second publish's `CommittedCurrent` assertion failed at line 1765; the actual
returned outcome was not retained. Classification: UNKNOWN historical failure.
- `authority_rpc_native_t4_bounds_cancellation_and_channel_reuse`: joining a
released held entry call exceeded its finite join watchdog at line 2349
(`Elapsed(())`). Classification: UNKNOWN historical failure.
- `authority_rpc_native_t5_revocation_takeover_and_historical_boundary`: the
second publish's `CommittedCurrent` assertion failed at line 2941; the actual
returned outcome was not retained. Classification: UNKNOWN historical failure.
- `authority_rpc_native_t6_post_inner_verification_failure_negative_and_positive_controls`:
the positive-control hold observed `inner_current = 0` rather than the expected
increment to 1 at line 3840. Classification: UNKNOWN historical failure.
- `authority_rpc_native_t9_raw_server_envelope_and_capability_matrix`: the valid
raw capability-3 publish returned tonic `Cancelled` with transport
`TimeoutExpired` at line 4281. Classification: UNKNOWN historical failure.
- `local::reader_real::placement_real_d2_guarded_drain_uses_real_owner_and_authority`:
the full publication runner recorded exit 101, `CASE_COMMAND_UNKNOWN`,
`EXIT_101`, sanitized diagnostics `kind=panic`, `process=unknown` with no
location, and elapsed 5 s. Classification: UNKNOWN historical failure.
- `local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans`:
a first final-candidate publication run failed at the shared initial
`publish_generation` call's `CommittedCurrent` assertion in
`tests/support/writer_real.rs:1089`; the actual returned outcome or call-error
category was not retained. A later writer-only subset and complete publication
run passed for their own runs without establishing the failed run's cause.
Classification: UNKNOWN historical failure.
- `host::tests_real::host_real_r09_live_in_flight_bound_and_recovery`: a first
final-candidate publication run recorded exit 101, delegated outcome `UNKNOWN`,
reason `CASE_COMMAND_UNKNOWN`, elapsed 5 s, and sanitized diagnostics
`failure {kind: panic, process: unknown}` with no source location.
Classification: UNKNOWN historical failure. A later bounded
`bash tests/distributed/run-publication.sh --host-smoke` diagnostic passed that
case, and the complete final publication rerun passed for its own run; those
later runs do not establish the failed run's cause.

For every authority identity the retained observation is the failed assertion
outcome (T1/T3/T5 second publication, T4 held-call join expiry, T6
`inner_current` mismatch, T9 typed `Cancelled`/`TimeoutExpired`), while the
exact returned publication category or discriminating phase/counter detail
for those historical runs remains missing. For placement D2 the retained
observation is a location-free `CASE_COMMAND_UNKNOWN` panic, so its last
completed phase remains missing. For writer R04 the retained observation is
the shared assertion's exit 101, so its typed publish outcome or call-error
category remains missing. For host R09 the retained observation is the
location-free `CASE_COMMAND_UNKNOWN` panic and 5 s exit 101, so its failing
phase and cause remain missing. No new authorized diagnostic rerun on this
candidate has reproduced any of these historical failures; the closed
`case_probe` observations above make a future repeat report its phase/outcome
without assigning a cause to the earlier failures.

Each of these later had a passing run, and on the unchanged reviewed head
`50481925109973fbdc4d1257bc67e636de1daec6` one diagnostic invocation of
the exact default-feature all-targets command passed in 26 s (including all six
authority identities), followed sequentially by one full publication-runner
invocation that passed in 1690 s with the placement case reported `ok`. Those
later passes are non-reproduction for their own runs only: they do not establish
whether the retained failures were scheduling pressure, harness behavior, test
defects or production behavior. No in-scope test defect was demonstrated for F2,
and no production or runner repair is implied; the retained failures remain
unresolved for maintainer disposition and are not classified as flaky,
pre-existing, fixed or environmental.

### Retained native-suite listener rebind observation

An independent VERIFY coverage run (`cargo llvm-cov --locked -p
quervant-distributed --all-targets --all-features --no-cfg-coverage
--fail-under-lines 85`) exited 101 during native test execution before a
coverage result was emitted: 1,288 passed, one failed and 109 ignored. The
failing case was
`host::tests_real::integration_i::listener_support_stop_propagates_panics_and_reaps_delayed_tasks`.
Its scripted relay-child and listener-accept panics were expected injections;
the decisive failure was `AddrInUse` (os error 98) when rebinding the aborted
refusing-listener port at `integration_i.rs:1793`. The available assertion does
not identify which socket held that port. The other consumers of the same
fixtures are the real integration cases at lines 2867 and 4569. Classification:
UNKNOWN historical failure. One unchanged-candidate exact-case diagnostic run
(`timeout --signal=TERM --kill-after=5s 360s cargo test --locked -p
quervant-distributed --all-features --lib
host::tests_real::integration_i::listener_support_stop_propagates_panics_and_reaps_delayed_tasks
-- --exact`) executed one test and passed (1 passed, 0 failed, 0.11 s, exit 0).
That is non-reproduction for that single run only; it does not identify the
occupying socket or assign a fixture, port-collision, `TIME_WAIT`, environmental
or flaky cause, so the VERIFY failure remains UNKNOWN. The fixture ownership,
stop/reap contracts, live-port refusal and post-stop port-reuse assertions are
unchanged, and no fix is claimed for an unproved cause.

### Retained historical failure reconciliation

Every retained failure below remains a separate historical observation. Later
passing runs establish only their own executions; they do not reconstruct the
missing original outcome, phase or socket owner, and no identity is labelled
flaky, pre-existing, environmental or fixed. The R09 phase producer and the
other closed `case_probe` producers can report a future repeat, but they cannot
retroactively assign a cause to an earlier run.

| Retained identity | Original failed assertion or typed result | Evidence absent from the original run | What later runs establish | Status and required independent observation on a future repeat |
|---|---|---|---|---|
| Authority T1 (line 1496) | Second publish's `CommittedCurrent` assertion failed. | Typed `PublicationCallResult` outcome and independent effect/non-effect proof for that attempt. | Later default-feature all-targets and complete publication runs, and VERIFY attempt 18, passed for their own runs. | Cause UNKNOWN. A repeat requires the closed `authority_t1_second_publish` category plus root-observed `CURRENT`/intent state showing whether any second write or revision occurred. |
| Authority T3 (line 1765) | Second publish's `CommittedCurrent` assertion failed. | Typed publication outcome or call-error category and independent pointer-effect proof. | Same later passes as T1; they do not identify this original outcome. | Cause UNKNOWN. A repeat requires the closed `authority_t3_second_publish` category and independent root/authority state. |
| Authority T4 (line 2349) | Released held-entry call join exceeded its finite watchdog with `Elapsed(())`. | Held-call/join phase, cancellation and acknowledgment state, and independent request-completion evidence. | Later all-targets and publication runs passed their own T4 executions. | Cause UNKNOWN. A repeat requires the exact join/hold phase, typed held-call outcome and independent server request or acknowledgment observation. |
| Authority T5 (line 2941) | Second publish's `CommittedCurrent` assertion failed. | Typed publication outcome or call-error category and independent effect/non-effect proof. | Later all-targets, complete publication and VERIFY attempt 18 passed for their own runs. | Cause UNKNOWN. A repeat requires the closed `authority_t5_second_publish` category plus independent root/authority state. |
| Authority T6 (line 3840) | Positive-control hold observed `inner_current = 0` instead of incrementing to 1. | Ordered inner-verification observations, timing/phase, and independent raw etcd state for that positive control. | Later all-targets and publication runs passed their own T6 executions. | Cause UNKNOWN. A repeat requires the exact phase and ordered inner-current observations plus independent etcd/quarantine state. |
| Authority T9 (line 4281) | Valid raw capability-3 publish returned tonic `Cancelled` with transport `TimeoutExpired`. | Server-side receipt/status or completion evidence distinguishing server cancellation from client deadline. | Later all-targets and publication runs passed their own T9 executions. | Cause UNKNOWN. A repeat requires the closed call-error category plus independent server receipt/completion or raw transcript evidence. |
| Placement D2 | Publication runner recorded exit 101, `CASE_COMMAND_UNKNOWN`, `EXIT_101`, panic with `process=unknown`, no location, elapsed 5 s. | Last completed placement phase, exact guarded outcome and root effect/non-effect detail. | A later full publication run reported placement `ok`, and VERIFY attempt 18 passed its own roster. | Cause UNKNOWN; the single location-free panic cannot be assigned to a phase. A repeat requires the retained `case_probe` phase and exact failing assertion/typed guarded outcome with independent desired/pointer/charge/probe state. |
| Writer R04 (`tests/support/writer_real.rs:1089`) | Shared initial `publish_generation` call failed its `CommittedCurrent` assertion. | Typed publish result or call-error category and independent provider/root effect. | Later writer subset, full publication and VERIFY attempt 18 passed for their own runs. | Cause UNKNOWN. A repeat requires the `writer_publish` closed category before the assertion plus independent root/provider state. |
| Host R09 | Publication runner recorded exit 101, delegated `UNKNOWN`, `CASE_COMMAND_UNKNOWN`, elapsed 5 s, panic with `process=unknown`, no location. | Which of the one-call/two-call milestones failed, the assertion outcome and fixture effects. | One bounded `--host-smoke` diagnostic and later complete publication/VERIFY runs passed for their own runs. | Cause UNKNOWN. A future repeat requires the last retained `r09_one_*` or `r09_two_*` phase, the failing assertion location and independent child/provider/cleanup effect evidence. A phase marker alone is not causal proof. |
| Listener CHECK-2 (`integration_i.rs:1793`) | `AddrInUse` (os error 98) rebinding the aborted refusing-listener port after stop/reap. | Which socket held the port and its owner/lifecycle state. | One unchanged exact-case diagnostic passed in 0.11 s; later VERIFY attempt 18 coverage passed its own run. | Cause UNKNOWN. A repeat requires an independent socket-owner observation and fixture/task lifecycle evidence; without one the fixture-ownership decision remains with A0-F/maintainer. |
| Historical D05-G2 R05 | Shared panic location and total Cargo duration only. | Which R05 phase stalled and whether the old 45-second aggregate wait expired. | One `--host-smoke` diagnostic passed R05 and both retry controls; deterministic paused time proves the old aggregate limit rejects 100 cycles delivered over 100 s. | Cause UNKNOWN, treated separately from the F2 identities. A repeat requires the closed `sync_wait` reason/invariant/counters or exact stalled child-phase observation; a shared panic site is insufficient. |

No new authorized diagnostic run repeats the exhausted authority, placement,
writer, R09 or listener probes to seek a pass, and no historical failure is
presented as causally closed by green local or hosted checks. Every mandatory
local roadmap check still runs on the final candidate; hosted `FULL` and the
unknown-cause identities require independent VERIFY and maintainer disposition
where stated.
