# D05 — Search Node shard lifecycle implementation roadmap

version: 2
roadmap-revision: d05-v3
base-branch: main
command-timeout-seconds: 7200
merge-mode: auto
required-checks:
- rust

<!--
Operator-owned execution order after the D05 design and selection change merges. See docs/distributed/D05-ROADMAP-ASSESSMENT.md for the split and transfer of d05-v2 obligations. All predecessor contracts must be present on the actual base. D01–D04 are external prerequisites. Use the repository's own real-service runners. No Codegrinder fixture declarations. Each item is independently reviewed and qualified before merge. Automatic merging requires review and the required hosted check.
-->

## D05-A: Durable incarnation enrolment and sealed caller binding

### Status
PENDING

### Goal
Implement the trusted Coordinator's local enrolment, denial and lookup boundary with QENR v1, dedicated fenced transactions and least-privilege RBAC. Use real D01 authentication and D03 epoch/live evidence. Keep transport and activation closed. Extend the existing etcd runner and its CI selection for every new enrolment case. Protect D05 inputs at the first shared service boundary.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- none

### Acceptance
- Canonical durable enrolment binds one incarnation-specific principal to the exact cluster/node/incarnation and verified role through a trusted fenced operation; immutable binding, replay, conflicting identity, stale membership and wrong-cluster checks fail closed. No caller-supplied identity, credential or grant mints a caller.
- Re-observation after restart/failover and ambiguous writes uses exact persisted binding, never implicit rebinding; a new incarnation cannot inherit an older identity. Historical authorization does not grant ordinary admission or expose another owner's intent.
- Preserve sealed PublicationCaller and recovery authorization; do not deliver unrestricted constructors, root/Authority credentials to nodes, or production transport dispatch. The approved external provisioning/revocation boundary is explicit.
- Native adversarial and actual authenticated etcd tests discriminate exact binding, authorized enrolment, conflicting/replayed/stale claims, concurrent fenced control and restart. Extend tests/etcd/run.sh to execute the owned real suite, failing on missing/zero tests and preserving existing suites; test runner selection under normal CI.
- Exercise exact enrolment replay and lost acknowledgments with unrelated historical bindings present. Assert one durable binding, zero additional bindings or rebindings on replay, and bounded lookup work independent of unrelated history under the approved key design. Verify stale membership still denies current admission.
- Exercise empty exclusive bootstrap, all three uniqueness indexes, bounded count, exact authorized replay at capacity, reverse-index mismatch, conflicting leaf reuse, denial after membership loss and unprivileged read/write attempts. Verify all-or-nothing durable effects in the native store and real etcd. Reject fresh issuance after revocation using an already authenticated D01 context. Verify guarded registration refuses an unexpected epoch and never silently registers on lost proof. Check node point-read access and denial of all other enrolment privileges.
- Narrow the D01-only RPC classifier exception so shared D05 service, transport, executable, build, dependency, proto and test edits select FULL even in isolation. Cover classification and runner selection in tests/qa. Preserve the single required rust aggregate and avoid duplicate jobs.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-B: Static cluster capacity and placement admission

### Status
PENDING

### Goal
Implement the bounded D05 roster, D03 profile mapping and checked candidate eligibility calculation. Keep it a pure admission policy over validated inputs. No new store writes, task supervisor or physical opens. D05-D2 will compose this policy with the live scheduler.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-A

### Acceptance
- Validate both cluster identities, exact trusted roster, unit conversions, role eligibility, minima, per-node limits and checked aggregate shares. Distinguish physical materializations from the D03 pending-reader limit. Preserve D03-only scheduling.
- Account for simultaneous active, retiring and proposed charges. A disconnected node, expired lease, Coordinator change or removed placement cannot donate a share. Reject duplicate profiles, mismatches, disabled roles, unknown nodes and overflow.
- Use native table and boundary tests for the default and maximum profiles, writer-only capacity, exhaustion on each dimension, one-over-limit, aggregate sums, degraded placement and unchanged input determinism. Compare computed eligibility against independently calculated examples.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check

## D05-B2: Local operation ownership, reservations and cancellation

### Status
PENDING

### Goal
Build the transport-neutral task and reservation owner on the D05-B limits. Enforce queue and transfer bounds in Distributed with controlled clocks and a scoped store wrapper. Model handle lifetimes without real reader or writer activation, production RPC or new durable state.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-B

