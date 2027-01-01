# D06-PRE — Scalable control plane and resource-driven admission implementation roadmap

version: 2
roadmap-revision: d06-pre-v4
base-branch: main
command-timeout-seconds: 7200
merge-mode: auto
required-checks:
- rust

<!--
Start after the design is merged on main. D01–D05 are external prerequisites. See docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md. All entries require independent review and the required hosted rust check. Use existing repository-owned real runners and native assertions. No separate Codegrinder fixture declarations. Select ingestion only through a later operator closeout.
-->

## D06-PRE-SYNC: Make distributed concurrency tests prove ordering and cleanup

### Status
DONE

### Goal
Resolve all eight findings from the distributed test synchronization review of `6c14c5b` on fresh main. Source paths in the acceptance criteria are relative to `crates/quervant-distributed/`. Limit changes to tests, test-only hooks and necessary test support. Preserve production behavior, protocols, coverage thresholds, runner selection, the D05-I guarded handoff and the Coordinator worker settlement checks.

Prove each transition with an observed event or state tied to the operation under test. Bound waits and report the last observed state on failure. Allow sleeps to pace bounded predicate checks. Never use elapsed time, a fixed yield count, an unpolled task, a larger timeout or a rerun as proof of progress. Use controlled delays and negative cases to show the assertions detect the wrong ordering. Keep real clocks for external work and use virtual time for controlled retry schedules.

Apply docs/TESTING.md, docs/QA_EXECUTION_POLICY.md, docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md and the existing D03–D05 contracts. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, exact test targets and all affected feature regimes. Preserve operator ownership of roadmaps, architecture and grind.toml. Run mandatory Checks and applicable QA gates. Repair in-scope failures and rerun affected gates. Require independent review and the hosted `rust` check. Escalate any production defect separately without weakening the tests.

Use the existing authenticated etcd and scoped RustFS runners serially at their current scale and limits. Do not add clusters or scale workloads. D06-PRE-A0 owns the new fixture safeguards and combined 20,000,000,000-byte limit in docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md §8.1. Keep SYNC independent of that monitor.

### Dependencies
- none

### Acceptance
- **F1. etcd cold misses.** In `src/control/etcd.rs`, make `cache_serializes_only_one_cold_miss_per_slot` await the first dial's release and check that the send succeeds. Poll the second acquisition future directly to `Pending` at the initialization lock while the slot is empty. Require exactly one dial before and after release, identical clients and the same generation. Detect early completion and an independent second dial.
- **F2. Writer and store contention.** In `src/local/writer_tests.rs` T3 and `tests/support/writer_real.rs` R13, hold the first publication and prove the second `operate_write` reaches the held same-shard lane. Poll the pinned operation directly or observe contention at the lock. Verify no additional open, upload or publication before release, then finish the same operation and verify generations 1 and 2. In `src/local/tests.rs` T06 prove the third request reaches the two-permit limit before releasing a permit and verify the peak stays at two. Detect bypass in each case.
- **F3. Quarantine and lock ownership.** In `src/host/tests/real.rs` R08 and `src/host/test_support.rs`, acknowledge entry into blocked reconciliation before TERM. Preserve the initial busy check. After release observe settlement and probe `NodeRootLock` directly as in R10. Accept release while the owner is alive only after verified clean settlement. For retained ownership require `LockBusy`, terminate and reap the owner, then prove acquisition. Child startup delays or timeout cannot prove acquisition. Preserve etcd and successor checks. Drive the `src/host/node.rs` quarantine control through its early-drop decision before checking both lock outcomes.
- **F4. Publication and activation gates.** In `src/control/tests/allocation.rs`, `src/control/tests/publication_g2.rs`, `src/control/tests/publication_g2_real.rs` and `src/host/tests/real.rs`, require explicit release at live create, compare-and-swap, recovery and activation gates. Test normal release, sender loss and expiry. Surface failures at the exact stage. Before submission require zero forwarded calls on gate failure. When a gate fails after apply, preserve exactly one committed effect and withhold ordinary success. Preserve deliberate cancellation by dropping the operation first.
- **F5. Host lifecycle.** Replace fixed waits in `src/host/tests/real.rs` with evidence for the exact cycle. R04 must observe the fresh leader's probe and outcome while the old incarnation is still live, unchanged placement and revision, and any claimed renewal. R05 must observe successful renewal of the original lease during Coordinator absence with unchanged epoch and identity. R06 must observe the successor processing the assignment and refusing readiness due to the dirty workspace. Preserve residue, authority, object and shutdown checks. Withholding each cycle must prevent success.
- **F6. Cleanup and release.** Replace yield budgets in `src/local/reader_tests.rs`, `src/local/writer_tests.rs` and `src/local/tests.rs`. Use `wait_settled` or `wait_released` for the exact operation as appropriate, or register for notification and recheck the required predicate. Cover delayed cleanup, a retained pin preventing release and injected refusal retaining the exact pending cleanup record.
- **F7. Retry timing and startup.** In `src/control/tests/publication_service_native.rs` observe scheduled retries and actual attempt times. Assert no early retry and delays of 1, 2, 4 and 5 seconds across renewal. Complete the first instruction, then induce a retry on a second instruction and verify the delay resets to one second. In `src/host/node.rs` bound startup and signal pending membership tick entry before cancellation. In `src/rpc/server.rs` observe `ProbeEvent::Start` before dropping the shutdown guard. Check task joins, cancellation and drain. Detect missing starts, premature retries, incorrect resets and worker failure.
- **F8. Listener shutdown.** In `src/host/tests/integration_i.rs` retain and await the `CountingForwardRelay` and `RefusingTcpListener` join handles by mutable reference. Propagate panic and timeout, abort and reap on timeout, and verify child cleanup and listener release before reuse. Exercise normal exit, panic and delayed cancellation. No detached tasks or silent shutdown failure.
- Use native assertions under the default test configuration and all-feature coverage. Run the full applicable service suites, including real writer R13 and host R04–R06 and R08. Require missing cases and failed prerequisites to fail verification. Preserve existing runner registration and independent state checks. No smoke-only substitution, log-based acceptance or new evidence files.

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

