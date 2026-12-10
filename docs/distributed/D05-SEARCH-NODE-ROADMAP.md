# D05 — Search Node shard lifecycle implementation roadmap

version: 2
roadmap-revision: d05-v2
base-branch: main
command-timeout-seconds: 7200
merge-mode: auto
required-checks:
- rust

<!--
D05-ARCH (docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md) is a separately reviewed external design prerequisite, and the completed D04 roadmap and its close-out are external merged prerequisites. Do not launch execution before those approvals and merges; D05-ARCH must settle the proposed decisions. The nine stable IDs below describe implementation scope and are not GitHub PR numbers. Dependencies refer only to earlier items in this file. No Codegrinder fixture declarations are used; the existing self-contained owned-or-external Quervant real-service test runners provide prerequisites. Required hosted rust is the existing aggregate gate; auto merge still requires independent review and all required checks. Each PR owns its acceptance, actual test discovery, runner selection and failure propagation. Preserve all inherited QA, coverage and safety gates. The maintainer owns the roadmap and statuses; never edit them to pass an implementation step.
-->

## D05-A: Durable incarnation enrolment and authenticated caller binding

### Status
PENDING

### Goal
Implement the approved trusted durable node enrolment contract using the authenticated D01 SearchNode principal, exact D03 live node/incarnation and fenced Coordinator admission. Preserve the distinction between a current eligible caller and an authenticated historical identity authorized only for its own D04 intent. Do not wire production publication RPCs or introduce credential provisioning services in this PR.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- none

### Acceptance
- Canonical durable enrolment binds one incarnation-specific principal to the exact cluster/node/incarnation and verified role through a trusted fenced operation; immutable binding, replay, conflicting identity, stale membership and wrong-cluster checks fail closed. No caller-supplied identity, credential or grant mints a caller.
- Re-observation after restart/failover and ambiguous writes uses exact persisted binding, never implicit rebinding; a new incarnation cannot inherit an older identity. Historical authorization does not grant ordinary admission or expose another owner's intent.
- Preserve sealed PublicationCaller and recovery authorization; do not deliver unrestricted constructors, root/Authority credentials to nodes, or production transport dispatch. The approved external provisioning/revocation boundary is explicit.
- Native adversarial and actual authenticated etcd tests discriminate exact binding, authorized enrolment, conflicting/replayed/stale claims, concurrent fenced control and restart. Extend tests/etcd/run.sh to execute the owned real suite, failing on missing/zero tests and preserving existing suites; test runner selection under normal CI.
- Exercise exact enrolment replay and lost acknowledgments with unrelated historical bindings present. Assert one durable binding, zero additional bindings or rebindings on replay, and bounded lookup work independent of unrelated history under the approved key design. Verify stale membership still denies current admission.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/09-SERVICE-PROTOCOLS.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-B: Bounded node-local lifecycle and resource reservations

### Status
PENDING

### Goal
Implement the transport-independent Search Node runtime state machine for local assignment reconciliation, operation ownership, admission, cancellation and drain. Model separate reader and writer lifetimes and bounded resource reservations under the approved limits and cluster placement contract; no physical reader/writer activation, publication RPC or new catalog lifecycle tag.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-A

### Acceptance
- Exact cluster/index/shard, incarnation, assignment revision and local operation identity bind each lifecycle action; obsolete assignments, late results, duplicate events, loss of membership and removal cannot activate or resurrect a slot.
- Bounded task and reservation ownership accounts for active and retiring resources, bootstrap concurrency, configured memory/disk/I/O budgets and approved cluster reservation limits. Admission cannot oversubscribe or reuse an unresolved reservation; no unbounded queue or detached task.
- Explicit cancellation, deadlines, drain and shutdown produce typed outcomes and release only owned resources; repeated reconciliation and cleanup are safe. No work starts under an unproven assignment, lease or configuration.
- Deterministic native tests exercise interleavings, cancellation before/after acquisition, stale completion, exhaustion, duplicate/replayed events, partial cleanup and retry, asserting actual task/slot/resource ownership rather than logging-only outcomes.
- Hold active, retiring and bootstrapping work concurrently with deterministic barriers. Check per-resource peaks against configured node and cluster reservations, including queue limits. At capacity, additional work cannot start. Cancel, deliver a late completion and drain the last pin. Assert exactly-once release and successful subsequent admission with no leaked task or reservation.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check