### Acceptance
- Exact cluster/index/shard, incarnation, assignment revision and local operation identity bind each lifecycle action; obsolete assignments, late results, duplicate events, loss of membership and removal cannot activate or resurrect a slot.
- Bounded task and reservation ownership accounts for active and retiring resources, bootstrap concurrency, configured memory/disk/I/O budgets and approved cluster reservation limits. Admission cannot oversubscribe or reuse an unresolved reservation; no unbounded queue or detached task.
- Explicit cancellation, deadlines, drain and shutdown produce typed outcomes and release only owned resources; repeated reconciliation and cleanup are safe. No work starts under an unproven assignment, lease or configuration.
- Deterministic native tests exercise interleavings, cancellation before/after acquisition, stale completion, exhaustion, duplicate/replayed events, partial cleanup and retry, asserting actual task/slot/resource ownership rather than logging-only outcomes.
- Hold active, retiring and bootstrapping work concurrently with deterministic barriers. Check per-resource peaks against configured node and cluster reservations, including queue limits. At capacity, additional work cannot start. Cancel, deliver a late completion and drain the last pin. Assert exactly-once release and successful subsequent admission with no leaked task or reservation.
- Exercise the actual wrapper with a bounded test store. Verify peak simultaneous calls, byte charging before dispatch, no refund on failed attempts, finite token waits, queue-independent revocation and monotone local operation identities. Verify a cancelled task still holding a resource cannot donate capacity.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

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
Use the reserved slot, scoped QPUB reads and ExternalGenerationReader::open_exact to establish the exact local reader or verified Empty identity. Expose only a local typed observation and pin/drain boundary. D05-D owns control reports. No remote reclamation, writer dependency or distributed query execution.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-B2

### Acceptance
- Committed reader activation verifies and materializes exactly the selected authoritative generation and manifest from scoped storage using the existing core path; readiness is published locally only after successful physical activation and current assignment/incarnation/authority revalidation.
- Provisioned Empty is a distinct validated identity, not a fabricated generation-zero committed manifest. Missing, malformed, wrong-shard, incompatible or inaccessible pointer/manifest/dependencies, stale assignment, changed target and interrupted materialization cannot yield ready or substitute a newer generation.
- Reader handles are independent of the writer. New work is rejected after local drain; existing exact-generation pins finish or follow the approved bounded cancellation/expiry policy before physical release and resource reuse. No remote deletes or shared-workspace cleanup.
- Native and real scoped RustFS/etcd tests exercise cold cache, actual persisted documents, wrong generation/digest, Empty and first committed transition, partial/cancelled bootstrap, bounded reservations and pin-preserving drain. Add discoverable D05 reader cases to the existing combined runner and selected hosted RustFS job, preserving all D04 suites and failing closed on missing cases.
- For one successful cold activation, race duplicate requests for the same eligible identity and assert a single physical open. Reconcile the unchanged healthy assignment 100 times with zero additional opens or segment downloads. Count required freshness checks separately. Change the descriptor or assignment and prove stale completion cannot activate. Verify actual peak ownership while a replacement overlaps a pinned predecessor.
- At full capacity, show safe progress on the same assignment after pin release, including Empty to first commit, without a false Released.
- Exercise owner-only pointer changes, equal-generation divergence, a closed recovery gate, lost enrolment and the Empty-to-first-commit transition. Verify physical data and exact pinned snapshots through the real combined runner.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-D: Reader reports and exact Empty representation

### Status
PENDING

### Goal
Implement phase 4 in the live report codec, typed observations and lifecycle-to-NodeAgent reporting. Preserve the existing encoded phases. Keep production rollout disabled until guarded placement and the D05 hosts are integrated. This item cannot authorize retirement from a report.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-C

### Acceptance
- Ready and Released observations originate at the approved local lifecycle boundary and are bound to exact assignment revision, incarnation, role and verified reader identity. Stale, mismatched, missing or malformed claims are not authoritative; no direct report can create a local reader.
- Empty readiness is represented explicitly with the approved version/codec and no fake digest. Existing report tags retain their meanings, unknown variants fail closed, and the first committed generation invalidates stale Empty/new-generation admission as appropriate. Existing pins remain local and exact.
- Cover byte-compatible legacy phases, canonical length and checksum, adjacent variable-length entries, malformed and unsupported tags, transition rules and mixed-version refusal. Prove the local owner must complete drain before emitting Released.
- With native and real etcd plus RustFS cases compare the actual reader, CURRENT and recorded observation across replay, pointer change, stale assignment, lease loss and first publication. Assert no unnecessary live-record write or report sequence increment. Select these cases in the standard runners.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-D2: Guarded replacement and placement reconciliation