## D06-PRE-A0-A: Admit fixture storage and memory against shared host capacity

### Status
PENDING

### Goal
Provide a test-only budget and reservation API for one run and its nested callers. Keep resource arithmetic independent of container launch, sampling and runner integration.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-SYNC

### Acceptance
- Compute a checked inclusive bound for setup, three etcd members, provider data and writable layers, test workspaces, scratch, diagnostics, overlap, retries and cleanup. Count shared allocations once. Keep separate reservations for competing build, image and cache storage.
- Resolve aliases and backing filesystems and check available disk, host memory and applicable cgroup headroom before expensive setup. Include allowed tmpfs growth, process memory, buffering and safety margin. Unknown capacity, arithmetic overflow or insufficient headroom must refuse admission before writes.
- Serialize competing reservations across processes on the same host. A nested caller shares the owner's budget and cannot mint capacity. Keep outstanding charges until release is proven. Exercise contention, rejection, release and reuse with controlled interleavings.
- Use small injected measurements to prove exact equality, one byte over, individually safe stores whose sum exceeds the cap, shared devices, low space, low memory and unreadable limits. Do not allocate the budget or launch a service to test arithmetic.

### Allowed Paths
- tests/fixture/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-SYNC-B: Prove stable reconciliation from observed progress and diagnose stalled tests

### Status
PENDING

### Goal
Make the distributed synchronization tests distinguish a slow but advancing host, a stalled reconciliation and an invariant violation. In D05-G2 R05 the wait for 100 additional stable cycles can fail at a shared panic site. A location and the total Cargo invocation duration do not identify the cause. Determine it from bounded evidence. Work from merged main with the existing real services, independently of the suspended storage changes.

Follow docs/TESTING.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must identify the affected tests, feature regimes, exact commands, work bounds and AUTO-RESOLVE within this test-only scope. Keep production behavior, scheduling, protocols and timeouts intact. Leave subprocess ownership and shutdown to A0-F. Codegrinder owns independent VERIFY, review, hosted rust and merge.

### Dependencies
- D06-PRE-A0-A