## D05-C: Exact-generation reader bootstrap and local drain

### Status
PENDING

### Goal
Compose the node-local reader lifetime with the canonical authoritative QPUB pointer, frozen schema/routing and core ExternalGenerationReader::open_exact. Implement independently activated verified readers, explicit authoritative Empty handling under the approved design, and local exact-generation pin/drain behavior. Do not alter remote reclamation or expose distributed query execution.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-B

### Acceptance
- Committed reader activation verifies and materializes exactly the selected authoritative generation and manifest from scoped storage using the existing core path; readiness is published locally only after successful physical activation and current assignment/incarnation/authority revalidation.
- Provisioned Empty is a distinct validated identity, not a fabricated generation-zero committed manifest. Missing, malformed, wrong-shard, incompatible or inaccessible pointer/manifest/dependencies, stale assignment, changed target and interrupted materialization cannot yield ready or substitute a newer generation.
- Reader handles are independent of the writer. New work is rejected after local drain; existing exact-generation pins finish or follow the approved bounded cancellation/expiry policy before physical release and resource reuse. No remote deletes or shared-workspace cleanup.
- Native and real scoped RustFS/etcd tests exercise cold cache, actual persisted documents, wrong generation/digest, Empty and first committed transition, partial/cancelled bootstrap, bounded reservations and pin-preserving drain. Add discoverable D05 reader cases to the existing combined runner and selected hosted RustFS job, preserving all D04 suites and failing closed on missing cases.
- For one successful cold activation, race duplicate requests for the same eligible identity and assert a single physical open. Reconcile the unchanged healthy assignment 100 times with zero additional opens or segment downloads. Count required freshness checks separately. Change the descriptor or assignment and prove stale completion cannot activate. Verify actual peak ownership while a replacement overlaps a pinned predecessor.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-D: Authority-aware placement readiness and reader replacement

### Status
PENDING

### Goal
Bind D05 physical reader activation and release to D03 reporting and Coordinator placement reconciliation. Add the approved exact-generation/Empty observational identity representation and durable codec compatibility only as needed, compare observations with authoritative state, and enforce safe replacement/drain. Do not claim a cross-store atomic ready snapshot or query routing.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-C

### Acceptance
- Ready and Released observations originate at the approved local lifecycle boundary and are bound to exact assignment revision, incarnation, role and verified reader identity. Stale, mismatched, missing or malformed claims are not authoritative; no direct report can create a local reader.
- Coordinator retains existing fenced etcd CAS and deterministic scheduling constraints. Reader retirement requires an eligible replacement observed for the approved exact authoritative identity where feasible; no release from report equality alone, and no new assignment from a lost incarnation.
- Empty readiness is represented explicitly with the approved version/codec and no fake digest. Existing report tags retain their meanings, unknown variants fail closed, and the first committed generation invalidates stale Empty/new-generation admission as appropriate. Existing pins remain local and exact.
- Native and combined real-service tests cover stale report versus actual pointer, reassignments, replacement before drain, late Released, pointer advancement, lease/quorum uncertainty, first generation and Coordinator failover. Assert authoritative and local reader state, not only equal reports; integrate the real cases into the standard runner.
- Replay identical observations in a stable placement with fresh authority. Assert no duplicate activation, unnecessary report rewrite or placement churn. Count required refreshes separately. Bound control reads by the approved observation and paging rules. Advance the pointer or revoke membership and show that the same report can no longer authorize replacement.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-E: Narrow authenticated Publication Authority service and transport

