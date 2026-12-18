# D04 closeout — Publication Authority and fenced writer grants

**Status: DONE (2026-12-10).** D04-ARCH and all twelve D04 implementation PRs are merged into `main`. The closeout baseline is the D04-I merge, `ab3c08921e7884a6c86c22dacd34c5cc762e0c76`. At D04 closeout D05 was PLANNED; see the subsequent [D05 closeout](D05-CLOSEOUT.md) for current status.

This is an operator-maintained implementation-status and architectural handoff, not a new safety protocol, qualification ledger, release certification, or substitute for executable tests. The binding design remains [D04 architecture](D04-PUBLICATION-AUTHORITY.md), including CR-1–CR-3, and [FP-002, GC-002 and DR-002](06-SAFETY-PROTOCOLS.md). The [execution roadmap](D04-PUBLICATION-AUTHORITY-ROADMAP.md) retains the original identifiers, dependency graph, scope, acceptance and checks; only its twelve status values are changed to DONE.

## Merged scope and hosted evidence

[D04-ARCH / PR #153](https://github.com/yduchesne/quervant/pull/153) established the approved design and decomposition. Each implementation PR below is merged and its final PR-head Rust CI workflow completed successfully, as observed on 2026-12-10. These ordinary GitHub references are historical navigation, not test certification. A later code change must meet its own applicable gates.

| Roadmap item | Merged PR | Final hosted Rust CI | Delivered responsibility |
|---|---|---|---|
| D04-A | [#155](https://github.com/yduchesne/quervant/pull/155) | [PASS](https://github.com/yduchesne/quervant/actions/runs/47750098621) | Exact-token conditional ObjectStore API; coherent versioned reads, strict create and CAS, typed ambiguity and real-provider acceptance. |
| D04-B | [#157](https://github.com/yduchesne/quervant/pull/157) | [PASS](https://github.com/yduchesne/quervant/actions/runs/47985536200) | Scoped Writer, Authority and Reader credentials; fail-closed conditional pointer replacement policy, including wildcard rejection. |
| D04-C | [#158](https://github.com/yduchesne/quervant/pull/158) | [PASS](https://github.com/yduchesne/quervant/actions/runs/47993691892) | Canonical per-shard QPUB pointer, typed identities and pure transitions. |
| D04-P1 | [#159](https://github.com/yduchesne/quervant/pull/159) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48012789206) | Fenced provisioning lifecycle and explicit initial allocation/recovery domains. |
| D04-P2 | [#160](https://github.com/yduchesne/quervant/pull/160) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48036886631) | Durable initial pointer creation/confirmation and cross-store provisioning resume. |
| D04-D | [#163](https://github.com/yduchesne/quervant/pull/163) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48233263642) | Durable leader-fenced grant allocation and replay. |
| D04-E | [#164](https://github.com/yduchesne/quervant/pull/164) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48299737421) | Exact-grant owner installation via conditional pointer update. |
| D04-F | [#165](https://github.com/yduchesne/quervant/pull/165) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48388833545) | Cluster-neutral core preparation, explicit-base writer and exact-generation reader/verification. |
| D04-G1 | [#166](https://github.com/yduchesne/quervant/pull/166) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48478918588) | Immutable intent/history codecs and read-only publication reconciliation. |
| D04-G2 | [#167](https://github.com/yduchesne/quervant/pull/167) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48522174136) | Sealed-caller, fenced generation publication and authorized historical reconciliation. |
| D04-H | [#168](https://github.com/yduchesne/quervant/pull/168) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48572149886) | Privileged recovery-generation barriers and guarded allocation reset/reopening. |
| D04-I | [#169](https://github.com/yduchesne/quervant/pull/169) | [PASS](https://github.com/yduchesne/quervant/actions/runs/48618766494) | Real-service cross-component integration and bounded deterministic state exploration. |

D04-B was merged from the recorded forced branch `prflow/D04-B-force-00000001`, not the original blocked branch. Preserve Codegrinder's original workflow state/selection evidence when inspecting completion; do not infer merge identity from the DONE label or create a fresh execution state merely to replay this roadmap. The pinned RustFS 1.0.7 prerequisite upgrade is [PR #156](https://github.com/yduchesne/quervant/pull/156). The D04-F hosted run ultimately passed after its cancellation recovery.

## Delivered architectural boundary

### Control-plane authority and provisioning

- etcd owns catalog topology, desired placement, fenced leadership, grant allocation and the explicit recovery admission gate. The ObjectStore QPUB pointer is the sole authoritative installed-owner/committed-generation record per logical shard. Node reports remain observations, not authority or proof of data-plane readiness.
- `Coordinator::begin_provisioning`, `initialize_provisioning_shard`, `confirm_provisioning_shard` and `finish_provisioning` establish/confirm initial pointers and the explicit durable grant-allocation and NORMAL recovery domains. Missing required metadata is not permission to recreate a domain. Provisioned is not Active.
- `allocate_writer_grant` commits a fenced etcd transaction; `install_owner` installs the exact current grant with a conditional ObjectStore transition. Ownership changes preserve committed data and advance the owner epoch within its recovery generation.
- Allocation and pointer updates have separate linearization points; no cross-store atomic transaction or global revision exists. An old writer may serialize before successor installation, but cannot publish under its stale grant afterward. Lease loss alone cannot revoke an already submitted ObjectStore operation.

### Preparation, publication and recovery

- Core `ExternalPublicationWriter` opens from an explicit empty/committed base and prepares immutable candidates without reading or writing remote CURRENT. `ExternalGenerationReader::open_exact` and `verify_remote_generation` verify/materialize a caller-selected generation; standalone `RemoteIndexWriter` and its own CURRENT contract remain unchanged.
- The Authority validates sealed caller identity, exact installed owner/grant, catalog/control anchor and NORMAL recovery gate, and independently verifies the candidate. It preserves prior confirmed history and the immutable intent before an exact-token pointer CAS. No alternate writable publication pointer or blind CAS replay is introduced.
- `reconcile_publication` and the trusted recovery path use the exact original persisted intent and CURRENT/required preserved history. A previous uncertain operation cannot be declared uncommitted merely because current admission fails or a later CAS conflicts. Unavailable or inconsistent proof fails closed.
- `recover_generation` closes ordinary admission, installs the source/target-bound barrier, verifies the post-barrier committed state, resets only the existing allocation domain, finishes the barrier and reopens admission under fenced control. Ordinary Coordinator/node failover does not imply recovery-generation advancement.
- The retain-all policy protects candidate dependencies and confirmed history while deletion safety is unresolved. No destructive remote reclamation is enabled by D04.

Source entry points for subsequent planning: [control module](../../crates/quervant-distributed/src/control/mod.rs), [Coordinator driver](../../crates/quervant-distributed/src/control/driver.rs), [publication module](../../crates/quervant-distributed/src/publication/mod.rs), [sealed caller contexts](../../crates/quervant-distributed/src/publication/caller.rs), [core external publication](../../crates/quervant-core/src/remote/external.rs), and [D01 service admission](../../crates/quervant-distributed/src/service/mod.rs).

## Qualification and remaining limitations

D04-I's [final hosted workflow](https://github.com/yduchesne/quervant/actions/runs/48618766494) completed successfully: scope, real authenticated etcd catalog/control, workspace (including all-feature tests and coverage), real RustFS (including the combined D04 publication suite), benchmark-adapter/Python contracts and the required `rust` aggregate. The normal runners and native tests remain the acceptance source. Relevant executable boundaries include:

- `bash tests/rustfs/run-d04.sh` for the D04 real-provider cases and `bash tests/distributed/run-publication.sh` for the combined real-service publication suite, with owned fixture setup and fail-closed exit propagation. The combined runner uses pinned etcd 3.6.17, the qualified pinned RustFS fixture and the repository's pinned Rust toolchain.
- [Integrated publication tests](../../crates/quervant-distributed/src/control/tests/publication_g2_real.rs) and [shared fixture](../../crates/quervant-distributed/tests/support/publication.rs): provisioning, actual core document preparation and handoff, competing publication, lost acknowledgment/reconciliation, failover and recovery barriers. Assertions cover authoritative persisted state and materialized document results, not only mock responses.
- [Bounded deterministic model](../../crates/quervant-distributed/src/control/tests/publication_i_model.rs): actual pointer transitions and grant/owner operations over in-memory control/storage models, branch-specific durable bytes and independent confirmation oracles; bounded exploration through eight transitions. This supplements, but does not replace, real-provider tests or establish an unbounded proof.

D04's completion must not be interpreted as:

| Remaining boundary | Consequence / owner |
|---|---|
| Arbitrary provider or deployment qualification | Conditional semantics and IAM isolation are qualified for the tested pinned RustFS configuration, not all S3 providers, multi-node RustFS, arbitrary IAM or production credential distribution/rotation. Unsupported/unproven configurations remain fail-closed. |
| Production node enrolment, credential lifecycle or caller issuance | The D04-G2 sealed node caller is a crate-internal seam; production issuance stays closed until trusted durable principal-to-incarnation enrolment and service wiring are delivered. D05 owns the required lifecycle integration; broader deployment/admin remains D13. |
| Active writer/reader or Search Node availability | Neither installed ownership, Provisioned status, nor a D03 node report proves activation or exact-generation reader readiness. D05 owns real node/replica lifecycle, safe handoff, bounded bootstrap and drain. |
| Ingestion or distributed query service | D06 owns routed mutation admission, batch replay and client acknowledgments; D07 owns query routing, pinned snapshot selection and distributed query execution. D04 reconciliation is not client DURABLE/SEARCHABLE delivery. |
| Retention and full disaster recovery | D14 still owns safe deletion barriers, retention/pin protocols, controlled metadata restore/quarantine and full DR. Retain-all remains in force; undetectable out-of-band rollback is not solved by D04-H. D13 owns operational orchestration. |
| Cross-subsystem or v0.2 release acceptance | IG-02 and IG-05 have a delivered D04 contribution, but their broader consumer/retention/restore obligations are not closed here. D15 owns release-level integration/qualification. |

No new runtime tests are run by this documentation closeout; no coverage percentage, execution count or formal proof beyond the recorded hosted and source evidence is asserted.

## D05 planning handoff

D05 — Search Node shard lifecycle — is the next work package, dependent on D03–D04. Its controlling requirements are [placement and reader lifecycle](01-TOPOLOGY-PLACEMENT.md), [availability and operations](04-AVAILABILITY-OPERATIONS.md), [DS-001 service protocols](09-SERVICE-PROTOCOLS.md) and the [distributed roadmap](ROADMAP.md). D05 must compose the delivered primitives, not add a second authority, redesign publication or assume a future ingestion/query engine.

### Reuse versus remaining implementation

| Available at D04 closeout | D05 must establish |
|---|---|
| D01 `Principal`, `ServiceRole`, service admission and transport foundation; crate-internal `NodeEnrollment::new` / `PublicationCaller::node` seams | Durable, trusted binding of the authenticated Search Node principal to its exact current node/incarnation; fail-closed stale/replayed identity handling, narrowly authorized service surfaces and credentials without exposing forgeable caller constructors. |
| D03 `NodeAgent`, `ControlReader`, desired assignment and incarnation/revision observations | Node lifecycle and assignment reconciliation with explicit cancellation, resource accounting, generation-bound readiness and stale-work rejection; a report alone must never authorize data-plane use. |
| Core `ExternalGenerationReader::open_exact`, snapshot/pin support, independent verification and disposable local materialization | Bootstrap verified authoritative generation and manifest, enforce per-node and cluster resource caps, activate exact readers independently of writers, retain in-flight pins through drain and never substitute a different generation. Define empty/uncommitted behavior explicitly. |
| D04-P1/P2 Provisioned boundary, D04-D/E grant/owner transition, core `ExternalPublicationWriter::open_from_base` and D04-G/H confirmation/recovery | Bind an active writer to installed ownership and the exact verified committed base, reconcile outstanding intent and mutation state, fence old work across handoff/recovery/lease loss and keep writes unavailable until prerequisites hold. No routed mutation API or client acknowledgment semantics before D06. |
| D04-I combined fixture and actual-document oracles | Real Search Node lifecycle acceptance (not merely direct calls on test-process drivers), including authenticated identity, cold cache, assignment/incarnation churn, activation-before-drain, failure/restart and bounded cleanup. |

### Proposed reviewable decomposition (not an executable roadmap)

The following split is a planning recommendation, not assigned PR identifiers, approved architecture, implementation permission or a change to D05 acceptance. Finalize precise interfaces, allowed paths, mandatory executable checks and dependency ordering in a separately reviewed D05-ARCH document and Codegrinder format-v2 roadmap.

| Candidate review unit | Dominant responsibility | Dependencies and discriminating acceptance |
|---|---|---|
| 1. Trusted node identity and enrolment | Durable node/incarnation-to-principal binding, caller issuance and credential boundary. | D01/D03/D04; authenticated role/identity positives and wrong node, stale incarnation, forged binding, restart and lease uncertainty negatives. |
| 2. Local shard lifecycle and bounded reconciliation | Define node-local assignment/role lifecycle, ownership of work/resources and cancellation/drain contracts. | 1; deterministic assignment revision/restart/late-completion tests with actual state transitions and no false readiness. |
| 3. Exact reader bootstrap and readiness | Recover authoritative descriptor, verify/materialize via core, activate an exact reader and safely retain/drain in-flight readers. | 2; cold-cache actual data, corruption/missing data, changed assignment/generation and bounded concurrent bootstrap tests. |
| 4. Fenced writer activation and handoff | Compose grant allocation, installed authority, committed-base recovery and reconciliation into a node-local writer lifecycle. | 2 and reader/core recovery contract from 3; actual-document handoff, stale incarnation/owner, lease loss, recovery barrier, ambiguous result and no second pointer. |
| 5. Authenticated service wiring and placement feedback | Connect approved internal lifecycle/readiness/activation interfaces to verified service admission and Coordinator reconciliation without introducing public ingestion/query APIs. | 1–4; transport-level role/incarnation/revision binding, no readiness before verified activation, safe activate-before-drain and index lifecycle transitions within approved scope. |
| 6. Cross-component Search Node lifecycle acceptance | Exercise deployed node roles and real services with cold-cache, process loss, failover, handoff, readiness and cleanup under bounded resources. | 1–5; independent data/state oracles, exact-generation pins, actual etcd/RustFS and standard CI. Component defects are repaired in owning PRs, not concealed by integration. |

### Decisions to settle before launching D05

1. Enrolment identity and revocation: who authorizes a binding, its durable representation and lifecycle, how D01 principal authentication and D03 incarnation observations compose, and the exact credential-distribution trust boundary. Do not open caller issuance on unvalidated request fields.
2. Node lifecycle/API contracts: runtime ownership of task cancellation, admission, bootstrap limits and cleanup; precise assignment/manifest/reader and installed-owner/writer state transitions, including Empty/Provisioned/Active behavior and readiness evidence. Decide how existing D03 reporting is extended without interpreting stale observations as truth.
3. Failure semantics and later scope: lease uncertainty, ownership installation vs activation, exact prior-generation pins, ambiguous writer results, resource limits, drain timeouts and recovery barriers; delimit D05 from D06 mutation admission, D07 querying, D13 operations and D14 retention/restore.
4. Qualification: choose deterministic interleaving/fault controls, actual authenticated process/service boundary, independent document/readiness oracles and exact existing/extended runners. Preserve the normal QA/coverage policy and avoid duplicate full campaigns.

Perform roadmap-level complexity assessment against fresh main before implementation. Each resulting PR should own one principal contract and have independently runnable acceptance, explicit stop conditions and no unresolved cross-component design decisions. Split further if that cannot be demonstrated. Do not loosen FP-002, provider qualification or GC/DR gates to make a plan fit.

At D04 closeout, `grind.toml` still selected D04. [PR #171](https://github.com/yduchesne/quervant/pull/171) subsequently introduced the D05 proposal. The [decision record](D05-SEARCH-NODE-ARCHITECTURE.md) and [assessment](D05-ROADMAP-ASSESSMENT.md) supersede the provisional decomposition and open questions above. The repository now selects the [D05 roadmap](D05-SEARCH-NODE-ROADMAP.md). Preserve the D04 roadmap and its original workflow state as the completion record.