### Status
PENDING

### Goal
Connect the D05-B placement policy and D05-D reports to the fenced Coordinator. Gather fresh physical reader evidence via the application probe before each relevant desired write. Use real in-process owners for this interface. G adds its transport. No wire API, grant installation or catalog transition.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-D
- D05-B2

### Acceptance
- Coordinator retains existing fenced etcd CAS and deterministic scheduling constraints. Reader retirement requires an eligible replacement observed for the approved exact authoritative identity where feasible; no release from report equality alone, and no new assignment from a lost incarnation.
- Native and combined real-service tests cover stale report versus actual pointer, reassignments, replacement before drain, late Released, pointer advancement, lease/quorum uncertainty, first generation and Coordinator failover. Assert authoritative and local reader state, not only equal reports; integrate the real cases into the standard runner.
- Replay identical observations in a stable placement with fresh authority. Assert no duplicate activation, unnecessary report rewrite or placement churn. Count required refreshes separately. Bound control reads by the approved observation and paging rules. Advance the pointer or revoke membership and show that the same report can no longer authorize replacement.
- Guard both excess cancellation and graceful replacement, including exact physical release. Use a dedicated validated desired transaction variant with participant denial checks. Unknown or stale evidence defers elective drain without suppressing independent recovery. Exclude unenrolled and revoked nodes from new placements. No legacy entry point may bypass D05 guards, even during renewal.
- Cover target one and two, wrong domain, matching reports without a handle, revocation races, Empty replacement and stale success after leadership loss. Inspect actual placements, pins and reservations under real services.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-E: Publication Authority application admission

### Status
PENDING

### Goal
Define the narrow publication and historical reconciliation application operations over D04. Verify D01-authenticated contexts and D05-A bindings through the sealed issuer. Qualify the actual Coordinator paths using service-level native tests and real providers. No listener or writer lifecycle. E and E2 use real D04 fixture grants and prepared candidates until F and F2 compose the node writer.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-A
- D05-D2

### Acceptance
- Transport-independent service validates exact authenticated role, durable incarnation binding, cluster/shard and method authorization before dispatch. No user-supplied principal, raw storage token, unchecked grant, public constructor or request field bypasses D04 admission.
- Requests/replies preserve exact D04 attempt binding and typed outcomes; historical read-only confirmation remains distinct from publication and current write eligibility. Unknown or cancelled outcomes are not confirmed abort/success; no second pointer/CAS or blind retry. Node cannot invoke privileged recovery or arbitrary history.
- Test oversubscription, deadline and cancellation at the serialized Coordinator boundary, renewal priority and cleanup. Allow at most one mutating dispatch per accepted call, none after a pre-dispatch refusal and zero pointer writes for historical reconciliation.
- Use actual D01 authentication and exercise the sealed service over authenticated etcd and scoped RustFS through the combined runner. Reject wrong intent, stale or revoked caller, wrong target and unauthorized history. Verify positive publication and exact historical confirmation after a takeover. Keep recovery administration private.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-E2: Authenticated Authority transport and client

### Status
PENDING

### Goal
Bind only the D05-E service to the versioned Tonic/Prost Authority endpoint with capabilities 3 and 4. Implement bounded client and server admission, exact correlation and typed uncertain outcomes. Use child-process test launchers around real endpoints before G2 composes the hosts.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-E

### Acceptance
- Versioned bounded requests, explicit capability negotiation, strict malformed/oversized/deadline rejection, bounded control work/admission, cancellation and task/resource cleanup; existing D01 Negotiate/ProbeTransport and authentication/error semantics remain compatible.
- Native and real authenticated cross-process mTLS tests verify actual application dispatch, wrong role/identity/incarnation/intent, stale binding, absent/invalid required capability, deadline/cancellation and typed outcome mapping; combined real etcd/RustFS cases prove positive authorized publication/reconciliation and negative nonmutation. Extend selected runners and maintain CI aggregate coverage.
- Exercise repeated calls on a healthy authorized channel, credential changes, oversize rejection and saturated dispatch with cancellation. Assert bounded queued and active work, reuse within the eligible context, fresh per-call admission, zero publication dispatch for pre-dispatch refusals and at most one mutating dispatch per admitted publication call. Historical reconciliation performs no pointer write.
- Revoke a peer after a successful call and reject its next call on the same channel. Verify TLS peer binding in both directions, cancellation after possible submission, missing or mismatched replies, stale-channel rejection and D01 capability isolation. Assert actual persisted effects through E, with no arbitrary history, credentials, pointer replacement or recovery interface.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-F: Installed-grant writer activation and revocation

