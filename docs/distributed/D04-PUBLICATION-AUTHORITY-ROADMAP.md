# D04 — Publication Authority implementation roadmap

**Status:** twelve-PR decomposition agreed (including D04-P1/P2 and D04-G1/G2); detailed architecture being settled in D04-ARCH. All implementation sub-PRs are PLANNED. This is a work-package roadmap, not an executable coding-agent plan or a claim of runtime readiness.

## Objective

Deliver D04's FP-002 fenced publication and writer grants through small, independently reviewable changes. The [D04 architecture working document](D04-PUBLICATION-AUTHORITY.md) owns detailed decisions and their reconciliation with the approved [safety protocols](06-SAFETY-PROTOCOLS.md). The [Distributed roadmap](ROADMAP.md) owns overall release scope.

D03 and PRE-D04-TEST are merged. D04-ARCH is the prerequisite documentation-only PR. Each implementation PR is planned from fresh main, receives a self-contained detailed plan and is reviewed and merged before proceeding to its dependent PR. The sequence below is the approved decomposition, including provisioning and publication-metadata subdivisions; further subdivision is preferable to overloading a coding-agent session.

```text
D04-ARCH
  -> D04-A -> D04-B -> D04-C -> D04-P1 -> D04-P2
  -> D04-D -> D04-E -> D04-F -> D04-G1 -> D04-G2 -> D04-H -> D04-I
  -> D05
```

The sequence is an operational delivery order, even when some components have fewer functional dependencies. No incomplete intermediate implementation may advertise or enable unsafe distributed writes.

## Implementation PRs

| ID | Dominant responsibility | Principal dependencies | Acceptance boundary |
|---|---|---|---|
| D04-A | ObjectStore conditional-update contract | D04-ARCH, existing ObjectStore | Implement the approved ConditionalObjectStore API (read_versioned, strict create_if_absent, compare_and_swap), distinct default-off conditional_versioned_update capability, opaque tokens and explicit Conflict/Rejected/OutcomeUnknown errors. Rust conformance and real RustFS demonstrate stale-token rejection, concurrency, read-after-write, revision-bearing distinct-value updates and ambiguity. STOP if required provider semantics cannot be established. Preserve the existing ObjectStore contract and core behavior. |
| D04-B | Storage credential isolation | D04-A | Enforce distinct Administrator, Authority, Writer and Reader principals and separated storage prefixes, including Authority-only immutable intent/history metadata; direct node uploads require provider-enforced atomic create-only access. Actual RustFS positive and raw-API negative tests verify pointer exclusivity, immutable-data protection and absence of mutation bypasses. STOP if the pinned provider cannot enforce the policy; no unapproved staging service or client-only substitute. |
| D04-C | Publication pointer and state machine | D04-A/B; approved pointer design | Implement the approved QPUB v1 PublicationPointer at authority/CURRENT, canonical logical shard keys, distinct typed identities, bounded codec and pure InstallOwner/PublishGeneration/BeginRecovery/FinishRecovery transitions; Rust tests cover legal/illegal transitions, identity, checked monotonic u64 pointer revision (no reset, wrap or rewrite for no-ops), corruption and preservation of committed generation. No live grant allocation or operational publication. |
| D04-P1 | Catalog provisioning lifecycle | D02/03, D04-C | Introduce Provisioning/Provisioned, irreversible schema/delete safety boundary, durable bounded progress, typed leader-fenced metadata operations and D03 placement compatibility. Deterministic and real etcd tests. No ObjectStore writes. |
| D04-P2 | Durable shard authority initialization | D04-A–C, D04-P1 | Strict authorized pointer creation, monotonic per-index shard progress, all-pointer confirmation before Provisioned, crash/ambiguity/failover reconciliation; real etcd and RustFS. Missing confirmed authority fails closed; no grants or data publication. |
| D04-D | Durable writer grant allocation | D03, D04-C, D04-P1/P2 | Extend Coordinator with one durable per-shard allocation record, assignment/schema/routing binding, deterministic shard-scoped GrantId and non-reused checked owner epochs. Reuse D03 pinned reads and fenced transactions; deterministic and real etcd tests cover concurrency, replay, stale leaders, replacement, ambiguity, failover and inconsistent allocation state. No pointer mutation. |
| D04-E | Ownership installation | D04-A–D, D04-P1/P2 | Coordinator-only typed installation; fresh pinned admission of exact latest grant, legal owner transition, one CAS per invocation and read-only reconciliation. Deterministic and real etcd/RustFS tests cover competing installs, supersession, leadership loss, fresh-token stale grants, idempotency and ambiguity; preserve complete committed descriptor. No writer activation. |
| D04-F | Core publication preparation | D04-C/E contracts; existing core remote path | Distinct core-neutral ExternalPublicationWriter, explicit base/candidate descriptors, one pending candidate and cancellation-safe preparation/confirmation; shared immutable upload, independent verification and explicit-generation materialization. Use generation-plus-digest external manifest addressing, preserve standalone behavior/local layout, no cluster dependencies or external remote CURRENT writes. |
| D04-G1 | Durable publication metadata | D04-A–C, D04-F | Canonical immutable intent/history records and Authority-only create/confirm helpers; preserve-before-advance primitive and exact read-only historical reconciliation. No CURRENT advancement. |
| D04-G2 | Fenced generation publication | D04-E/F, D04-G1 | Authenticated node/incarnation contract, exact grant/owner/recovery/revision/base admission, independent dependency verification, retain-all intent protection, prior history preservation and one exact-token CAS per invocation. Real etcd/RustFS and deterministic races, ambiguity and historical confirmation. No public writer enablement before D04-H/I and D05. |
| D04-H | Recovery-generation barriers | D04-G2 | Privileged durable per-shard recovery admission, exact source/target and operation binding, BeginRecovery CAS, post-barrier verification, authorized empty allocation-domain reset, FinishRecovery CAS and fenced admission reopening. Deterministic and real etcd/RustFS interruption, stale-grant and controller-failover tests. Ordinary admission checks the recovery gate. Full DR workflow stays in D14. |
| D04-I | Integrated FP-002 scenarios | D04-A–H | Real etcd + RustFS composition of grant allocation, ownership installation, immutable preparation, publication, Coordinator failover, stale-writer rejection and recovery barriers. Confirm no bypass or false durable acknowledgment. All required component suites already pass; not a catch-all implementation PR. |

