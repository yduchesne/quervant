# D04 — Publication Authority implementation roadmap

version: 2
roadmap-revision: d04-v1
base-branch: main
command-timeout-seconds: 7200
merge-mode: manual
required-checks:
- rust

<!--
D04-ARCH is an external documentation prerequisite; merge it before running this roadmap. The binding design and shared planning rules are in D04-PUBLICATION-AUTHORITY.md. The ordered items below are the twelve approved implementation PRs. Do not treat status as merge evidence. The operator maintains status annotations after verified merge. The roadmap, approved design and grind.toml are operator-owned and outside implementation-agent Allowed Paths. CR-1 through CR-3 are approved and incorporated into the architecture and this roadmap. Each PR's Checks are mandatory executable local gates; runners introduced by that PR must exist, execute real Rust tests and propagate failures before these commands run. See AGENTS.md and docs/QA_EXECUTION_POLICY.md for applicable checks and environment setup.
-->

## D04-A: ObjectStore conditional-update contract

### Status
PENDING

### Goal
Implement the approved provider-neutral ConditionalObjectStore extension and exact-token API in quervant-objectstore, preserving the existing immutable ObjectStore and standalone behavior. D04-ARCH must already be approved and merged; inspect the current architecture and provider baseline. Own the first fail-closed D04 real-RustFS runner and hosted test selection.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- none

### Acceptance
- Versioned reads return coherent bytes and an opaque namespace/key-bound token; strict create-if-absent and exact-token CAS distinguish Conflict, Rejected and OutcomeUnknown, without hidden retries.
- Default-off conditional_versioned_update capability; unsupported configurations fail closed. In-memory and S3 adapters implement the approved API and transfer/integrity checks.
- Native Rust and actual pinned RustFS tests execute competing writes, stale tokens, coherent reads, read-after-write, distinct revision-bearing images and ambiguous responses; STOP if required semantics are unproven.
- Deliver tests/rustfs/run-d04.sh as a real test runner (not startup-only or SKIP-success), preserve existing CI gates and existing standalone regressions; support local owned fixture and hosted service configuration.