### Status
PENDING

### Goal
Implement the local private writer owner and D05-mode grant and installation guards. Reuse D04 allocation, owner installation and ExternalPublicationWriter::open_from_base. Establish exactly when a writer is usable and how it stops. Leave publication, private mutation and handoff composition to F2.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-B2
- D05-E2

### Acceptance
- An eligible exact installed grant, current live incarnation, assignment, NORMAL recovery gate and authoritative Empty/committed base are prerequisites for opening/activating a writer. Revalidate after hydration and before local new work; ownership installation alone is not writer readiness.
- Check enrolment before allocation replay and compare absence of denial when allocating under the dedicated grant variant. Revalidate identity at installation and admission. Keep the actual installed grant, recovery generation, assignment and confirmed base bound to the local owner. Uncertainty or supersession closes new work.
- Test cold opens on Empty and real committed data, restored mutation state, grant-only and installation-only refusal, stale grant after bootstrap, recovery barrier, cancellation and reservation cleanup with native races and real etcd/RustFS. Reconcile an unchanged healthy owner without reopening or uploading. Register all cases in the combined runner.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-F2: Private publication, ambiguous outcomes and writer handoff

### Status
PENDING

### Goal
Compose D05-F with E2 and D04 using one private shard-local operation, including a fresh PublicationId for a changed candidate. Exercise the actual publication client, drain, takeover and authorized reconciliation. Leave client acknowledgments, routed mutation and public APIs to D06.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-F

### Acceptance
- Prepare immutable candidate via core, submit only the original bound operation through D05-E/D04, and confirm the local writer only on authoritative proof. On ambiguity, stale grant, lease uncertainty, cancellation or rejection, close new admission and reconcile/reopen exact state as required; no reuse of unresolved or poisoned writer, blind rebase or duplicate pointer.
- Transfer/drain and takeover preserve committed data and operation state, cancel or retain outstanding resources safely, and reject old writer publications after successor installation. Recovery generation changes invalidate old grants; ordinary restart does not advance recovery.
- Deterministic race and combined real-service tests exercise Empty/committed cold open, actual document handoff, simultaneous candidates, stale owner/assignment/incarnation, authority/lease loss, lost acknowledgment, recovery barrier and cleanup. Independently verify authoritative bytes and materialized documents, exact historical outcome and no false local confirmation. Integrate the real cases before merge.
- Count physical writer opens, immutable uploads and pointer updates separately during stable reconciliation and lost acknowledgment. A healthy unchanged owner with no new work does not reopen or re-upload. For an ambiguous original publication attempt assert at most one publication CAS and no additional CAS or candidate upload from reconciliation. Verify exact outcome, revoked admission and safe cleanup or authorized recovery.
- Verify NoChange does not publish. Exercise the one-changed-candidate workspace limit and confirmed reopen on subsequent changed work. Test a timeout on each side of submission and an earlier publication winning before successor installation. Historical success cannot enable current writing.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-G: Authenticated lifecycle observation endpoint

### Status
PENDING

### Goal
Bind the read-only local probe to the separate capability-5 Search Node endpoint and Coordinator client. Use actual reader and writer owners, including D05-D2 replacement. Exercise real sockets and processes using narrow launchers. No deployment supervisor or catalog transition.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-D2
- D05-F2

### Acceptance
- Expose ObserveSlot only to authorized Coordinators. Authenticate the enrolled Search Node server. Bind replies to the current request and exact role, shard, assignment and incarnation. Distinguish verified Empty, exact committed identity, installed writer with confirmed base, actual release and unavailability.
- Verify bounded probes, connection reuse within one security context, cancellation, fresh negotiation, malformed and stale replies, revoked identity, role separation, D01 compatibility and cleanup. Neither liveness nor an echoed request can establish readiness.
- Run positive and negative real cross-process mTLS observations with authenticated etcd and RustFS. Compare replies with actual local owners and independently read authoritative state. Preserve D04 provider isolation and register the cases in the standard combined runner.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-G2: Host supervision, reconciliation and restart

### Status
PENDING