### Status
PENDING

### Goal
Expose only the approved node publication and own-intent read-only reconciliation application operations via existing D01 Tonic/Prost admission. Derive the sealed caller from the authenticated principal and durable trusted enrolment, and delegate to D04 Coordinator/Authority methods. Bound control-service concurrency and cancellation, preserve all existing protocol/version/error behavior, and keep privileged recovery operations inaccessible to nodes. Do not expose writer batch admission, distributed search or admin services.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-A
- D05-D

### Acceptance
- Transport-independent service validates exact authenticated role, durable incarnation binding, cluster/shard and method authorization before dispatch. No user-supplied principal, raw storage token, unchecked grant, public constructor or request field bypasses D04 admission.
- Requests/replies preserve exact D04 attempt binding and typed outcomes; historical read-only confirmation remains distinct from publication and current write eligibility. Unknown or cancelled outcomes are not confirmed abort/success; no second pointer/CAS or blind retry. Node cannot invoke privileged recovery or arbitrary history.
- Versioned bounded requests, explicit capability negotiation, strict malformed/oversized/deadline rejection, bounded control work/admission, cancellation and task/resource cleanup; existing D01 Negotiate/ProbeTransport and authentication/error semantics remain compatible.
- Native and real authenticated cross-process mTLS tests verify actual application dispatch, wrong role/identity/incarnation/intent, stale binding, absent/invalid required capability, deadline/cancellation and typed outcome mapping; combined real etcd/RustFS cases prove positive authorized publication/reconciliation and negative nonmutation. Extend selected runners and maintain CI aggregate coverage.
- Exercise repeated calls on a healthy authorized channel, credential changes, oversize rejection and saturated dispatch with cancellation. Assert bounded queued and active work, reuse within the eligible context, fresh per-call admission, zero publication dispatch for pre-dispatch refusals and at most one mutating dispatch per admitted publication call. Historical reconciliation performs no pointer write.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/09-SERVICE-PROTOCOLS.md
- docs/distributed/06-SAFETY-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-F: Fenced local writer activation and safe ownership handoff

### Status
PENDING

### Goal
Compose the node-local writer lifetime with D04 installed grants, recovery generation and explicit-base core writer. Open only from the authoritative confirmed base and restore committed mutation state. Use the narrow Authority service for exact publication/reconciliation and local confirmation. Exercise a private shard-local lifecycle seam with real documents; no public or routed mutation API, cross-shard semantics or D06 client acknowledgments.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-B
- D05-E

### Acceptance
- An eligible exact installed grant, current live incarnation, assignment, NORMAL recovery gate and authoritative Empty/committed base are prerequisites for opening/activating a writer. Revalidate after hydration and before local new work; ownership installation alone is not writer readiness.
- Prepare immutable candidate via core, submit only the original bound operation through D05-E/D04, and confirm the local writer only on authoritative proof. On ambiguity, stale grant, lease uncertainty, cancellation or rejection, close new admission and reconcile/reopen exact state as required; no reuse of unresolved or poisoned writer, blind rebase or duplicate pointer.
- Transfer/drain and takeover preserve committed data and operation state, cancel or retain outstanding resources safely, and reject old writer publications after successor installation. Recovery generation changes invalidate old grants; ordinary restart does not advance recovery.
- Deterministic race and combined real-service tests exercise Empty/committed cold open, actual document handoff, simultaneous candidates, stale owner/assignment/incarnation, authority/lease loss, lost acknowledgment, recovery barrier and cleanup. Independently verify authoritative bytes and materialized documents, exact historical outcome and no false local confirmation. Integrate the real cases before merge.
- Count physical writer opens, immutable uploads and pointer updates separately during stable reconciliation and lost acknowledgment. A healthy unchanged owner with no new work does not reopen or re-upload. For an ambiguous original publication attempt assert at most one publication CAS and no additional CAS or candidate upload from reconciliation. Verify exact outcome, revoked admission and safe cleanup or authorized recovery.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/02-INGESTION.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md
- docs/distributed/06-SAFETY-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-G: Search Node process host and lifecycle reconciliation wiring