### Allowed Paths
- crates/quervant-objectstore/src/**
- crates/quervant-objectstore/tests/**
- crates/quervant-objectstore/Cargo.toml
- Cargo.lock
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo clippy --locked -p quervant-objectstore --all-targets -- -D warnings
- cargo test --locked -p quervant-objectstore --all-targets
- cargo clippy --locked -p quervant-objectstore --all-targets --all-features -- -D warnings
- cargo llvm-cov --locked -p quervant-objectstore --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-objectstore --all-features --no-deps
- git diff --check
- bash tests/rustfs/run-d04.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-B: Storage credential isolation

### Status
PENDING

### Goal
Qualify actual provider-enforced Administrator, Authority, Writer and Reader boundaries. Use the approved canonical authority/data namespaces, including Authority-only immutable intent and history metadata. Direct writer upload is create-only; no trusted promotion fallback without a new architectural decision.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-A

### Acceptance
- Real RustFS scoped principals demonstrate allowed operations and raw-API denial of pointer writes by nodes, overwrite/delete of immutable data and metadata, unconditional creation, copy/multipart and other available bypasses, and unauthorized IAM administration.
- Negative tests demonstrate unchanged bytes and positive controls; provider policies, not cooperative Rust interfaces, enforce the boundary. Qualify definitive absent-key reads under the actual scoped credentials, without treating access denial as absence.
- Extend the real D04 RustFS runner and hosted suite. STOP on inadequate provider support; no runtime root credentials, credential broker or remote GC.

### Allowed Paths
- crates/quervant-objectstore/tests/**
- crates/quervant-objectstore/Cargo.toml
- Cargo.lock
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/05-STORAGE-GC.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md

### Checks
- cargo fmt --all -- --check
- cargo clippy --locked -p quervant-objectstore --all-targets -- -D warnings
- cargo test --locked -p quervant-objectstore --all-targets
- cargo clippy --locked -p quervant-objectstore --all-targets --all-features -- -D warnings
- cargo llvm-cov --locked -p quervant-objectstore --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-objectstore --all-features --no-deps
- git diff --check
- bash tests/rustfs/run-d04.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-C: Publication pointer and state machine

### Status
PENDING

### Goal
Implement the approved pure Rust publication module, typed identities, canonical shard keys and bounded QPUB v1 pointer codec. Include committed publication and intent descriptors, deterministic shard-scoped RecoveryOperationId and GrantId, and the approved recovery semantics. Settle exact codec/API details in the plan; no operational I/O or activation.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-B

### Acceptance
- Canonical encoding, checked counters, state/identity consistency and fail-closed malformed/corrupt/versioned record rejection.
- Pure InstallOwner, PublishGeneration, BeginRecovery and FinishRecovery transitions preserve or advance exactly the approved fields; verify owner/epoch/recovery/revision/base conditions and no-op behavior.
- Native tests cover canonical keys, independent candidate manifest addressing, legal/illegal transitions, stale identities, deterministic recovery source/target identity binding and overflow. Standalone data formats unchanged.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/05-STORAGE-GC.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check

## D04-P1: Catalog provisioning lifecycle

### Status
PENDING

### Goal
Extend D02 catalog and D03 managed-placement admission with irreversible Provisioning/Provisioned states and bounded durable per-index provisioning progress. Define the canonical initial allocation and recovery-control records and keys; typed leader-fenced begin/progress/finish metadata operations, including their atomic initial-domain/progress update. No ObjectStore writes, grant issuance, operational recovery or activation.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-C

### Acceptance
- Freeze schema/routing on begin; allow rename, disallow unprovisioned deletion and rollback once admitted.
- Durable bounded canonical bitmap, exact operation binding, monotonic progress and guarded finalization; deterministic and real etcd tests cover delete/schema races, stale leaders, replay and ambiguity.
- Establish or confirm both exact generation-1 initial metadata domains alongside each shard progress bit in a single bounded guarded transaction. Test partial/ambiguous initialization, wrong generation, lost confirmed metadata and replay; no reset of a confirmed domain.
- Preserve valid desired assignments through lifecycle changes; no grants/publication before confirmed Provisioned and no readiness claim.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/catalog/**
- crates/quervant-distributed/src/control/**
- tests/etcd/run.sh
- tests/distributed/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/D02-CATALOG-TOPOLOGY.md
- docs/distributed/D03-COORDINATOR-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-P2: Durable shard authority initialization

### Status
PENDING

### Goal
Compose D04-P1 admission, initial allocation/recovery records and progress with D04-A/B/C strict conditional creation of initial shard authority pointers. Deliver a reusable fail-closed combined etcd/RustFS test runner at tests/distributed/run-publication.sh and applicable hosted real-service integration. No grants or data publication.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-P1

### Acceptance
- No pointer creation before confirmed durable admission; reconcile ambiguous creates, confirm exact initial pointer and both explicit initial metadata domains, and set the progress bit through the guarded D04-P1 operation. Confirm every expected shard before Provisioned.
- Concurrent initializers, partial completion, crash between stores, Coordinator failover, missing confirmed pointer and inconsistent state tested on actual etcd and RustFS.
- Missing or inconsistent confirmed pointer, allocation or recovery record fails closed; no pointer overwrite, implicit recreation, rollback or remote deletion.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/control/**
- crates/quervant-distributed/src/catalog/**
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/D02-CATALOG-TOPOLOGY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-D: Durable writer grant allocation

### Status
PENDING

### Goal
Extend the Coordinator with the approved per-shard durable allocation record, deterministic shard-scoped grant identity, exact desired assignment and schema/routing binding. Reuse D03 pinned reads and fenced transactions. Extend the explicit durable allocation record established in D04-P1/P2; reuse the initial NORMAL recovery gate. No pointer writes.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-P2

### Acceptance
- Grant allocation requires confirmed Provisioned catalog state, current eligible incarnation/assignment, existing allocation record and explicit NORMAL recovery gate matching the pointer/allocation generation; valid unchanged grant reused across leader failover.
- Durable high-water mark, checked non-reused epochs, exact allocation/gate transaction guards, ambiguity handling and fail-closed missing/inconsistent state even if no grant was installed; no implicit creation, repair or reset.
- Deterministic and real etcd tests cover allocation concurrency, replay, stale leadership, assignment/node change, recovery-domain consistency and failover; actual cross-store reads tested where required.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/control/**
- crates/quervant-distributed/src/catalog/codec.rs
- crates/quervant-distributed/src/catalog/store.rs
- crates/quervant-distributed/src/catalog/provisioning_tests.rs
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/D03-COORDINATOR-PLACEMENT.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-E: Writer ownership installation

### Status
PENDING

### Goal
Implement the trusted Coordinator-only install_owner operation through Publication Authority. Validate exact latest grant, matching explicit NORMAL recovery gate and current leadership/placement from a fresh pinned snapshot; one exact-token CAS per invocation; bounded read-only reconciliation. No generation publication or writer activation.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-D

### Acceptance
- Legal ownership installation preserves complete committed descriptor, including publication/intent identities; exact matching admissible installed grant confirms without rewriting.
- Deterministic and actual etcd/RustFS tests cover competing serialization orders, stale/superseded grants with fresh tokens, incarnation change, leadership loss, cancellation and lost acknowledgments.
- Honor the approved cross-store temporal guarantee; no blind retry, arbitrary replacement pointer or instantaneous lease-based revocation claim.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/control/**
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-F: Core publication preparation

### Status
PENDING

### Goal
Implement the distinct cluster-neutral ExternalPublicationWriter, exact base/candidate descriptors, shared immutable preparation/verification/materialization and generation-plus-digest remote manifest addressing. Preserve standalone writer and existing local/binary formats. No cluster dependencies in core; no external-mode remote pointer mutation.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-E

### Acceptance
- Explicit empty/exact committed base; at most one pending candidate, blocked mutation admission, synchronous cancellation-safe poisoning and exact local confirmation; rejected/unresolved candidate requires authoritative reopen.
- Independent bounded verification and explicit-generation hydration reuse actual core helpers, preserve local CURRENT v1 and cache/schema/feature/sidecar checks, enforce canonical digest-addressed dependency keys and caller-controlled transfer/aggregate bounds, and never choose another generation or upload local CURRENT.
- Native tests and real RustFS execute competing candidates, exact data materialization, standalone regressions, no-op, pending state, cancellation, and absence of remote pointer mutation.

### Allowed Paths
- crates/quervant-core/src/remote/**
- crates/quervant-core/src/index/**
- crates/quervant-core/src/lib.rs
- crates/quervant-core/tests/**
- crates/quervant-core/Cargo.toml
- Cargo.lock
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/05-STORAGE-GC.md
- docs/distributed/02-INGESTION.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- crates/quervant-distributed/Cargo.toml
- tests/distributed/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo clippy --locked -p quervant-core --all-targets -- -D warnings
- cargo test --locked -p quervant-core --all-targets
- cargo clippy --locked -p quervant-core --all-targets --all-features -- -D warnings
- cargo llvm-cov --locked -p quervant-core --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-core --all-features --no-deps
- git diff --check
- bash tests/rustfs/run-d04.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-G1: Durable publication metadata

### Status
PENDING

### Goal
Implement immutable Authority-only intent/history records, canonical codecs and keys, exact create/confirm and read-only historical reconciliation. Preserve-before-advance helpers must accept only validated authoritative committed observations. No CURRENT advancement.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-F

### Acceptance
- Exact scoped operation identity and admitted request/owner/descriptor binding; same identity with differing content rejected.
- Native and actual RustFS tests cover strict immutable creation, identical confirmation, conflict, ambiguous creation and complete current/historical operation matching.
- Read-only reconciliation logic confirms the exact original request/intent through CURRENT or required history and distinguishes prior application, proven nonapplication and unknown outcomes. No intent existence, candidate upload or higher generation alone establishes a commit; missing/corrupt required metadata fails closed. A stale admission or later CAS conflict alone cannot resolve an earlier uncertain attempt.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/05-STORAGE-GC.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- tests/distributed/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/rustfs/run-d04.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-G2: Fenced generation publication

### Status
PENDING

### Goal
Compose approved publication request and transport-independent trusted node/incarnation context, exact grant/owner/recovery/revision/base admission, independent verification, history preservation, durable intent and retain-all protection with one exact-token CAS per invocation. Expose separate authorized read-only reconcile_publication using D04-G1 outcome logic. No public writer traffic before D04-H/I and D05.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-G1

### Acceptance
- Current leadership and exact eligible grant/owner, frozen catalog, explicit NORMAL recovery gate matching the pointer/allocation generation, NORMAL pointer state, exact base/revision and next generation; no implicit rebase or arbitrary pointer.
- Confirm prior history and exact intent before CAS; independent verified immutable dependencies, no remote deletion/claims; reconcile exact operation using CURRENT/history/intent, distinguish historical success from continued admission.
- Historical confirmation is authorized for the original authenticated node/incarnation's own intent or trusted Coordinator/Authority recovery, independent of current writer admission; no arbitrary history access, CAS, admission or reactivation.
- Deterministic and actual etcd/RustFS tests cover races, stale/replayed requests, conflict after prior uncertainty, incomplete/corrupt dependencies, lost acknowledgments, subsequent generations, unauthorized/inaccessible history, cancellation and no false durable acknowledgment.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/control/**
- crates/quervant-distributed/src/service/**
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/05-STORAGE-GC.md
- docs/distributed/02-INGESTION.md
- docs/distributed/09-SERVICE-PROTOCOLS.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-H: Recovery-generation barriers

### Status
PENDING

### Goal
Extend the provisioned durable per-shard recovery gate with privileged closed operational phases and exact deterministic source/target operation binding; verify all ordinary grant/installation/publication paths enforce the gate and matching generation. Implement BeginRecovery, post-barrier verification, authorized allocation-domain reset, FinishRecovery and fenced admission reopening. No full disaster recovery or node activation.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-G2

### Acceptance
- Ordinary failover never advances recovery generation; close admission before CAS, preserve committed descriptor, clear owner, verify post-barrier state and reset allocation only under matching confirmed barrier.
- Confirm NORMAL pointer and reconciled allocation domain before reopening; successor resumes same operation; reject stale/reused recovery identities and previous-generation grants even with higher epochs.
- Deterministic and actual etcd/RustFS tests cover interruptions, stale controllers/grants, publication/barrier races, ambiguous acknowledgments, counter exhaustion, gate and reset authorization. Restore quiescence and cluster-wide reconciliation remain D14.

### Allowed Paths
- crates/quervant-distributed/src/publication/**
- crates/quervant-distributed/src/lib.rs
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/tests/**
- Cargo.lock
- crates/quervant-distributed/src/control/**
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D04-I: Cross-component correctness

### Status
PENDING

### Goal
Exercise completed D04 components with a reusable integrated Rust fixture, real authenticated three-member etcd and pinned scoped RustFS, actual core writers, and bounded deterministic Rust state exploration. This is an integration PR, not unfinished component implementation or full Search Node deployment.

Read docs/distributed/D04-PUBLICATION-AUTHORITY.md and the applicable normative design and QA documents before planning. D04-ARCH must have merged; follow its approved CR-1 through CR-3 resolutions. The operator owns roadmap/status and architecture decisions; Codegrinder owns the listed terminal Checks, commit/push, review and merge coordination. The coding plan must assign focused tests and any distinct nonduplicative additional required gates without replaying the entire orchestrator matrix.

### Dependencies
- D04-H

### Acceptance
- Executable scenario families cover provisioning, actual-document writer handoff, concurrent candidates, historical reconciliation, Coordinator failover and recovery barriers; verify authoritative bytes and document-level results.
- Bounded exploration asserts pointer/owner/generation monotonicity, committed-data preservation, stale recovery rejection, no false confirmation and no normal publication during recovery using actual transition functions.
- Integrate real suite execution into the standard runners and CI, preserve all existing gates, and require all component PRs already merged. STOP for architectural counterexample or production-component redesign; narrow test/fixture/runner corrections only within this roadmap scope. Production fixes outside Allowed Paths require a separately reviewed change.

### Allowed Paths
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/src/publication/tests/**
- crates/quervant-distributed/src/publication/mod.rs
- tests/rustfs/**
- .github/workflows/ci.yml
- tests/qa/test_workflow.py
- tests/qa/test_classifier.py
- tests/qa/classify.py
- tests/etcd/run.sh
- tests/distributed/**
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- crates/quervant-distributed/src/**
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- crates/quervant-distributed/Cargo.toml
- Cargo.lock
- tests/etcd/**
- tests/qa/**
- tests/toolchain/**
- install.sh

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'