### Acceptance
- Audit distributed Rust tests and their wait helpers for fixed delays, retry counts and aggregate deadlines used as evidence of progress. Record the findings and dispositions in docs/TESTING.md. Fix R05 and equivalent brittle waits in test code. Preserve explicit timing contracts, bounded external calls, previous SYNC assertions and every real-service case. Report production defects or work beyond scope separately.
- In host_real_r05_stable_cycles_and_coordinator_disconnection retain the observed baseline and at least 100 additional completed reconciliations by the intended live host. Check every observed snapshot for unchanged records, tasks and physical opens, zero queued or unsettled tasks and zero pins. Preserve all existing slot, workspace, dial, publication, lease, epoch, identity, Coordinator disconnection, restoration and cleanup checks. Deterministic tests supplement the real exercise.
- Replace the fragile fixed aggregate wait with an inactivity watchdog and an independent finite overall safety bound. Only validated forward progress for the operation under test can renew the inactivity deadline. Repeated or irrelevant observations cannot extend it. Reject regression, malformed frames, child exit and invariant violations promptly. Bound each read by the earlier deadline. Justify the budgets against scheduling and cleanup requirements. Use real monotonic clocks for external work. No larger timeout alone, relaxed counts, blind sleeps, retries to green, skipped tests or success inferred from elapsed time.
- Preserve structured failure context through the existing sanitized publication diagnostics. Distinguish inactivity, overall expiry, invalid or closed observation streams and invariant failures. Include bounded target and observed counts, last valid counters, elapsed and idle time, and an allowlisted reason when available. Mark missing observations explicitly. Never retain arbitrary panic text, raw frames, environment values or credentials. Malformed or oversized diagnostics must neither leak data nor affect verdicts, exit status, cleanup or the original failure.
- Add deterministic native tests with controlled progress and delays. Require success for slow advancing cycles inside the safety bound. Require failure for a stall, duplicates, out-of-order or malformed frames, child exit, individual counter violations and progress that exceeds the absolute bound. Verify that 99 cycles cannot pass and that a transient violation cannot be hidden by later recovery. Test sanitized propagation, bounds and missing evidence with the existing QA helpers.
- Run the full affected native suites, real etcd and publication runners, including R05 and both retry controls, and the QA suite. Require fresh evidence from the edited candidate. Preserve case registration, both positive and negative controls, coverage thresholds and required hosted jobs. Neither a smoke run nor a later passing retry discharges an earlier unexplained failure.