No D04 sub-PR is an authorization to invent the design decisions identified in D04-ARCH. Precise API, format, scope and test-suite names will be set in its own approved plan after inspecting current main. Provider qualification is executable testing performed by the owning implementation PR, not a document-based assertion.

## Workload and planning rules

1. Keep one dominant responsibility per PR. Aim for about three to five coherent implementation stages and one principal coding-agent session. These are sizing heuristics, not acceptance limits.
2. Author architecture decisions and exact contracts before handoff. If the plan still combines independently reviewable changes or is too large to retain in context, split the PR before implementation rather than accumulate fixup phases.
3. Each PR introduces its own substantive tests alongside its code, including adverse cases and real-service tests for the boundary it owns. Use the PRE-D04-TEST Rust suites, reusable fixtures and thin Bash runners. Do not defer component correctness to D04-I.
4. Use [the detailed authoring guide](../DETAILED_PR_PLAN_AUTHORING_GUIDE.md): explicit scope, dependencies, design constraints, actionable exceptions, commands and continuation authorization. Do not carry historical fixup documents forward as agent instructions.
5. Review source and ordinary test/CI results; retain standard coverage and static-analysis gates. No acceptance manifest, qualification ledger, custom PASS markers, evidence-only commits, receipt collectors or qualification hashes. Fix a narrowly scoped defect and rerun affected tests; do not repeatedly rerun broad suites while implementation is unfinished.
6. Complete the current PR, review and merge it, then plan the next against the resulting main. Stop on an unresolved safety invariant or actual provider limitation, not a routine checkpoint. Decisions outside an approved implementation plan return to the maintainer.

## Boundaries and completion

D04 owns the durable catalog provisioning boundary, shard authority initialization, installed writer authority, safe publication and the recovery-generation primitives required for FP-002. D05 owns actual shard lifecycle, cold bootstrap, verified reader readiness and writer activation; D06 owns distributed ingestion; D13 owns operational service orchestration; D14 owns full recovery, retention pins/claims and destructive-GC safety. Do not introduce a second publication mechanism for later graph/ontology work; coordinate shared core/manifest changes through the [integration roadmap](../INTEGRATION_ROADMAP.md).

D04 is complete only after all twelve implementation PRs (D04-A–F, D04-P1/P2, D04-G1/G2, D04-H/I) have been individually accepted and merged, the integrated authority boundary is safe under the approved contracts and supported provider behavior, and applicable tests and CI pass. A passing standalone CAS test, a documentation approval or a successful unit suite alone does not establish distributed writer safety. If a required provider property remains unproven, keep the dependent operation disabled and obtain an architectural decision.