### Goal
Compose two production host entry points with typed configuration, the pinned scoped adapter and the qualified lifecycle and RPC implementations. Own the host supervisor, workspace lock, D03 membership, launch, cancellation and recovery. Use separate real processes. No public mutation/query APIs or general D13 administration.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-G

### Acceptance
- Actual host owns a single well-defined runtime/lifecycle supervisor, NodeAgent membership, configured externally provisioned scoped credentials, authenticated internal connections, bounded reconciliation and shutdown. Readiness and RPC health remain distinct from membership; no Authority/root credentials in the node process.
- Boot/register/enrol, reconcile assignments, activate physical handles, publish observed readiness, revoke admission and drain/release resources through the already qualified components. Stale or changed incarnation/assignment, missing prerequisite and unsupported version/configuration fail closed.
- Bounded recovery after node/Coordinator restart, loss of control connection and service cancellation; no readiness before verified handle activation and no stale live report resurrection. Node local cleanup never deletes remote data or unrelated fixtures.
- Real cross-process mTLS plus owned etcd/RustFS lifecycle cases exercise startup, wrong-role/credential/config rejection, actual reader/writer activation, node process shutdown/restart, assignment change, bounded resource limits and owned cleanup. Verify actual host/application results, not test-only direct driver calls; standard selected hosted runner executes the owned cases.
- Drive stable and disconnected host cycles with controlled events. Assert bounded polls, queue depth, reconnects and retry attempts under the configured policy. A healthy unchanged assignment and endpoint add no supervisors, physical opens, hydration or redundant channel creation. Preserve lease work and verify release on graceful shutdown. Restart with a residual workspace after interruption and show that unreclaimed disk stays charged or blocks admission until safely reconciled. Exercise the real host as well as deterministic native cases.
- Prove no silent re-registration after proof loss, simultaneous root contention refuses registration, replacement requires a fresh principal, and pre-enrolment permits no activation. Show independent lease maintenance during slow bootstrap, no overlapping legacy scheduler and no inherited privileged fixture secrets. Provide owned process and barrier helpers for H2 and I.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-H: Active codec and compatibility of existing consumers

### Status
PENDING

### Goal
Introduce the Active lifecycle and Activate receipt codecs and prepare all existing consumers for the coordinated upgrade. Qualify Active using deliberately seeded test fixtures. No production transition, readiness decision or new operational privilege is exposed here.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-G2

### Acceptance
- Every relevant catalog, placement, grant, installation, publication, historical reconciliation and recovery consumer is audited; Active extends only approved eligibility and preserves all D04 grant/owner/recovery/credential/frozen-binding conditions. No unauthorized schema/routing replacement, recreation, deletion or resurrection.
- Preserve earlier lifecycle and receipt bytes and validate the new tag pair, unknown values, metadata views, rename, frozen schema, routing and the unprovisioned deletion branch. Ensure no ordinary producer can create Active. Test the upgrade fence.
- Use native tests and controlled real etcd/RustFS fixtures for Provisioned and seeded Active. Exercise placement, grant, install, writer transfer, publication, historical outcomes, recovery barriers, incompatible records and unchanged refusal on missing domains. Run all D04 regressions and new cases.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-H2: Read-only index activation evidence

### Status
PENDING

### Goal
Assemble and validate the private one-operation readiness evidence for the exact index and provisioning operation, including real G probes from G2 hosts. Bound the work, preserve D03 scheduling and D04 fencing, and expose no transition or reusable authorization.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-H

### Acceptance
- Validate complete provisioning, domains, frozen bindings, exact assignment, eligible installed writer and at least one eligible reader per shard against fresh QPUB and physical observations. Verify Empty, first publication, degraded one-of-two eligibility and refusal with a missing role or shard.
- Check page, probe, retry, transaction-size and proof-deadline bounds. Reject swapped replies, compaction, gaps, stale membership or denial, draining readers, wrong generation, changed pointer or gate and lost leadership. Discard incomplete evidence without any catalog effect.
- Use native maximum-cardinality and one-over tests plus real multi-shard authenticated etcd, RustFS and host probes. Assert bounded reads, complete physical observation and no metadata mutation by the evaluator. Preserve the D04 suites.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D05-H3: Fenced Provisioned-to-Active catalog transition

### Status
PENDING

### Goal
Consume H2 evidence exactly once in the typed fenced activation transaction. Implement replay, ambiguity and failover reconciliation. Preserve D04 behavior on actual transitioned indexes. No lifecycle rollback, deletion or cross-store atomicity claim.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-H2

