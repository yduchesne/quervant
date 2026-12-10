# D05 roadmap complexity assessment

Retain the original A, C and I boundaries. Split B, D, E, F and G into two units each and H into three. The [revised roadmap](D05-SEARCH-NODE-ROADMAP.md) has 16 ordered, independently reviewed items. All remain pending. D05-A is first. The [architecture](D05-SEARCH-NODE-ARCHITECTURE.md) specifies the decisions whose absence previously prevented planning.

## Basis and method

This is a source review of [Quervant main at 1428ccf](https://github.com/yduchesne/quervant/commit/1428ccf412e9f34aaf912d04c828bd512f64bc1b), the [original d05-v2 inputs](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/docs/distributed/D05-SEARCH-NODE-ROADMAP.md), [planning guide §3H and §36](../DETAILED_PR_PLAN_AUTHORING_GUIDE.md) and [D04 handoff](D04-CLOSEOUT.md). Codegrinder [c9c941d](https://github.com/yduchesne/codegrinder/tree/c9c941d4e2f9ad43e5344dc837159cfa490c8b78) supports parsing and validating the execution roadmap. It has no `grind assess` command. We applied the eight dimensions from the [prospective rubric in PR 28](https://github.com/yduchesne/codegrinder/blob/dbb77ee10ea0f33b78d374c55ebf25230aa556a6/docs/ASSESSMENT_ARCHITECTURE.md) manually. This document is advisory and cannot amend a running workflow.

The original design lacked a binding and revocation protocol, composable budgets, Empty and physical-readiness rules, and the Active evidence and rollout contract. Without those decisions the affected plans would be blocked. The assessment below evaluates the original nine scopes **with this PR's decisions applied**, assuming each required predecessor delivers its named acceptance. No implementation, provider extension or future test is treated as proven.

1. Inventory the existing contracts and the questions that prevented planning.
2. For each scope, distinguish inseparable safety checks from independently testable boundaries. Treat missing required decisions or unavailable qualification as blockers, independent substantial concerns as reasons to split, and high but cohesive risk as a reason to challenge the detailed plan.
3. Reconcile the order, ownership, handoffs and acceptance coverage. Each split has an observable result without enabling unfinished behavior. Recheck dependencies on the actual base during PLAN.

## Source observations

Paths and line numbers identify the reviewed baseline. Later units describe projected contracts.

| Ref | Verified implementation and constraint |
|---|---|
| S1 | [Caller construction](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/publication/caller.rs#L1-L28) is sealed. [D01](D01-RPC-FOUNDATION.md) limits its existing service to two methods. Adding a caller from an untrusted tuple would invalidate the boundary. |
| S2 | [Control limits](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/control/types.rs#L158-L172) bound profiles, reports and pending placements. [Core reader creation](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-core/src/remote/external.rs#L929-L974) allocates a private cache and budget per open. A node must account for overlap. |
| S3 | [Report decoding](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/control/codec.rs#L331-L392) consumes a generation and digest for all three phases. The [scheduler](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/control/scheduler.rs#L318-L545) can mark drain in two branches. Both require qualification. |
| S4 | [Publication and reconciliation](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/control/driver.rs#L3194-L3509) have different admission and mutation semantics. [Core](../../crates/quervant-core/src/remote/external.rs) exposes explicit-base open, preparation and confirmation. |
| S5 | [NodeAgent tick](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/control/driver.rs#L3665-L3698) can register again without a session. Reconnection must not silently transfer an enrolled principal. |
| S6 | [Lifecycle tags](https://github.com/yduchesne/quervant/blob/1428ccf412e9f34aaf912d04c828bd512f64bc1b/crates/quervant-distributed/src/catalog/types.rs#L612-L665), [receipt validation](../../crates/quervant-distributed/src/catalog/codec.rs), [desired guards](../../crates/quervant-distributed/src/control/store.rs) and [96-compare ceiling](../../crates/quervant-distributed/src/control/backend.rs) constrain Active. Two individual guards for each of 128 shards would already exceed the ceiling. |
| S7 | [Authenticated etcd](../../tests/etcd/run.sh), [combined runner](../../tests/distributed/run-publication.sh) and [CI router](../../tests/qa/classify.py) exist. D04 runs control and writer objects in tests. D05 must exercise separate processes and protect real-service coverage for changes under shared RPC paths. |

## Original scopes

Levels are 1 bounded, 2 substantial and 3 high. No summed score or size cutoff applies. The columns cover architectural concerns, contract changes, state, trust, external dependencies, implementation uncertainty, qualification and regression exposure. A challenge keeps the cohesive scope and calls for explicit counterexamples in planning and independent review.

| D05 | Concerns | Contracts | State | Trust | External | Uncertainty | Qualification | Regression | Disposition and reason |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| A | 2 | 2 | 2 | 3 | 2 | 2 | 2 | 2 | CHALLENGE. Binding, denial and sealed issuance share one identity invariant. Test negative RBAC and epoch races together (S1, S5). |
| B | 3 | 3 | 2 | 1 | 1 | 2 | 2 | 2 | DECOMPOSE. Static share arithmetic can be proven without asynchronous ownership or a store (S2). |
| C | 2 | 2 | 3 | 2 | 2 | 2 | 2 | 2 | CHALLENGE. One exact-generation owner must survive the entire open, pin and drain sequence. Splitting at ready would leave the release invariant untested (S2). |
| D | 3 | 3 | 3 | 2 | 2 | 2 | 3 | 3 | DECOMPOSE. Canonical report bytes and actual eligibility to retire are different contracts (S3). |
| E | 3 | 3 | 2 | 3 | 2 | 2 | 3 | 3 | DECOMPOSE. Authorization and dispatch are observable before wire negotiation and disconnection races (S1, S4). |
| F | 3 | 3 | 3 | 3 | 2 | 2 | 3 | 3 | DECOMPOSE. An eligible private handle can be tested before introducing a mutating handoff (S4). |
| G | 3 | 3 | 3 | 3 | 2 | 2 | 3 | 3 | DECOMPOSE. Probe identity and transport precede real host supervision and crash recovery (S1, S5, S7). |
| H | 3 | 3 | 3 | 3 | 2 | 2 | 3 | 3 | DECOMPOSE. Consumers, evidence acquisition and one durable transaction each have distinct failure oracles (S3, S6). |
| I | 1 | 1 | 3 | 2 | 2 | 2 | 3 | 3 | CHALLENGE. One test-only process composition exercises the inherited contracts. Keep all component work upstream (S7). |

## Revised scope and independent test boundaries

Every later row is conditional on its named roadmap predecessors. The right column gives a positive result and a counterexample to exercise before merge. Treat high-risk integration rows as challenges even after the split. An absent required API, missing real runner that cannot be added within scope, or unqualified safety assumption blocks the affected plan.

| Item | Safe intermediate result | Discriminating verification |
|---|---|---|
| A | Fenced enrolment and revocation. No published RPC. | Exact replay writes nothing. A different principal or stale incarnation cannot acquire the tuple. |
| B | Pure eligibility and budget calculation. | Independently recompute totals. Lost membership cannot donate a share. |
| B2 | Owned finite work on the B policy, without a physical writer. | Hold tasks at capacity and cancel. Late completion cannot double-release. |
| C | Verified local reader and Empty capability. | Check real documents and 100 stable reconciliations. Pinned generations never change identity. |
| D | Extended observations without authority. | Old bytes round trip. A malformed Empty or stale Released cannot promote a handle. |
| D2 | Guarded placement using actual local probe implementations. | Both retirement paths need a physical replacement. Matching reports alone fail. |
| E | Application methods over D04 fixture grants. No listener. | An eligible caller publishes. Another identity cannot inspect that intent. |
| E2 | Authenticated wire interface in test hosts. | A real successful dispatch and a revoked call on the same channel have different physical effects. |
| F | Private installed writer without a mutation API. | Open exact state. A newer grant or closed gate during hydration invalidates completion. |
| F2 | Private publication and takeover through E2. | Verify the winning documents after a lost acknowledgment. Reconciliation issues no second CAS. |
| G | Read-only slot probe over mTLS. | Coordinator obtains actual slot identity. Reject stale replies and other roles. |
| G2 | Supervised hosts for Provisioned indexes. | Recover in separate processes with fresh identity. Refuse an unresolved root or residual capacity. |
| H | Active-aware consumers. Only test fixtures seed Active. | Exercise D04 on both lifecycle values. Reject unknown tags and illegal receipt pairs. |
| H2 | Single-use activation evidence without a writer for the lifecycle tag. | Observe the complete eligible set. A missing final shard prevents admission. |
| H3 | Guarded transition and replay. | Establish one durable effect. Force a real last-shard range conflict and a lost reply. |
| I | Integrated process tests only. | Inspect durable bytes and local documents under restart, overlap, ambiguity and pressure. |

## Acceptance transfer and execution

Original positions are one-based within each item's Acceptance section. Each cell is the destination of the original bullet verbatim, using `item.position`. Additional assertions qualify the earlier interfaces independently. Every part inherits its parent's complete ordered Checks. The common Allowed Paths below cover every previously permitted path. A single runtime item cannot relax inherited tests or implement a successor.

| Original | 1 | 2 | 3 | 4 | 5 | Checks per part |
|---|---|---|---|---|---|---:|
| A | A.1 | A.2 | A.3 | A.4 | A.5 | 7 |
| B | B2.1 | B2.2 | B2.3 | B2.4 | B2.5 | 5 |
| C | C.1 | C.2 | C.3 | C.4 | C.5 | 7 |
| D | D.1 | D2.1 | D.2 | D2.2 | D2.3 | 8 |
| E | E.1 | E.2 | E2.1 | E2.2 | E2.3 | 7 |
| F | F.1 | F2.1 | F2.2 | F2.3 | F2.4 | 7 |
| G | G2.1 | G2.2 | G2.3 | G2.4 | G2.5 | 7 |
| H | H3.1 | H3.2 | H.1 | H3.3 | H3.4 | 8 |
| I | I.1 | I.2 | I.3 | I.4 | I.5 | 8 |

All original IDs retain their relative order. Each new part follows and depends on the previous one. Outside dependencies on a divided item now point to its final part. There is no change to the base branch, timeout, auto merge mode, required `rust` check, fixture policy or coverage floor. Repeating mandatory commands per independently merged change increases the number of checks across the series. The extra runs buy separate review and rollback boundaries. No D05 item was marked complete or launched by this review.

## File access across the series

All 16 items use the same directory patterns for the workspace crates, tests, benchmark harnesses and fixtures, automation scripts, GitHub workflows and local actions. They also allow the workspace manifests, build configuration, root setup and cleanup scripts, testing and QA guides and numbered distributed specifications. This covers unit tests inside source modules, shared helpers and new files as the implementation evolves. Codegrinder checks changed paths against each item's list.

Narrow a directory only when the approved contract explicitly excludes it. For example, a requirement to leave Core untouched would warrant listing the other crate roots individually. No D05 contract excludes the entire Core tree. Keeping Core standalone constrains its dependencies. D05-I explicitly limits changes to integration tests, fixtures, test registration and runners, which can live alongside production code.

The goal and acceptance criteria still govern each change. Preserve the pinned toolchain, historical results, QA thresholds and required CI checks. The roadmap, D05 decision record, planning instructions and Codegrinder configuration remain under maintainer control.