### Status
PENDING

### Goal
Integrate the accepted identity, node-local runtime, reader, writer and Authority application components into the actual Search Node host/process and Coordinator lifecycle control wiring. Provide bounded authenticated lifecycle and capability/readiness interfaces under D01/DS-001. Separate trusted Coordinator/Authority hosting from node credentials and do not introduce public mutation/query APIs or full D13 administrative deployment.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-D
- D05-F

### Acceptance
- Actual host owns a single well-defined runtime/lifecycle supervisor, NodeAgent membership, configured externally provisioned scoped credentials, authenticated internal connections, bounded reconciliation and shutdown. Readiness and RPC health remain distinct from membership; no Authority/root credentials in the node process.
- Boot/register/enrol, reconcile assignments, activate physical handles, publish observed readiness, revoke admission and drain/release resources through the already qualified components. Stale or changed incarnation/assignment, missing prerequisite and unsupported version/configuration fail closed.
- Bounded recovery after node/Coordinator restart, loss of control connection and service cancellation; no readiness before verified handle activation and no stale live report resurrection. Node local cleanup never deletes remote data or unrelated fixtures.
- Real cross-process mTLS plus owned etcd/RustFS lifecycle cases exercise startup, wrong-role/credential/config rejection, actual reader/writer activation, node process shutdown/restart, assignment change, bounded resource limits and owned cleanup. Verify actual host/application results, not test-only direct driver calls; standard selected hosted runner executes the owned cases.
- Drive stable and disconnected host cycles with controlled events. Assert bounded polls, queue depth, reconnects and retry attempts under the configured policy. A healthy unchanged assignment and endpoint add no supervisors, physical opens, hydration or redundant channel creation. Preserve lease work and verify release on graceful shutdown. Restart with a residual workspace after interruption and show that unreclaimed disk stays charged or blocks admission until safely reconciled. Exercise the real host as well as deterministic native cases.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md
- docs/distributed/09-SERVICE-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-H: Fenced index Active transition and D04 lifecycle compatibility

### Status
PENDING

### Goal
Implement only the approved Provisioned-to-Active catalog lifecycle boundary, including the explicit activation evidence and exact guarded metadata transition. Audit all lifecycle producers/consumers and narrowly extend the D04 operational admission paths to Active under identical authority, recovery and domain invariants. Preserve existing tags and schema/routing/operation contracts. Do not implement physical deletion, rollback of lifecycle, global snapshots or continuous availability.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-G