### Allowed Paths
- crates/quervant-distributed/src/**
- crates/quervant-distributed/tests/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-A0-B: Enforce and inspect bounded provider and worker filesystems

### Status
SUSPENDED

### Goal
Build the test-only launch and inspection primitives that realize A0-A reservations with rootless Podman locally and Docker on hosted Ubuntu. Exercise them with a disposable, bounded probe. Leave the live runner switchover to A0.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-SYNC-B

### Acceptance
- Use unprivileged read-only roots and explicitly size-limited writable paths. Cover RustFS's declared /data parent, logs, temporary paths, shared memory and runtime-created mounts. Keep the pinned RustFS image and scoped credentials. The worker must isolate scratch, etcd and test output from writable checkout, toolchain and build caches.
- Inspect effective mount types, identities, capacity, permissions, log configuration and image-created volumes behind a startup barrier. Refuse unknown or unexpected writable storage before allowing workload writes. Verify both runtime variants without privileged setup or host filesystem changes.
- Require a verified dedicated bound before using a supplied service for bounded work. Reject an unqualified endpoint before mutation. Preserve legacy external service handling. Never redirect, stop or inspect unrelated storage.
- Prove the kernel limit and reclamation with a tiny real allocation and a refused excess write. Exercise a hidden parent volume and incorrect effective limits. The probe must own, remove and verify its own resources on success and failure without relying on later cleanup work. Keep multi-service execution out of this PR.
- Implement one probe at `tests/fixture/qualify_storage.py` with explicit `--runtime podman` and `--runtime docker` modes. Local independent VERIFY owns the appended host-only check on rootless Podman. The existing hosted Ubuntu `rustfs` job runs `python3 tests/fixture/qualify_storage.py --runtime docker` under the required `rust` gate. The coding agent implements and inspects both modes, runs the eight unmarked checks and deterministic QA tests, and leaves real probe execution to these gates. No workflow edits are required in A0-B.
- Require the same real enforcement, refused write, reclamation and verified cleanup on both runtimes. Reserve a tiny disposable allocation through A0-A within the shared 20,000,000,000-byte and memory limits. Bound each run and reserve time for cleanup before the 10-minute CI timeout. Never fill the host, fall back to another runtime or use the existing RustFS service as the probe. Missing prerequisites, an inconclusive refusal or unverified cleanup must fail the gate. Report the runtime, phase, effective limit, observed result and cleanup outcome without secrets. Synthetic tests cannot satisfy either real gate.

### Allowed Paths
- tests/fixture/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'
- host-only: python3 tests/fixture/qualify_storage.py --runtime podman

## D06-PRE-A0-C: Monitor shared usage and stop admission on accounting loss

### Status
PENDING

### Goal
Implement a monitor over the admitted stores and launch primitives. Supply a bounded sampling interface and a single stop signal for the owner. Leave process teardown and final result publication to their respective owners.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-A0-B

### Acceptance
- Read allocated usage before setup, at every phase boundary, at least once per second during execution and through cleanup. Count aliases once, include unlinked-open allocations and keep combined current, sampled peak and conservative peak across retries. Distinguish measured bytes from reservations.
- Require an enforced sublimit or reserve worst-case growth before dispatch. Cover bursts between observations, writes in flight and shutdown. A sample cannot authorize unbounded growth. Refuse the next operation on lost input, missed deadline, monitor death or exhausted capacity.
- Order admission, sampling and transition to cleanup so a disappearing mount cannot produce a false zero. Keep the last defensible residual bound until verified removal. Expose store, cause, ceiling, peak and residual to the owner. Report unknown accounting as failure.
- Use controlled clocks, barriers and small stores to test short bursts, unlinked files, slow probes, simultaneous nested dispatch, monitor loss and cleanup races. Prove no dispatch after closure and bounded monitor shutdown without fixed sleeps as evidence.

### Allowed Paths
- tests/fixture/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-A0-D: Reap owned workers and verify cleanup across interruption and recovery

### Status
PENDING

### Goal
Connect the budget, launch primitives and monitor in a reusable fixture lifecycle. Exercise this lifecycle independently of the legacy runner entry points and of the final CI wiring.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-A0-C

### Acceptance
- Give each run and nested operation a verifiable owner. Track exact process and runtime identities through partial creation, replacement and teardown. A nested stop must leave siblings and the outer reservation intact.
- On success, failure, startup error, monitor loss and handled signals close admission, cancel and join owned workers, then remove and verify owned temporary files, containers and volumes. Bound every wait and inventory call. Preserve failures and report uncertain removal with the remaining charge.
- Detect stale resources before reuse. Preserve detached volume identity across a failed removal or interrupted cleanup. Failed enumeration is unknown. Protect reused names, foreign or shared attachments, external providers, quarantines and caches. Never authorize deletion from a name, timing or inventory difference alone.
- Test retries, concurrent ownership, lost inventories, abrupt owner loss and bounded cleanup using small deterministic cases. Include a real owned lifecycle with independent absence checks and a surviving foreign control. Prove that uncertain cleanup blocks success and new work. No global prune or runtime reset.

### Allowed Paths
- tests/fixture/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-A0-E: Finalize native test results after verified artifact cleanup

### Status
PENDING

### Goal
Make the repository's existing QA result helper responsible for preparing case output, cleaning its private temporary inputs and publishing one final outcome. Exercise its public calling convention independently. Keep service wiring in A0.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-A0-D

### Acceptance
- Keep the existing versioned result and case schemas, exit codes, required case identities and standalone behavior. Validate bounded input and the complete outcome before publication. Preserve credential isolation and redact diagnostics.
- Use the lifecycle outcome and verified ownership of temporary files. A late cleanup, accounting or monitor failure must prevent PASS. Preserve an independently established earlier failure and its reason while surfacing cleanup errors. Distinguish monitor-driven cancellation from unrelated interruption or missing evidence.
- Reject malformed, conflicting, stale or oversized evidence, identity substitution and failed removal. Preserve unrelated files and existing authoritative results. Ensure publication cannot expose premature success. No new receipt format or log-based acceptance.
- Test normal, nonzero, interrupted, missing-case and partial-output paths through the helper and its public entry point. Use targeted fault injection and positive controls for finalization failures. Preserve current callers while allowing the retained integration to use the shared finalizer.

### Allowed Paths
- tests/qa/**
- docs/QA_EXECUTION_POLICY.md
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-A0-F: Make distributed host test subprocess shutdown deterministic

### Status
PENDING

### Goal
Bound the existing Rust host test subprocess lifecycle and diagnostic capture. Resolve process synchronization independently of the Python fixture implementation. Keep production process semantics and the merged SYNC assertions intact.

Work from current main and merged dependencies. Use docs/distributed/D06-PRE-ROADMAP-ASSESSMENT.md for the split, the D06-PRE control-plane architecture §8 and D06 ingestion architecture §9 for the combined 20,000,000,000-byte ceiling and resource limits. Preserve production behavior and legacy gates. Register native tests at introduction. Follow docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md. PLAN and REPLAN must specify AUTO-RESOLVE within this scope, work bounds, affected features and additional QA. Codegrinder owns verification, independent review, hosted rust and merge.

### Dependencies
- D06-PRE-A0-E

### Acceptance
- In crates/quervant-distributed/src/host/tests/real.rs and necessary test-only support, tie readiness, signal delivery, settlement and shutdown to the intended child and observed transition. Keep real process paths and existing authority, lock, lease and quarantine assertions.
- Bound output and drain pipes concurrently. Handle delayed handlers, child exit, closed or inherited pipes, startup errors and cancellation. Use finite deadlines, surface the last observed state on failure and join or reap every owned child and reader on each exit.
- Use deterministic positive and negative controls for premature signals, failing exits, saturated output and delayed termination. A sleep, larger timeout, retry or elapsed time cannot prove progress. Prove release and cleanup independently of diagnostic text.
- Exercise affected host tests under default and all-feature configurations and through their registered authenticated etcd and scoped RustFS runners. Preserve exact case selection, feature coverage and missing-case failures. Avoid production edits or extra physical clusters.

### Allowed Paths
- crates/quervant-distributed/src/host/tests/**
- crates/quervant-distributed/src/host/test_support.rs
- crates/quervant-distributed/tests/support/**
- tests/qa/**
- docs/TESTING.md

### Checks
- cargo fmt --all -- --check
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85
- cargo fetch --locked && PROTOC="$(python3 tests/etcd/protoc-path.py)" && export PROTOC && RUSTDOCFLAGS="-D warnings" cargo doc --locked -p quervant-distributed --all-features --no-deps
- git diff --check
- bash tests/etcd/run.sh
- bash tests/distributed/run-publication.sh
- python3 -m unittest discover -s tests/qa -p 'test_*.py'

## D06-PRE-A0: Enforce real fixture resource limits and verify owned cleanup

### Status
SUSPENDED

### Goal
Implement §8 and docs/distributed/D06-INGESTION-ARCHITECTURE.md §9 in test support and the existing etcd, RustFS and combined runners before adding service cases. Preserve the original suite, result protocol and product behavior. Count nested runners once.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-A0-F

### Acceptance
- Keep D06-PRE and D06 real cases serial on one small cluster using at most two real data shards and bounded documents, versions, caches and output. Explicitly budget the temporary files, etcd, local provider, concurrent processes and workspace overlap. Never create real or memory-backed engines for high-count routing tests.
- Before expensive setup, check the combined requirements on each relevant local filesystem and available memory including applicable container limits. Prevent overcommit by concurrent owned fixtures. Insufficient capacity yields a clear environment failure before launch. Exercise tight headroom, overflow, shared paths and unavailable capacity with small injected measurements.
- Test the actual runner exit paths for success, nonzero result, partial startup and handled interruption. Join children and verify cleanup of owned resources including temporary directories and owned provider volumes. Report residual resources and preserve ownership boundaries, quarantines, shared caches and externally supplied services. No global cleanup, new evidence files or custom log validators.
- Use existing real runners and their native result contracts. Verify that a missing service or required test fails closed, that external-service mode does not tear down the supplied provider, and that classification and CI retain the existing gates. Include an owned small-fixture setup and teardown acceptance case.
- Enforce one inclusive 20 GB (20,000,000,000 bytes) combined storage maximum across setup, all phases, retries, overlap and cleanup. Include all three etcd members, RustFS data and writable layers, test workspaces, scratch, logs and test outputs. Bound additional build and image space separately. Fail before launch if the aggregate bound cannot be enforced.
- Sample at phase boundaries and at least every second, capture between-sample peaks or conservative upper bounds, and report current, peak, ceiling and residual bytes with cause. Stop safely on lost accounting or exhaustion. No polling-only enforcement. Test one-byte excess, aliasing, short bursts, shared budgets, unlinked files and monitor death with tiny limits and an actual bounded allocation. Do not exhaust host resources.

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

## D06-PRE-A: Define versioned control records and strict paged contracts

### Status
PENDING

### Goal
Implement the pure §2 layout, exact typed keys, records, checked counters and bounded API contracts. Keep v2 unavailable to production hosts. Preserve v1 bytes and rejection behavior.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-A0

### Acceptance
- Cover selector, directory, binding, row, reverse entry, account, claim and cursor identities. Encode canonical order, exact key/value binding, validated counts, versions and integrity. Reject wrong-cluster, malformed, unknown, oversized and aliased values before allocation.
- Keep the D02 per-index limit. Demonstrate 129 managed shards, more than 16 indexes and nodes in independently keyed records. Validate final ordinal, overflow, empty and unassigned rows. Never replace v1 arrays with larger cluster-sized arrays.
- Freeze point, page and progress types plus typed incomplete, capacity, expired and unsupported failures. Explicitly reject unrepresentable legacy views. Test unchanged v1 golden vectors and errors.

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

## D06-PRE-B: Read pinned pages and guard the selected backend

### Status
PENDING

### Goal
Implement selected-generation point and paged reads and narrow backend transaction primitives under §§2–3. Keep selector writes restricted to the later offline path. Exercise with test-owned setup.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-A

### Acceptance
- Bind the trusted selector, both cluster IDs, exact revision, generation and prefix. Bound keys, response bytes, allocations, receive limits and pages. Reject missing rows, nonprogress, foreign continuations and mixed anchors.
- Exercise real authenticated etcd pagination at one-record pages, concurrent change, compaction, leader expiry, wrong cluster and access denial. Discovery can restart. Coherent decisions must discard partial reads on invalidation.
- Allow only prescribed typed operations, keys, comparisons and byte bounds. Reject arbitrary transactions, stale proofs and illegal writes. Verify no new v1 write, fallback or automatic bootstrap.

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

## D06-PRE-C: Stage and publish complete managed bindings

### Status
PENDING

### Goal
Implement §3.1 management, invalidation and bounded retirement before scheduling. Preserve D02 lifecycle, schema, provisioning and D04 metadata guards.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-B

### Acceptance
- Reserve checked metadata headroom, stage every ordinal and advance progress atomically. Guard exact replay and reveal the full binding once. A shortage of data-node capacity leaves the full policy pending.
- Exercise 128 to 129, 17 indexes, 1,024 per index, rejection of 1,025 and totals above 1,024 with compact pages. Reject topology drift, corrupt holes and counter or quota exhaustion without partial admission.
- Under authenticated etcd inject interrupted staging, ambiguous replies, concurrent creation, leadership change, schema conflict, invalidation and stale generation reads. Ensure recovery is idempotent and bounded. Preserve protected historical domains.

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

## D06-PRE-D: Replace fleet-wide configuration with a paged trusted directory

### Status
PENDING

### Goal
Implement the §§2, 4 and 6 versioned directory, streaming configuration validation, indexed endpoint and principal resolution and safe configuration generation publication. Leave production layout opt-in disabled.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-C

### Acceptance
- Check uniqueness across pages for NodeId, host roots, identities, principal and certificate bindings. Verify cluster pair, trusted root, per-host sums and revoked or removed identities. No unbounded peer cache or whole-fleet file requirement.
- Stage then publish a complete immutable generation with leadership and old-generation guards. Reject share reuse, removal with debt, in-place replacement of a live binding and rollback. Exercise interruption and ambiguous publication with real etcd.
- Test over 16 and over 64 synthetic peers and input larger than a v1 config file using bounded reads. Prove exact allowed and denied mTLS paths and cache eviction. Preserve D01 endpoint limits and version-1 parsing.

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

## D06-PRE-E: Bind membership, enrolment and revocation to exact identities

### Status
PENDING

### Goal
Integrate D03 leased live membership, epochs, reports and D05 enrolment with selected directory entries. Use dedicated v2 identity guard projections without broadening node privileges.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-D

### Acceptance
- Keep immutable binding and denial history, reverse uniqueness, monotone counts, exact epoch and live lease proofs. Validate v2 counter rollover past the historical 65,536 limit, checked exhaustion and v1 compatibility with bounded fixtures. Never authorize a new incarnation from an old channel or an unverified generation.
- Exercise real RBAC, enrolment replay, revocation after membership loss, reconnect, unchanged and stale reports, term and configuration races, role restrictions and lease expiry. Reject partial identities and wrong principals.
- Use compact metadata to cross old node and peer boundaries. Validate bounded per-node reports and directory reads without truncating active assignments. Keep unsupported role and format handling fail-closed.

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

## D06-PRE-F: Calculate resource eligibility and conserved reservations

### Status
PENDING

### Goal
Implement §4 checked eligibility, claim transitions and release rules as shared pure logic used by the scheduler and local node. Do not derive shard count from raw free bytes.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-E

### Acceptance
- Test 512 MiB conversion, max of role minimum and policy, min of share and profile, per-host sums, bytes, role slots, bootstrap, shared provider limits and domains. Check exact fit and one-unit deficit for each dimension and overflow.
- Conserve reservations through planned, open, replacement, cancellation, pinned, draining, quarantined and proven release states. Reject duplicate or stale releases. Treat capacity changes as scheduling inputs without changing routing.
- Demonstrate fragmented capacity, deterministic refusal reasons, failed nodes with retained charges and feasible recovery after adding capacity. Compare small randomized sequences with a deterministic independent accounting model.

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

## D06-PRE-G: Commit atomic assignment, reverse indexes and charges

### Status
PENDING

### Goal
Implement the §3.1 typed single-transition commit for desired changes. Maintain reverse entries, placement revision, monotone tokens, account totals, claims and bootstrap permits atomically.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-F

### Acceptance
- Project exact guarded dependencies including old and new nodes, catalog, leadership, generations, denials, leases and affected resource keys. Validate absence on create. Prove every worst-case encoded shape fits the typed v2 envelope in §3.1 without expanding the v1 three-write path. Reject missing or extra guards and writes.
- Exercise authenticated etcd competing leaders, capacity races, changed live records, ambiguous commits, stale tokens and duplicate settlement. Verify rows, reverse links, charges and current identity independently after each fault.
- Ensure no-op and cursor-only writes preserve assignment revisions. Keep unproven old debt on its original host and preserve a bounded path to settle it. No index-wide rewrite or release by silence.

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

## D06-PRE-H: Reconcile incrementally with fair deterministic progress

### Status
PENDING

### Goal
Implement §3.2 bounded turn execution, priority ordering, candidate progression and persisted discovery hints. Integrate admission and the atomic commit. Maintain one renewal-priority driver.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-G

### Acceptance
- Meter pages, point reads, bytes, calls, probes, time and commits before dispatch. Exercise tiny windows, first feasible node on the last page, continuous churn, stale work, cancellation, wraparound, compaction and leadership replacement.
- Preserve P−2 through P3, eligibility before score, sticky placements and fresh D05 replacement checks. No elective movement, unavailable-as-ready status or skipped deficit. Show eventual progress in stable feasible topologies.
- Run the full §8.2 logical matrix, measure peak work and compare deterministic replay. Exercise real etcd resumption and compare conflicts with one tiny cluster. No hidden per-turn full scan or per-shard task creation.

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

## D06-PRE-I: Drive physical lifecycle from node-local pages

### Status
PENDING

### Goal
Integrate §§4 and 6 with real D05 readers, writers, local locks, probes, reports and cleanup. Use bounded reverse pages and exact canonical revalidation. Preserve existing private writer semantics.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-H

### Acceptance
- Charge actual opens, rollover and overlap before allocation. Reconcile claims idempotently. Keep pins, unresolved cleanup, quarantine and lost-member debt charged across restart. Reject old-generation release and changed roots.
- Exercise real Empty and committed reader and writer states, replacement before drain, same-slot gap, held pin, delayed cleanup, cancellation and capacity recovery. Prove no false Ready or Released via actual handles.
- Run real scoped provider and authenticated control paths within §8. Verify paged refresh after churn and leader changes. Retain all original D05 behavior and bounded shutdown.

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

## D06-PRE-J: Carry control projections through grant and ownership fencing

### Status
PENDING

### Goal
Implement §5.1 for D04 provisioning, eligibility, allocation, grant replay, recovery and owner installation using the selected binding and exact participant proofs.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-I

### Acceptance
- Retain typed transaction validators, checked epochs, NORMAL recovery and provisioning domains, owner identity and exact immutable routing. Reject stale assignment or revocation even on replay. Do not reissue an uncertain mutation.
- Exercise real authenticated etcd conflicts and scoped RustFS owner installation, replacement and partial provisioning. Independently verify grants, QPUB and unaffected shard histories. Reject attempts to bypass Authority-only operations.
- Cover old generation, current generation and adjacent shard substitution. Ensure ordinary grant work never reads all shards and no activation occurs as a side effect.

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

## D06-PRE-J2: Preserve publication and reconciliation on paged state

### Status
PENDING

### Goal
Complete §5.1 for provider publication, read-only historical reconciliation, recovery barriers and current eligibility. Keep service permissions explicitly singleton until D06-E2 and E3.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-J

### Acceptance
- Bind caller, original attempt and intent, installed grant, workspace, predecessor, exact shard and assignment. Keep sole QPUB CAS and original-token semantics. Preserve historical reconciliation after replacement without authorizing fresh writes.
- Exercise subset reads, live revocation, loss before and after provider submission, restart, ambiguous outcomes, concurrent recovery, stale reader and old writer against authenticated services. Assert actual provider and cold-opened contents.
- Prove one elected driver, strict lease proof timing and no new cross-store success claim. No new remote administration surface or per-shard service instances.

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

## D06-PRE-K: Build bounded evidence for one complete index

### Status
PENDING

### Goal
Implement the §5.2 read-only operation and exact typed transaction projection, including deployment envelope validation. Keep the activation mutation separate.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-J2

### Acceptance
- Stream at one pinned anchor. Test count, binding, bitmap, domain coverage, both role witnesses, exact Empty and committed base, independent physical probes and final pointer recheck. Discard on invalidation or expiry.
- Project every distinct witness and guard, including live lease and denial. Test 129 and 1,024 logical ordinals, duplicate and disjoint witnesses, last-page failure and one over the deployment envelope with lightweight data. Bound tasks and encoded memory.
- Use real D05 probes, etcd and RustFS to test one-record pages, wrong identity, missing reader, stale writer, last-shard conflict and lost proof. Evidence is single-use, private and unusable across calls.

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

## D06-PRE-K2: Commit guarded activation and reconcile exact receipts

### Status
PENDING

### Goal
Implement one typed v2 activation CAS under §5.2. Keep v1 transaction limits unchanged. Validate configured capacity against the actual backend and fail closed on unsupported envelopes.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-K

### Acceptance
- Enforce exact projections, no-delete range guards, encoded byte and operation preflight, leader and catalog proofs, and atomic meta, entry and operation receipt. Reject partial, overbroad, truncated or split compares.
- Exercise a real authenticated backend at the supported envelope with bounded metadata-only comparison inputs and no large topology. Include changed last guard, lease expiry, revocation, prefix conflict and wrong generation. Refuse capability claims beyond verified limits.
- On the small real cluster exercise success, lost response, exact historical replay, conflicting reuse and loss after activation. Inspect catalog and provider state independently. No availability promise or automatic downgrade after Active.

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

## D06-PRE-L: Prepare offline migration and verified layout selection

### Status
PENDING

### Goal
Implement §7 offline tools, preflight, staged import, independent equivalence scan and atomic selection. Keep general production startup gated until M. Include a scoped operator procedure in the allowed operational documentation.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-K2

### Acceptance
- Verify stopped participants, fenced legacy credentials, quiesced leases, source identity, old debt, protected domains, approved directory and inactive destination. Validate the complete paged enrolment import, three immutable indexes, revocations and lifetime counter. Preserve all binding, assignment and grant high-water marks. Never copy liveness.
- Use real etcd and RustFS on one isolated cluster to interrupt each stage, corrupt or omit the final row, change source revision, lose switch response and retry. Verify existing commitments, exact token continuity and denial history.
- Test abandonment before selection and fail-closed recovery after it. Reject mixed binaries, fallback, automatic storage resets, destructive deletion, stale principals and duplicate activation. Keep fresh initialization separate.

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

## D06-PRE-M: Wire versioned control into production hosts

### Status
PENDING

### Goal
Enable strict §6 opt-in configuration and checks on the Coordinator and Search Nodes after migration and all v2 paths are available. Connect startup, election, scheduling, point reads, probes, shutdown and diagnostics. No ingestion endpoint.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-L

### Acceptance
- Retain v1 strict parsing and singleton scope. Validate selected directory, identities, deployment bounds and both cluster IDs before admitting service. Reject mixed layouts, downgrade, wildcard grants and premature authority_indexes.
- Exercise actual binaries in the existing harness with authenticated etcd and RustFS, small pages, fresh start, offline transition, leader replacement, old principal exclusion, capacity loss, retained work and recovery. Check one production singleton scope explicitly.
- Bound peer cache, reverse refresh, work queues, retries, traces and shutdown. Expose exact pending reasons and continuation semantics. No complete-state allocation or per-shard listener. Keep production v2 selection explicit.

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

## D06-PRE-N: Qualify control scale, bounded failure and the D06 handoff

### Status
PENDING

### Goal
Qualify the composed paths under §8 with production implementations and independent native oracles. Add tests and repair in-scope defects. No new product feature, automatic handoff or qualification ledger.

Apply docs/distributed/D06-PRE-CONTROL-PLANE-ARCHITECTURE.md, docs/distributed/D03-COORDINATOR-PLACEMENT.md, docs/distributed/D04-PUBLICATION-AUTHORITY.md, docs/distributed/D05-SEARCH-NODE-ARCHITECTURE.md, docs/HIGH_PERFORMANCE_ENGINEERING_GUIDE.md, docs/QA_EXECUTION_POLICY.md and docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md against fresh main after the design and dependencies merge. Preserve standalone Core, legacy behavior, existing QA, independent review and required hosted rust. Roadmaps, architecture decisions and grind.toml are operator-owned. PLAN and REPLAN must include AUTO-RESOLVE for necessary in-scope edits to any allowed path, including files absent from the first map. Specify exact design, work bounds, commands and feature regimes for every affected crate. Run mandatory Checks and additional QA gates. Own real runner registration and CI selection when behavior first becomes executable. Follow §8 for every test, including the shared 20,000,000,000-byte storage limit for the real fixture. High counts use compact metadata and zero shard engines. Repair in-scope failures and rerun affected gates. Escalate evidenced blockers or architectural conflicts. Codegrinder owns verification, review, publication, hosted CI and merge.

### Dependencies
- D06-PRE-M

### Acceptance
- Run the full lightweight matrix with at least 129 shards, 17 indexes and 65 nodes, simultaneous resource constraints, node loss, last-page conflicts, compaction, restart and starvation controls. Compare small converged assignments to an independent model and count peak work at fixed budgets.
- Run serial production process and authenticated provider fixtures at one or two data shards only. Exercise real leader loss, retained debt, recovery, publication ambiguity, reader readiness, activation, upgrade and legacy denial. Distinguish trusted multi-shard setup from the future D06-E3 endpoint.
- Verify the aggregate 20,000,000,000-byte storage monitor, actual small-case peaks, clean teardown and low-resource failures under §8. Preserve inherited gates. No large physical cluster or independent memory-backed engine simulation.
- Review documented constraints against implementation and establish D06 prerequisites. Leave status changes and switching grind.toml to the separate maintainer closeout after merge.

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