### Acceptance
- Canonical Active tag and compatible codec/validation preserve existing lifecycle values and unprovisioned tombstone behavior. Only the trusted fenced Coordinator may advance a fully provisioned frozen index after the approved exact per-shard writer/reader readiness observations, including explicit Empty when admissible. Missing/corrupt domains, incomplete provisioning, stale evidence and wrong identity cannot activate.
- Persisted transition is idempotent and fenced with exact catalog/control guards and explicit ambiguity/failover reconciliation. It records the approved lifecycle admission, not an atomic cross-store generation vector, perpetual readiness or permission to skip per-operation checks.
- Native codec/transition and actual authenticated etcd/RustFS tests exercise Provisioned and Active, partial readiness, Empty/first publication, conflicting/stale observations, lost txn acknowledgment, failover, normal writer transfer/publication and recovery barriers on Active. Preserve and execute all relevant D04 regression and new real cases.
- With multiple shards, bound evidence reads by the approved shard, replica and pagination policy, including bounded retries. Assert one durable lifecycle transition across concurrent eligible requests and a lost acknowledgment, zero additional transitions on replay and zero transitions on incomplete or stale prerequisites. Fresh guarded re-observation remains mandatory.
- Prove exact compare set and atomic three-write effect. Test both canonical range guards on real etcd with first and last shard changes, unrelated prefixes, revocation and stale lease. Test the 128-shard guard shape, lost reply replay, changed operation input, no-op under a different ID, and no retry on the same evidence.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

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
Compose the merged contracts using the G2 process harness and existing real-service runners. This qualification item permits tests, fixtures, test registration and runner changes across the workspace, including tests colocated in any source module. Preserve production behavior. A production contract defect requires a separately reviewed correction. No timing campaign or new service behavior.

Apply docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md and the planning and QA guides against fresh main. Proceed only after the design and selection PR merges. Preserve D04 safety and standalone Core. Keep architectural decisions, roadmaps and Codegrinder configuration operator-owned. In PLAN and REPLAN, include an AUTO-RESOLVE rule for necessary edits in any allowed file within this goal, even if absent from the initial file map. Apply the QA policy to every affected crate and runner.

Own the tests and runner selection here. Specify the performance design and deterministic assertions, including negative controls. Preserve them through fixes and review. Repair in-scope failures and rerun checks until all mandatory commands pass. Escalate only an evidenced blocker that prevents safe progress under the approved contract. Codegrinder independently verifies and owns publication, review, hosted CI and merge.

### Dependencies
- D05-H3

### Acceptance
- Executable scenarios cover authenticated enrolment, provisioned Empty and cold-cache committed bootstrap, index activation, independent reader activation and pin-preserving activate-before-drain, actual-document fenced writer handoff, Coordinator failover and node process loss/restart.
- Exercise stale/replayed identity and reports, assignment races, lost acknowledgments, recovery barriers, storage/control outages, cancellation, bounded bootstrap/resource pressure and owned cleanup with discriminating native oracles. Verify exact authority bytes, actual local readiness/handles and materialized documents; do not infer success from logs, state labels or mock-only transitions.
- Actual authenticated etcd and pinned scoped RustFS plus real process/transport acceptance run under the existing standard hosted selection and mandatory local runner. Discover required native cases and fail on missing/zero cases, fixture failure or nonzero Cargo status. Preserve all D01–D04 gates, coverage and provider isolation; no destructive GC, routed mutation or distributed query delivery claimed.
- All D05 component dependencies are merged; inherited acceptance remains executable. Resolve architectural counterexamples in separately reviewed work, not by weakening tests, broadening the integration PR or inventing a release certificate.
- Use existing component observations and independently inspect real service effects during cold activation, stable replay, pinned replacement under resource pressure, ambiguity and restart. Check aggregate concurrent peaks against fixture limits, no repeated stable materialization, no duplicate publication and release after drain. Use deterministic events and native assertions, without elapsed-time pass criteria or production changes.

### Allowed Paths
- crates/**
- tests/**
- benchmarks/**
- scripts/**
- .github/workflows/**
- .github/actions/**
- Cargo.toml
- Cargo.lock
- .cargo/config.toml
- rust-toolchain.toml
- install.sh
- disk-cleanup.sh
- disk-cleanup-schedule.sh
- docs/TESTING.md
- docs/QA_EXECUTION_POLICY.md
- docs/distributed/[0-9][0-9]-*.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'