### Acceptance
- Canonical Active tag and compatible codec/validation preserve existing lifecycle values and unprovisioned tombstone behavior. Only the trusted fenced Coordinator may advance a fully provisioned frozen index after the approved exact per-shard writer/reader readiness observations, including explicit Empty when admissible. Missing/corrupt domains, incomplete provisioning, stale evidence and wrong identity cannot activate.
- Persisted transition is idempotent and fenced with exact catalog/control guards and explicit ambiguity/failover reconciliation. It records the approved lifecycle admission, not an atomic cross-store generation vector, perpetual readiness or permission to skip per-operation checks.
- Every relevant catalog, placement, grant, installation, publication, historical reconciliation and recovery consumer is audited; Active extends only approved eligibility and preserves all D04 grant/owner/recovery/credential/frozen-binding conditions. No unauthorized schema/routing replacement, recreation, deletion or resurrection.
- Native codec/transition and actual authenticated etcd/RustFS tests exercise Provisioned and Active, partial readiness, Empty/first publication, conflicting/stale observations, lost txn acknowledgment, failover, normal writer transfer/publication and recovery barriers on Active. Preserve and execute all relevant D04 regression and new real cases.
- With multiple shards, bound evidence reads by the approved shard, replica and pagination policy, including bounded retries. Assert one durable lifecycle transition across concurrent eligible requests and a lost acknowledgment, zero additional transitions on replay and zero transitions on incomplete or stale prerequisites. Fresh guarded re-observation remains mandatory.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/Cargo.toml
- crates/quervant-distributed/build.rs
- crates/quervant-distributed/proto/**
- Cargo.lock
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/01-TOPOLOGY-PLACEMENT.md
- docs/distributed/04-AVAILABILITY-OPERATIONS.md
- docs/distributed/06-SAFETY-PROTOCOLS.md
- docs/distributed/09-SERVICE-PROTOCOLS.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-I: Cross-process Search Node lifecycle integration qualification

### Status
PENDING

### Goal
Compose the merged D05 components in reusable bounded real-service fixtures and actual Search Node/Coordinator process boundaries, exercising the full approved node lifecycle. This is integration of completed contracts, not a catch-all implementation PR. Only test/fixture/runner and test registration changes are allowed; STOP on production contract defects or required redesign and obtain a separately reviewed correction.

Read docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the applicable normative design, authoring and QA documents against fresh main. D04 and its close-out, and D05-ARCH, must already be accepted and merged. Follow the approved architecture; STOP on an unresolved trust, safety, compatibility or scope decision rather than invent a design. Preserve standalone core and D04 safety/qualification. This PR owns its executable component tests and runner selection, and must not defer them to later integration. The operator owns roadmap/status/configuration and architecture; Codegrinder owns independent VERIFY, publication, review, required hosted CI and merge. The coding agent must pass every listed mandatory check before normal handoff. Assign focused tests and additional distinct nonduplicative required gates without weakening any existing check.

Specify the performance design and run the work and resource assertions below through the applicable mandatory commands. Preserve these requirements during fixes and independent review.

### Dependencies
- D05-H

### Acceptance
- Executable scenarios cover authenticated enrolment, provisioned Empty and cold-cache committed bootstrap, index activation, independent reader activation and pin-preserving activate-before-drain, actual-document fenced writer handoff, Coordinator failover and node process loss/restart.
- Exercise stale/replayed identity and reports, assignment races, lost acknowledgments, recovery barriers, storage/control outages, cancellation, bounded bootstrap/resource pressure and owned cleanup with discriminating native oracles. Verify exact authority bytes, actual local readiness/handles and materialized documents; do not infer success from logs, state labels or mock-only transitions.
- Actual authenticated etcd and pinned scoped RustFS plus real process/transport acceptance run under the existing standard hosted selection and mandatory local runner. Discover required native cases and fail on missing/zero cases, fixture failure or nonzero Cargo status. Preserve all D01–D04 gates, coverage and provider isolation; no destructive GC, routed mutation or distributed query delivery claimed.
- All D05 component dependencies are merged; inherited acceptance remains executable. Resolve architectural counterexamples in separately reviewed work, not by weakening tests, broadening the integration PR or inventing a release certificate.
- Use existing component observations and independently inspect real service effects during cold activation, stable replay, pinned replacement under resource pressure, ambiguity and restart. Check aggregate concurrent peaks against fixture limits, no repeated stable materialization, no duplicate publication and release after drain. Use deterministic events and native assertions, without elapsed-time pass criteria or production changes.

### Allowed Paths
- crates/quervant-distributed/tests/**
- crates/quervant-distributed/src/**/tests/**
- crates/quervant-distributed/src/**/tests.rs
- crates/quervant-distributed/src/search_node/mod.rs
- crates/quervant-distributed/src/control/mod.rs
- tests/etcd/**
- tests/rustfs/**
- tests/distributed/**
- tests/qa/**
- .github/workflows/ci.yml
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'
