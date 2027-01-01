# Detailed PR Plan Authoring Guide

> **Quervant-specific precedence:** [ARCHITECTURE.md](ARCHITECTURE.md), [ROADMAP.md](ROADMAP.md), [BENCHMARKING.md](BENCHMARKING.md), and [../AGENTS.md](../AGENTS.md) define the authoritative design and gates. Use the current repository's actual Rust crate names and commands, not illustrative examples. For v0.1, support local-only and RustFS-backed indexes, one logical writer and concurrent readers; keep distributed services and vectors out of scope. Compare Quervant local-only with Lucene and Tantivy under correctness-gated workloads, and benchmark RustFS caching separately.

See [TESTING.md](TESTING.md) for required mocking/faking, coverage and real-boundary testing. [QA_EXECUTION_POLICY.md](QA_EXECUTION_POLICY.md) governs new-work gate assignment after PRE-D01-QA merges; do not copy historical broad local matrices into new plans.

## Codegrinder execution contract

When a PR is planned or implemented under Codegrinder, its structured planning/review response, read-only planning/review boundaries, approved roadmap scope, allowed paths and orchestrator ownership are binding. The target project's architectural and QA requirements remain authoritative; the orchestrator does not waive a test, safety requirement or review.

- Return the required structured plan using the exact top-level sections Scope, Steps, Tests, Decision Matrix and Stop Conditions; organize this guide's additional required material within those sections. Do not write a plan file directly or modify the checkout in a planning/review step.
- Inspect the approved roadmap and referenced architecture on the actual base. Resolve design choices before authorizing the coding agent; block on a genuine unresolved architecture decision or scope conflict. The roadmap/status, approved architectural decisions and workflow configuration are maintainer-owned unless explicitly authorized; do not alter them to expand an agent's scope or pass a check.
- CODE and CODE_FIXUP must run and pass every mandatory local roadmap Check on the final candidate before normal handoff. Specify prerequisites, focused tests and the same-invocation repair loop for ordinary build, lint, test and coverage failures. Codegrinder independently reruns all roadmap Checks in VERIFY and owns workflow state, commits, pushes, publication, hosted CI coordination, review and merge. Preserve both executions. Avoid additional equivalent campaigns on unchanged inputs.
- Apply the [high-performance engineering guide](HIGH_PERFORMANCE_ENGINEERING_GUIDE.md) and section 3H below to initial and corrective plans, coding and independent review. Carry the applicable requirements into the plan itself.
- Use ordinary executable test results, standard CI and substantive code review under the executable-testing rule below. Do not create qualification manifests, ledgers, test hashes, separate receipts, evidence-only commits or custom log validators. Ordinary product integrity metadata and Codegrinder's workflow persistence are distinct.

This section governs the interpretation of later generic checkpoint, commit, handoff and completion instructions in Codegrinder mode; retain those instructions for separately authorized manual workflows.

## Purpose

This document defines the recommended structure, level of specificity, and authoring process for a **Detailed PR Execution Plan**.

It is intended for implementation PRs that will be executed by a coding agent, especially a lower-reasoning agent that performs well when given:

- a narrow architectural objective;
- an accurate description of the current codebase;
- explicit reuse requirements;
- concrete implementation sequencing;
- precise invariants;
- deterministic tests;
- clear acceptance criteria;
- explicit non-goals and STOP conditions.

This guide is adapted for Quervant's Rust search engine, durable local and remote storage, and correctness-gated benchmarking.

A detailed PR plan is **not** a roadmap entry, design brainstorm, or general feature specification. It is an executable implementation contract.

---

# 1. Core principle

A good detailed PR plan should make the coding problem substantially more deterministic before implementation begins.

The coding agent should not need to make major architectural decisions while implementing the PR.

The plan should answer:

```text
Why does this PR exist?
What exactly is wrong or missing on current main?
What architecture already exists?
What must be reused?
What is the desired final behavior?
What files/components are likely involved?
What order should implementation follow?
What invariants must remain true?
How will each behavior be tested?
What is explicitly outside scope?
When must the coding agent STOP instead of improvising?
How will a reviewer determine that the PR is complete?
```

The desired effect is:

```text
architecture/reasoning
        happens primarily during planning

implementation
        becomes constrained execution

review
        verifies conformance to explicit invariants
```

---

# 2. Prerequisite: inspect current `main`

Never write a detailed PR plan solely from:

- `PR_PLAN.md`;
- an earlier architectural discussion;
- a previous PR plan;
- memory of the repository;
- assumptions about what preceding PRs implemented.

Before producing the plan, inspect fresh `main`.

For Quervant repository work, verify at minimum:

```text
Rust workspace and crate boundaries
public traits and APIs
segment codecs and format versions
Directory, SegmentStore, SegmentCache and ObjectStore
manifest publication and recovery
analyzers, postings and query execution
configuration, features and telemetry boundaries
unit/integration/fault-injection tests
benchmark harnesses and documentation
preceding PR implementation
```

Also search for existing implementations of concepts the roadmap says should be added.

Read `rust-toolchain.toml` and the current [Rust toolchain policy](RUST_TOOLCHAIN.md) as part of that inspection. A plan must name the exact supported compiler pin and the compiler actually used for its evidence; it must never prescribe an older, additional or floating release as a compatibility dimension. Historical plans and reports record the compiler that ran them and are not present-day build instructions.

Example:

```text
Roadmap says:
    "add cache abstraction"

Current main already has:
    SegmentCache

Detailed plan must say:
    reuse SegmentCache

It must NOT introduce:
    AnotherSegmentCache
    RemoteCacheManager
    or another duplicate abstraction
```

A detailed plan is based on the **delta from current main**, not merely on the roadmap description.

---

# 3. Reconcile roadmap scope with current implementation

After inspecting `main`, determine whether the roadmap PR is still correctly scoped.

There are three possible outcomes.

## Outcome A — Scope remains appropriate

Proceed with one detailed PR plan.

## Outcome B — Much of the roadmap work already exists

Narrow the detailed plan to the missing work.

Do not reimplement existing architecture merely to match old roadmap wording.

## Outcome C — The roadmap PR contains multiple independent architectural concerns

Split the PR before writing the detailed plan.

A useful heuristic is:

> A coding-agent PR should normally have one dominant architectural problem.

For example:

```text
Bad monolithic scope:

segment format
+ remote storage
+ distributed placement
+ lexical query execution
+ benchmark framework

Prefer:

PR A — storage contracts
PR B — segment and commit lifecycle
PR C — lexical search
PR D — correctness and benchmark hardening

This pattern reduces implementation ambiguity and makes regressions easier to isolate.

---

# 3A. Replanning an in-progress PR

A detailed plan may be written after implementation has already started. In that case, do not treat the roadmap or original plan as if no work exists.

Inspect the implementation branch as well as fresh `main`, then classify each originally planned capability:

| Classification | Meaning | Plan treatment |
|---|---|---|
| DONE + VERIFIED | implementation exists and required evidence has passed | preserve it; do not reimplement; include regression coverage |
| DONE, NOT VERIFIED | implementation exists but required acceptance evidence is missing | verify it before completion |
| PARTIAL | only part of the required behavior exists | describe the exact remaining delta |
| NOT STARTED | required behavior does not exist | provide normal implementation steps |
| BLOCKED | progress requires a decision, dependency, or unavailable environment | apply the plan's STOP rules |

For an in-progress PR, the plan must explicitly distinguish:

```text
what is already implemented
what has actually been verified
what remains to implement
what remains only to verify
what prior evidence is reusable
what evidence must still be produced
```

Do not instruct the coding agent to rewrite working code merely because the original plan described its creation. Do not treat a status report as proof by itself; reconcile its claims with the branch and available test evidence.

---

# 3B. Execution evidence and completion discipline

**Executable testing rule:** All behavioral acceptance belongs in ordinary test code (Rust preferred). Plans describe behaviors and applicable suites; the test runner's successful execution in the required topology is sufficient. Do not require a separate case manifest, manual test inventory, qualification ledger, per-case PASS marker, log validator, command receipt, log/source hash certification, synthetic merge fixture, evidence-only commit or secondary acceptance collector. A plan may describe expected behaviors, but it must not require a duplicate case-tracking artifact. Existing historical evidence is archival. Ordinary CI routing, pinned dependency verification, product integrity, coverage and static analysis are unaffected. This rule supersedes older qualification-document requirements.

For every mandatory quality or acceptance gate, distinguish three different facts:

```text
test/code exists
    !=
test was executed
    !=
test passed in the required environment/topology
```

A gate is complete only when the required command has actually executed successfully in the required environment. Compilation, code inspection, a related test, a previous run against different code, or reasoning that a test "should pass" is not acceptance evidence.

Plans should classify test evidence where relevant:

```text
baseline evidence
    proves the starting branch/environment was healthy

regression evidence
    proves previously delivered behavior remains healthy

feature acceptance evidence
    proves the new capability itself works
```

**Regression evidence must not substitute for feature acceptance evidence.**

If a repository defines an authoritative test harness, name it and require it for acceptance. Distinguish what is tested from how the required topology is established. For example, if a RustFS integration harness owns the storage topology, a unit test against a fake adapter is not equivalent acceptance evidence.

Include exact commands when command form, environment variables, browser/project selection, worker count, retry count, cycle count, or harness setup materially changes what is exercised. Otherwise, naming the repository-prescribed gate is sufficient.

For integration/stability work, state the authoritative harness, actual storage and search path, deterministic substitutions, exact RustFS/local filesystem topology, concurrency, retry settings, and repeat counts. A unit test with a fake ObjectStore is not equivalent to an integration test against RustFS. A benchmark is not a correctness test.

---

# 3C. Required failure classification

When a mandatory gate fails, the plan should require the coding agent to classify the failure as one of:

1. introduced regression;
2. feature implementation defect;
3. deterministic pre-existing failure;
4. nondeterministic/flaky failure;
5. environment/harness failure.

A failure may be called pre-existing only after reproducing it on the relevant baseline/base commit or otherwise producing equivalent evidence. A failure may be called flaky only after evidence demonstrates nondeterminism. "Unrelated" is not a sufficient classification by itself.

The final implementation report must state unresolved failures explicitly. Do not hide them behind reruns, retries, or a green subset.

---

# 3D. Status is derived from acceptance

Keep these states separate:

```text
implementation status
test/evidence status
PR completion status
roadmap/documentation status
```

A feature can be implemented but unverified. A test can exist but be unexecuted. A PR is complete only when its mandatory acceptance gates pass.

Roadmap `[DONE]`, completion markers, release notes, or equivalent status documentation must be updated **after** the required acceptance gates pass. A documentation status marker is a consequence of completion; it is never evidence of completion.

---

# 3E. Correctness-first planning and adversarial verification

PR 4's analyzer/pattern reviews exposed a general planning failure mode: an implementation can pass extensive tests and coverage gates while violating an untested semantic invariant. Apply the following requirements to **all substantive PR plans**, not just text analysis. Scale the depth to the actual risks: a documentation-only change needs a concise rationale, not a fabricated fault-injection matrix.

## Required correctness contract

Before prescribing implementation steps, specify:

1. **Observable invariants:** state what must always hold, including positive and negative properties. Express each as a falsifiable statement with a named acceptance check. Distinguish invariants inherited from existing contracts from new PR-specific ones.
2. **State and boundary analysis:** enumerate relevant initial, intermediate, terminal, empty, minimum, maximum, overflow, invalid, repeated, and interrupted states. For stateful systems, identify transitions and visibility/atomicity boundaries.
3. **Failure-mode matrix:** for each applicable failure (invalid input, corruption, partial I/O, timeout, cancellation, concurrency, retry, resource exhaustion), specify expected result, error type, cleanup/rollback, and whether the state remains usable. Mark inapplicable categories explicitly rather than inventing scenarios.
4. **Cross-component impact matrix:** list every public API, producer, consumer, codec, storage path, and query path sharing the invariant; specify which must change, which must remain unchanged, and the regression tests for each. A correction in one entry point does not establish correctness in sibling paths.
5. **Oracle and adversarial strategy:** explain how tests distinguish correct behavior from a plausible incorrect implementation. Prefer independent reference implementations, differential tests, metamorphic properties, round-trip properties, or model-based tests **when a trustworthy oracle is feasible**. Do not use a second copy of the production algorithm as an allegedly independent oracle.
6. **Residual risks:** record properties not proven by the planned tests, why, their severity, and the explicit disposition (accepted, deferred with owner/PR, or STOP). Do not silently call a coverage percentage proof of semantic correctness.

For each invariant, require at least one positive acceptance case and, where meaningful, a counterexample or negative case. Trace invariant IDs to implementation steps, test IDs, and final evidence. Test count and line coverage supplement this traceability; they do not replace it.

## Derive tests systematically

Construct adversarial cases **before implementation** using the relevant dimensions, not an arbitrary list of happy paths:

- empty, singleton, multiple, and degenerate inputs; exact-at-limit and one-over-limit;
- nesting, composition, negation, optional/nullable behavior, and operator ordering **where the domain has those concepts**;
- serialization round trips, canonicalization, deterministic ordering, and malformed/truncated data;
- cancellation and resource limits on fast paths, no-op paths, error paths, and all sibling APIs;
- concurrency, retries, crash points, stale state, and recovery **where state or I/O is involved**.

Use property-based, differential, fuzz, model-based, or fault-injection testing when risk warrants it and the repository has a suitable harness. Specify the oracle, generation bounds, seed/reproduction mechanism, and failure minimization where applicable. If such testing is not useful or feasible, explain briefly; do not add dependencies or infrastructure solely to satisfy a checkbox.

## Pre-implementation correctness gate

Before modifying production code, the coding agent must:

1. map each invariant to the planned acceptance tests and affected paths;
2. challenge the plan with concrete counterexamples and missing failure transitions;
3. identify ambiguity or contradictions that affect correctness;
4. **Apply the plan's preauthorized decision matrix**: AUTO-RESOLVE only under a precise preapproved rule; DEFER AND CONTINUE for safe independent work while recording the open decision; HARD STOP for affected work that cannot safely proceed. Do not silently invent a semantic or architectural choice. If a required matrix is missing, request a corrected plan.

The agent may identify missing cases, but may not redefine approved contracts or expand PR scope without authorization. Record the completed gate in the PR artifact report.

## Separate implementation and correctness acceptance

**Implementation gate:** required functionality exists, compiles, and passes prescribed checks.

**Correctness gate:** invariant-to-test traceability is complete; adversarial, negative, boundary, and applicable cross-component/failure-path checks have executed successfully in their required topology; residual risks are disclosed.

Both gates must pass before reporting a PR ready for acceptance. A green suite, high line coverage, or an agent's self-review alone does not establish semantic completeness. Require a final adversarial self-review naming plausible ways the implementation could still violate each high-risk invariant, with evidence or explicit residual-risk disposition.

---

# 3F. Continuous execution authorization and non-blocking checkpoints

Every detailed execution plan **MUST** include an explicit, plan-independent continuous-execution rule. Once the plan is approved and the coding agent is authorized to execute it, that authorization covers **all prescribed stages and routine checkpoints**, unless the user or the plan expressly defines a narrower authorization boundary requiring a human decision. A successful baseline preflight, completion of a stage, an AUTO-RESOLVE exception, or a passing test gate **does not** require renewed permission to continue. An ordinary checkpoint must never be designated as an implicit approval boundary.

The plan **MUST** instruct the agent:

> **Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. A checkpoint is a persistence boundary, not an execution boundary: after recording its evidence, immediately execute the next authorized unfinished task in the same execution session. An unfinished mandatory task is not a blocker. A false terminal-readiness predicate prohibits the dependent terminal gate, not continued implementation. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not issue a terminal response or handoff merely because a checkpoint has been reached.

## Mandatory execution behavior

1. **Classify before pausing.** Map each actual obstacle to the plan's exception-handling matrix using its exact rule, trigger and evidence. If the next prescribed task is authorized and unblocked, the mandatory decision is CONTINUE. A generic uncertainty, incomplete inventory, or desire to report progress is not a stopping condition.
2. **AUTO-RESOLVE means act and continue.** Apply an approved rule within its stated preconditions, record the outcome, and execute the next unblocked step.
3. **DEFER AND CONTINUE means continue.** Mark the dependent decision or gate as blocked, preserve its evidence, and perform all independent authorized work without silently choosing an architecture.
4. **HARD STOP is scoped.** Stop the affected work immediately. Stop the entire plan only when the blocker cannot be safely isolated or the plan expressly requires a global halt.
5. **External blockers do not automatically block local work.** Missing credentials, unavailable external services, CI access, or human-run qualification environments must be documented accurately; they do not justify abandoning unrelated implementation, tests, evidence or documentation. Never claim an unverified gate passed.
6. **Human approval remains mandatory where prescribed.** The continuous-execution rule does not authorize a new architecture, scope expansion, destructive action, merging, release, approval of residual risk, or bypassing acceptance gates. Explicit approval requirements in the plan remain binding.
7. **Progress reporting does not terminate execution.** Record completed work, immutable source revisions where applicable, test evidence, blocked gates, and the precise next action. Routine reports and checkpoint commits are intermediate records, not final responses or handoffs. Ask a question only when an unresolved decision is actually necessary for dependent work; continue independent authorized work.

## Mandatory checkpoint continuation semantics

Every generated plan **MUST** include the following checkpoint and termination rules in executable terms, adapted to its actual task IDs, dependencies, gate schedule and authorized commit/push boundaries. Referencing this section alone is insufficient.

- A **checkpoint** is an ordinary progress boundary. Commit completed code if authorized; continue with the next unfinished task. No separate checkpoint ledger or evidence commit is required.
- A **blocker** is an evidenced condition that prevents a specific authorized task from proceeding under the approved design and decision matrix. Missing implementation, missing assertions, unexecuted required tests, a failed readiness predicate, or the need to do more prescribed work are not blockers by themselves. A failed test requires classification and the prescribed corrective action or diagnosis; it is not evidence of an inability to finish merely because it failed.
- **Default action: CONTINUE.** Select and begin the next unblocked authorized task without ending the current execution turn. If a stage is incomplete, complete its remaining cases before advancing where required by dependencies. If terminal readiness is false, return to the exact missing implementation, focused verification or prerequisite; do not freeze or launch the terminal gate.
- A **terminal response or handoff** is permitted only under the termination admission rules below. Intermediate status reports may be emitted through a nonterminal reporting mechanism. Do not substitute a final response for an intermediate update.

### Mandatory continuation decision

| Observable state | Required action |
|---|---|
| Routine checkpoint, successful gate, or completed batch; authorized unfinished work remains | CONTINUE immediately with the next unblocked task in the approved order. No reconfirmation or final response. |
| Terminal readiness false because prescribed work or evidence is missing | CONTINUE that work or targeted diagnosis; keep the terminal gate blocked until its readiness predicate is true. |
| Applicable AUTO-RESOLVE exception | Apply the exact authorized remedy, verify it, and CONTINUE. |
| Applicable DEFER AND CONTINUE or scoped HARD STOP | Record the exact affected task, rule, evidence and decision owner. Do not perform the blocked work; CONTINUE every independent safe authorized task. |
| All authorized implementation and focused verification complete; terminal gates admitted but unfinished | Execute the prescribed remaining terminal gates and evidence steps. Do not report completion early. |
| All authorized work and applicable acceptance/evidence requirements complete | Issue the appropriate final handoff; do not take separately controlled actions such as merge or release. |

### Termination admission and interrupted execution

Before issuing a final response while any required task is unfinished, the agent **MUST** account for every remaining authorized task and establish one of the following conditions:

1. An applicable global HARD STOP, or an evidenced scoped blocker, essential external dependency, or expressly required human decision prevents all remaining safe authorized work. Name the exact matrix rule, observation, affected tasks/gates and required resolution.
2. The user has explicitly stopped execution or the expressly approved authorization boundary has been reached. Do not infer such a boundary from a routine phase, checkpoint, or commit. An explicitly prescribed hosted-pending handoff is allowed only when its prerequisites are satisfied and no independent authorized work remains.
3. An actual externally imposed execution limit or interruption prevents further work (for example, a runtime-enforced tool/session limit or explicit cancellation). If still able to act, preserve the latest safe checkpoint and exact next unfinished task, record the observed limit or interruption to the extent known, and use the incomplete/interrupted disposition. Do not fabricate a limit or evidence; abrupt host termination may prevent reporting.

Voluntary termination based on task size, anticipated context exhaustion, elapsed time alone, a desire to report progress, or completion of a local checkpoint is prohibited. An actual enforced limit is not permission to weaken gates, push an incomplete candidate contrary to the plan, or mark unfinished work complete. If context compaction or another supported continuation mechanism is available, preserve the current code and resume the next task within the authorized execution session.

**Pre-final-response check:** if a safe authorized unfinished task exists and none of the applicable termination conditions prevents it, do not send a terminal response. Execute that task instead. When genuinely interrupted, distinguish unfinished work from blocked work, preserve recoverable state, and identify the exact first unfinished task and next action. A resume request continues the existing authorization and plan; it is not a new design phase.

The plan author must make this authorization explicit in the opening execution contract and reflect it in the decision matrix, the implementation sequence, each routine checkpoint, the terminal disposition rules, and the final coding-agent instructions. Do not hardcode stage identifiers or a fixed number of stages into this generic rule: execution stages are **defined by the individual plan**.

Continuous execution does not mean repeatedly running comprehensive acceptance gates before implementation is complete; authors must schedule terminal gates under Section 3G.

---

# 3G. Cost-aware verification scheduling and terminal-gate readiness

**This section governs authors of detailed PR execution plans; it is not a set of instructions for the coding agent to discover or interpret.** The plan author MUST translate the requirements below into explicit, task-specific stages, gate definitions, commands, readiness checks, exception decisions and evidence instructions **inside the generated execution plan**. A citation to this guide alone does not supply executable instructions.

Required verification is not optional, but **when it runs matters**. Repeatedly executing a costly final acceptance matrix while known implementation, fixtures or mandatory test oracles are unfinished wastes resources and produces evidence that will be invalidated by subsequent changes. Conversely, deferring every test until the end hides defects. The plan must distinguish these activities:

| Verification class | Purpose and permitted timing | Examples (illustrative, not universal) |
|---|---|---|
| **Baseline / prerequisite** | Establish required starting conditions **before** dependent work; run only the scope needed for that decision. | Existing failure reproduction, toolchain compatibility prerequisite, indispensable storage-service qualification. |
| **Incremental / focused** | Give prompt feedback throughout implementation, after relevant edits or milestones. Repeat when affected code changes. | Targeted unit tests, affected contract/regression tests, static checks, small real-boundary slices, fixture and oracle probes. |
| **Terminal / comprehensive** | Establish final acceptance for the **completed, stable candidate** after the plan's readiness condition is met. Normally execute once per qualifying frozen candidate; repeat when a concrete failure or invalidating change requires it. | Full required feature matrix on the pinned Rust toolchain, complete integration or stress campaign, coverage qualification, full correctness sweep, performance qualification, release or deployment verification. |

Classify by **dependencies, cost, invalidation risk and the purpose of the evidence**, not by a command's name. A small mandatory integration test may be incremental; an expensive repeat of the same harness may be terminal. An early comprehensive run is permitted when necessary to establish a prerequisite or investigate a real defect, but its purpose must be stated and its evidence must **not** be misrepresented as final acceptance of unfinished work. The same distinction applies to non-Rust verification, external-service tests, security scans, data migrations, benchmark campaigns and any other expensive or disruptive gate.

## Mandatory readiness admission for terminal gates

For each terminal gate or terminal group, the plan author MUST define an observable, deterministic **ready-to-run predicate**. Unless a gate has a separately justified earlier dependency, the predicate must require:

1. **Implementation inventory closed:** all mandatory implementation steps, fixtures, acceptance-test bodies, assertions, negative cases and work-item dependencies that can affect the gate are implemented. Review test source to ensure the required scenarios exist; an omitted required test is not made acceptable by a green unrelated suite.
2. **Focused verification passed:** relevant targeted checks and representative real-boundary tests have executed on the current candidate; defects and expected error behavior have been addressed. These do not substitute for final gates.
3. **Candidate stable:** source, tests, dependency manifests, feature configuration and any other inputs relevant to the gate are ready for normal verification. Rerun affected tests after relevant changes; no separate tested/evidence revision or source certification is required.
4. **Execution prerequisites available:** the required topology, dependencies, resource limits, harness inputs and credentials are ready, or a specific documented blocker has been classified under the exception matrix. A genuine isolated blocker does not prevent independent authorized work.

**If readiness is false, the generated plan must direct continued implementation or targeted diagnosis, not start terminal verification merely to record progress.** The negative readiness decision applies to the terminal gate, not to the execution session. Apply CONTINUE to the next missing authorized task, then re-evaluate readiness. An unfinished case is not a blocker. If readiness cannot be achieved because of a concrete HARD STOP or external dependency, preserve the incomplete status and do not claim terminal acceptance. Continue other safe, independent work under Section 3F; a terminal response requires the termination admission conditions in that section.

## Required gate schedule in every applicable execution plan

The plan author MUST include a gate schedule (table or equivalent) that supplies, for each mandatory gate or sensible group:

| Required field | What the generated plan must decide |
|---|---|
| **Gate and acceptance purpose** | What invariant or outcome the gate establishes; whether it is baseline, incremental or terminal. |
| **Timing / prerequisite** | The exact step or observable condition that permits execution. For terminal gates, reference the plan's readiness predicate. |
| **Invocation / topology** | Authoritative commands, versions, feature sets, environment, real-service topology, repetitions and evidence artifacts where they affect correctness. |
| **Invalidation / rerun policy** | Which changes or failures require repeating this gate, its dependent gates or the whole acceptance matrix. |
| **Outcome and disposition** | PASS/FAIL/BLOCKED/NOT APPLICABLE rules, required evidence and the next authorized action. |

For new or changed real-service gates, identify which observations from the
original failure will distinguish competing causes. Specify the phase,
expected and last observed state, typed errors and relevant service counters.
Include a failure-path test for sanitization, bounded retention through cleanup
and unchanged classification. See [publication diagnostics](TESTING.md#publication-failure-diagnostics).

Assign gates explicitly to local focused/package, hosted broad, selected real-service, full milestone or N/A. State the owning policy/gate for each acceptance claim, CI routing and the existing conservative `FULL` fallback and required aggregate check, manifest/lock impact, real-service dependencies and conservative fallback. Explain distinct feature regimes and equivalent coverage substitution. CI owns broad workspace regression; do not duplicate it locally solely because CI runs it. Path selection never waives owning-plan real-boundary acceptance.

Use a **two-stage validation cadence** in the generated implementation sequence:

1. **Implement and validate incrementally.** Execute scoped, inexpensive checks after affected edits; finish all mandatory behavior and tests. Before any expensive final sweep, review the source for missing required tests and assertions. Do not run an expensive terminal campaign while known required implementation remains unfinished.
2. **Admit and verify the final candidate.** Once the readiness predicate is true, run each mandatory terminal gate in the plan's specified order, using normal test output. Only after all required gates pass may the plan authorize completion-status updates; human approvals, merges or releases remain separately controlled.

For the normal successful path, **avoid repeated complete terminal campaigns on partial candidates**. A plan may group related terminal commands to minimize setup and compilation duplication, but must preserve every required configuration and acceptance topology. Prior results may be reused only where the plan explicitly demonstrates that the inputs, relevant code/test/configuration, toolchain, topology and acceptance scope are equivalent and the governing testing policy permits reuse.

**A terminal failure is not permission to weaken or skip a gate.** Classify it under Section 3C, apply an authorized correction, and rerun affected mandatory checks after any invalidating change. If a source/test/manifest/CI change invalidates the full final matrix under [`AGENTS.md`](../AGENTS.md), the plan must require the full affected rerun after the correction. “Normally once” is a scheduling goal, **not** a cap on necessary reruns. Documentation-only follow-ups need an explicit determination of whether they change any verification input; they cannot silently invalidate or waive evidence.

Automated CI may run on pushes regardless of the locally planned sequence. Do not suppress required CI or treat its premature green result as proof that unfinished acceptance cases exist. Similarly, do not postpone a safety-critical prerequisite, a test required to choose a design, or an authoritative gate that the repository explicitly mandates earlier; classify it as baseline/incremental and record why.

## Applicability to fixups and interrupted PRs

When writing a fixup or continuation plan, reconcile the current branch and existing test results with Section 3A. Preserve verified work and reuse qualifying evidence. List all still-open work before scheduling the next terminal campaign; **do not instruct the agent to repeat a full QA sweep after each small fix**. Specify the new readiness boundary, affected-suite rerun policy and any genuinely needed reruns.

The generated plan must encode these timing rules in the **opening execution contract, implementation sequence, gate schedule, decision matrix and closeout criteria**. The agent must not have to infer which gate is terminal, whether readiness has been reached or whether another run is justified.

---

# 3H. Performance design assessment

For each implementation plan, follow the [high-performance engineering guide](HIGH_PERFORMANCE_ENGINEERING_GUIDE.md). Keep the assessment proportional to the changed path. Identify any absence of runtime impact briefly. Test-only work must still specify the behavior it qualifies. Use the following placement within Codegrinder's existing five headings.

| Heading | What the planner must settle |
|---|---|
| Scope | Trace the production call chain on the actual base. Name the workload, frequency, cost drivers and baseline behavior. Include an inexpensive or unaffected case and identify the applicable evidence levels. |
| Steps | Specify the algorithm and representation, expected and worst-case work, data movement, peak retained resources and lifetimes. Identify avoidable traversals, allocations, copies and network calls. Specify reuse keys, owners, invalidation, synchronization, concurrency, queues, reservations, retries, cancellation and release where relevant. |
| Tests | Define the fixture, actual observation point, expected work or bound and independent result oracle. Include a case that would expose unnecessary work, plus fallback, exhaustion or interruption where applicable. Name the test targets and commands that select them. Keep mandatory Checks deterministic. For approved timing objectives define the baseline, comparable workloads, controls, targets and regression limits under [BENCHMARKING.md](BENCHMARKING.md). |
| Decision Matrix | Prescribe how eligibility, stale data, missing optional state, overload and failed checks affect execution. Specify fallback or safe rejection and the in-scope repair path. Never use a performance shortcut to waive required evidence. |
| Stop Conditions | Identify indispensable unresolved choices such as an unapproved capacity limit, trust boundary or semantic trade-off. Resolve these before issuing a READY plan. |

For example, a reader activation plan should state which assignment and generation can share an open, which fresh checks must still run, how replacement and draining overlap, and where tests count physical opens and simultaneous reservations. Replace vague instructions to “optimize” with the approved design and measurable expectations. Use approved limits or derive the assertion from fixture configuration. Avoid invented thresholds.

During review, trace the actual implementation independently of the plan. Require fixes for demonstrated inefficiencies, broken bounds or absent required tests, including defects inherited from the design. Explain the affected operation and workload. In REPLAN, reconcile each finding with the previous guarantees and carry retained tests, new regression cases and mandatory checks into CODE_FIXUP. Use the same assessment for reviewer-proposed repairs. No separate performance report is required for ordinary implementation work.

---

# 4. Recommended document structure

A detailed PR plan should normally contain the following sections.

```text
Title
Purpose
Architectural invariants and invariant-to-test traceability
Correctness risk, adversarial cases, cross-component impact, and oracle strategy
Pre-implementation correctness gate
Performance design assessment and applicable evidence levels (section 3H)
Current-main facts
In-progress status/evidence reconciliation (when applicable)
Scope
Explicitly out of scope
Detailed implementation parts/steps
Test matrices
Integration/vertical-slice tests
Authoritative test harness / execution topology (when relevant)
Failure classification and completion evidence
Verification staging, terminal readiness, invalidation and rerun policy
Documentation updates
Expected files changed
Files that should normally not change
Explicit reuse requirements
Preauthorized Architectural Decisions and Exception-Handling Matrix (mandatory CONTINUE rule and applicable exception rules)
Checkpoint continuation, termination admission, STOP conditions and escalation
Recommended implementation sequence
Reviewer checklist
PR-level acceptance criteria
Suggested PR description
Dependency/next-PR context
Critical coding-agent rules
```

Not every PR requires every section, but omission should be deliberate.

---

# 5. Title

Use an exact PR identifier and a narrow capability description, e.g. `# PR 2 — Local Directory Contract and Conformance Tests`. Avoid vague titles such as "storage improvements" or "search fixes".

---

# 6. Purpose

The Purpose section explains **why this PR exists** and what architectural problem it closes.

It should normally include:

1. what preceding PRs delivered;
2. what remains incomplete or incorrect;
3. what this PR will establish;
4. what major future PR depends on it.

Example pattern:

```markdown
## Purpose

PR X completes the application-level execution seam introduced by PR Y.

Current main already provides A, B, and C. It does not yet provide D.

PR X therefore adds D without redesigning A/B/C.

The dominant architectural concern is:

> [one-sentence invariant/problem statement]
```

The Purpose section should make it impossible to mistake the PR for a broader feature phase.

---

# 7. Architectural invariants

State the rules that must remain true regardless of implementation details.

These are more important than class names.

Examples:

```text
One logical writer publishes complete committed generations.

Readers observe immutable committed snapshots.

Local-only indexes must not require remote services.

Remote-backed indexes use authoritative ObjectStore state and disposable local cache.

Cache eviction never deletes authoritative objects.

Synchronous scoring hot loops never block on remote I/O or telemetry export.
```

Use diagrams where they clarify ownership:

```text
IndexWriter
    produces immutable segments
          ↓
CommitPublisher
    publishes a durable generation
          ↓
IndexReader
    opens a stable snapshot
```

Invariants give the coding agent a way to resolve small implementation choices without inventing architecture.

---

# 8. Current-main facts

Inspect fresh `main` and document actual Rust crates, source paths, public traits, implementations, tests, and preceding PR semantics. Show only the essential contract snippets, in valid Rust. Explicitly name existing abstractions to reuse (such as `Directory`, `SegmentStore`, `SegmentCache`, `ObjectStore`, if they actually exist). Do not invent paths or APIs from the roadmap.

---

# 9. Scope

Define what the PR owns using capability-oriented subsections: e.g. local file durability, immutable segment identity, manifest publication, or reader visibility. Each item must serve the dominant architectural concern.

---

# 10. Explicitly out of scope

State adjacent work explicitly. For v0.1 storage PRs, exclude distributed Coordinator/etcd, vector/HNSW, unrelated query-planner changes, experimental SPDK/DPDK and unapproved storage providers. Assign deferred work to later PRs. STOP if an excluded capability becomes necessary.

---

# 11. Detailed implementation sections

Break work into numbered parts and steps: public contracts, immutable segment/manifest persistence, reader/writer lifecycle, local or RustFS adapter integration, then tests. Each step specifies **where, what, why, required behavior, constraints, and acceptance criteria**. Use verified file paths; distinguish mandatory behavior from illustrative implementation details.

Example: update an existing `SegmentCache` to verify complete downloaded files before exposing them, enforce disk limits, and preserve pinned reader handles. Do not change segment formats or manifest publication as a side effect.

---

# 12. Distinguish index and storage identities

Explicitly separate logical document IDs, immutable segment IDs, manifest generations, content digests, local cache keys and remote ObjectStore keys. Define which are stable across merges, retries, and re-materialization.

---

# 13. Define ownership boundaries

Specify which component creates immutable segment data, publishes committed generations, materializes/verifies remote segments, evicts cache entries, and opens reader snapshots. Avoid duplicate ownership of commit publication or garbage collection.

---

# 14. Commit and durability boundaries

Specify segment persistence, manifest publication, reader visibility, crash windows, retries, old-reader retention and garbage collection. Separate local filesystem durability (including fsync/rename requirements) from remote S3-compatible publication. Never assume RustFS/S3 offers conditional writes or listing guarantees without verification.

---

# 15. External boundaries and deterministic tests

Fake external or nondeterministic boundaries, not the actual Quervant architecture under test.

```text
Production: segment codec -> SegmentStore/SegmentCache -> S3 adapter -> RustFS
Remote integration: same production path -> test RustFS
Unit fault injection: same core path -> deterministic failing ObjectStore
Local durability: real filesystem -> restart -> reader recovery
```

Use fake adapters for isolated unit cases, but do not count them as RustFS acceptance evidence.

## Progress and timing in tests

Avoid timing-sensitive pass criteria. Specify the observable transition that proves each assertion, how it is tied to the intended operation and how the test controls ordering. Prefer barriers, acknowledgements and a controlled clock. Sleeps may pace polling. Elapsed time, a fixed delay, a yield count or a later successful retry cannot prove progress.

For necessary timing-dependent scenarios, include a progress watchdog in the plan.

- Name the progress signal, its baseline and its completion condition. Only valid forward progress for the intended operation renews the inactivity deadline. Do not renew on polling, duplicate events, unrelated activity or repeated failures.
- Give the inactivity budget and a separate finite overall safety bound. Justify both and reserve time for cancellation, cleanup and joining owned tasks. Cap blocking reads at the earlier deadline. Use monotonic time for external work. Preserve explicit contractual deadlines even while progress continues.
- Specify how to fail promptly on an invariant violation or terminal error. Distinguish a stall from overall expiry and report bounded, sanitized last observations without changing the test verdict.
- Include deterministic controls for slow but valid progress, stalled or misleading activity, expiry despite progress and an invalid transition. Keep required real-service coverage and all original acceptance thresholds. A longer fixed timeout alone is insufficient.

---

# 16. Verify external framework contracts

If the PR depends on:

- Rust/Tokio;
- S3-compatible object-storage clients;
- RustFS behavior;
- Lucene and Tantivy APIs;
- filesystem durability semantics;
- FST/regex libraries;

verify the exact current contract before finalizing implementation instructions.

Prefer:

```text
installed dependency source/API
official documentation
current upstream schema
```

Do not write implementation instructions from remembered APIs.

Add a STOP condition when the required public contract is unavailable.

---

# 17. Deterministic behavior tables

For policy/state-machine work, define cases in tables.

Example:

| Case | Input | Expected |
|---|---|---|
| exact entity capacity | pivot already admitted | allowed |
| entity overflow | new entity | rejected |
| repeated pivot | already investigated at equal/better depth | skipped |
| unchanged evidence | analysis already performed | no repeated analysis |

Tables are particularly effective for low-reasoning coding agents because they convert policy into finite cases.

---

## Mandatory coverage and integration acceptance

Every production Rust PR plan requires >=85% line coverage of each changed production crate locally and of the full production workspace in hosted CI, including a separate Distributed report. Follow [QA execution policy](QA_EXECUTION_POLICY.md) for reproducible commands and equivalence constraints. Specify scope, exclusions, feature regimes and uncovered new code. Package coverage is not workspace compliance. Non-Rust executable tooling requires applicable tests; docs-only changes mark code gates N/A.

Specify **both relevant unit tests and relevant integration tests**. Integration tests must exercise real production boundaries wherever the PR affects them; examples include filesystem durability/restart, RustFS S3 interactions, cache eviction/reload, commit/reader visibility, and end-to-end lexical indexing/search. Deterministic fakes and fault injection supplement but do not replace required real-boundary acceptance. A feature is not complete merely because unit tests pass or the coverage threshold is met.

Required acceptance: coverage threshold met; targeted unit suite passed; named integration harness/topology executed and passed; relevant failure and recovery scenarios passed. Standard test runner and CI results suffice. Classify missing infrastructure as BLOCKED and failures using the guide's required failure taxonomy. The roadmap may be marked DONE only after all mandatory gates succeed.

---

# 18. Unit test matrix

Specify important unit cases explicitly.

Use stable IDs when useful:

| ID | Case | Expected |
|---|---|---|
| C1 | valid input | accepted |
| C2 | duplicate identity | rejected |
| C3 | missing provenance | rejected |
| C4 | exact budget capacity | legal |
| C5 | budget overflow | rejected |

Benefits:

- coding agent can map implementation to tests;
- reviewer can detect missing cases;
- plan discussion can refer to a stable case ID;
- future fixup plans can identify regressions precisely.

Do not attempt to enumerate every trivial test.

Enumerate behavioral boundaries.

---

# 19. Integration and vertical-slice tests

Exercise the actual Quervant path: versioned corpus -> analyzer -> writer -> immutable segments -> durable commit -> fresh reader -> query -> verified hits. For remote storage, run the same core path against RustFS with an empty cache, eviction/reload, interrupted downloads and restart. Define exact assertions; unit fakes cannot substitute for production-path acceptance.

---

# 20. Failure behavior

Specify typed errors for invalid/corrupt segment data, missing manifests, incomplete downloads, commit conflicts, unsupported query semantics and exceeded resource budgets. Never expose a partially materialized segment. Define Tokio cancellation and cleanup without publishing incomplete generations.

---

# 21. Idempotency

For every retryable operation, specify identity, safe repetition, atomic publication, temporary-file cleanup and stable reader visibility. Retried downloads must not poison caches; uncertain commits must not produce conflicting visible generations; merges must not mutate snapshots held by existing readers.

---

# 22. Index format and compatibility

Specify versioned segment/manifest formats, committed versus disposable data, recovery, upgrade/rebuild expectations, integrity checks, reader retention and garbage collection. Do not silently rewrite immutable committed segments or promise cross-version compatibility without an explicit decision.

---

# 23. Documentation updates

Name exact authoritative files and changes: `docs/ARCHITECTURE.md` for contracts and ownership, `docs/ROADMAP.md` for scope/status, `docs/BENCHMARKING.md` for reproducibility and performance gates, and `AGENTS.md` only when engineering policy changes. Do not mark work DONE before acceptance passes.

---

# 24. Expected files changed

Provide a verified, likely Rust crate/test/benchmark/doc file map. Label proposed paths as illustrative until confirmed on current main.

---

# 25. Files that should normally not change

Identify protected areas (e.g. `quervant-distributed` during v0.1, vector/HNSW, unrelated segment codecs and service APIs). Unexpected edits require review or STOP.

---

# 26. Explicit reuse requirements

List existing traits and implementations to reuse. Avoid duplicate `Directory`, `SegmentStore`, `SegmentCache`, `ObjectStore` or analyzer abstractions. Confirm existence on current main rather than assuming roadmap targets are implemented.

---

# 27. Preauthorized Architectural Decisions and Exception-Handling Matrix

## Mandatory requirement and purpose

**Every detailed PR plan MUST include a Preauthorized Architectural Decisions and Exception-Handling Matrix with an explicit CONTINUE rule for ordinary execution and concrete rules for applicable exceptions.** This applies to both implementation and investigation/documentation plans. Scale the exception inventory to the actual scope; do not invent architectural questions merely to populate the matrix. The plan author must inspect current source and relevant approved contracts, anticipate foreseeable exceptions, and secure approval of substantive architectural rules *before* authorizing AUTO-RESOLVE.

**The purpose is uninterrupted investigation and safe independent progress, not autonomous approval of unresolved architectural changes.** The matrix moves foreseeable decisions into planning; it never delegates architectural authority to the coding agent. Silence, an ambiguous instruction, or a general design principle is not preauthorization.

## Four decision categories

CONTINUE is the mandatory normal-execution decision, not an exception or an architectural authorization. The other three categories govern actual exceptions; no ordinary unfinished task requires an exception classification.

| Category | Trigger | Required agent behavior | Evidence and acceptance |
|---|---|---|---|
| **CONTINUE** | A prescribed task is authorized and unblocked, including after a checkpoint or when terminal readiness is false because prescribed work remains unfinished | Record the required checkpoint evidence and immediately execute the next such task in the approved order. If readiness is false, continue the missing work, not the terminal gate. | Continue the next authorized task; no renewed approval or terminal response. Existing scope and approval boundaries remain binding. |
| **AUTO-RESOLVE** | An exact, applicable rule is expressly preauthorized in the plan and its source-level preconditions hold | Apply only that rule, verify its bounds, and continue. Never generalize it or override existing invariants. | Record the trigger, rule ID, source evidence, action, and verification. |
| **DEFER AND CONTINUE** | An architectural question remains open, but independent work can safely proceed without assuming its resolution | Record the question, options, implications, and recommendation; continue independent investigation/testing/documentation. Do not implement the dependent choice or finalize its contract. | Mark the affected gate DECISION REQUIRED/BLOCKED, identify dependent work, and obtain human approval before closure. |
| **HARD STOP** | Continuing affected work would violate an approved invariant, risk corruption/data loss, exceed scope, rely on an unverified safety-critical assumption, or require an unapproved irreversible architectural choice | Halt affected work immediately; do not improvise or weaken tests/contracts. Continue other tasks only if isolation and safety are demonstrable; otherwise halt the PR. | Report exact file/symbol, observation, invariant/authorization issue, impact, alternatives, and the smallest decision required from a human reviewer. |

## Required matrix fields and example

Every foreseeable condition must specify **ID, observable trigger/source check, category, authorized action or fallback, prohibited action, evidence, affected tasks/acceptance gates, and escalation/approval owner**. Prefer concrete repository-specific conditions. Every plan must include a normal CONTINUE row covering routine checkpoints, unfinished authorized work and unmet terminal readiness caused by incomplete work; its escalation owner is not applicable while the task is unblocked. Example rows below are illustrative and are **not** blanket approvals for future PRs.

| ID | Trigger / source check | Category | Authorized response | Prohibited action | Gate / escalation |
|---|---|---|---|---|---|
| D-00 | Routine checkpoint or unfinished authorized task; no applicable blocker | CONTINUE | Execute the next task immediately | Terminal response, routine approval request, premature terminal gate | Continue authorized work; no escalation |
| D-01 | Verified implementation differs from proposed design | DEFER AND CONTINUE | Preserve working behavior, document delta, continue unrelated audit | Rewrite implementation or approve a new contract | Affected contract DECISION REQUIRED; human reviewer |
| D-02 | Exact approved compatibility rule applies, all preconditions verified | AUTO-RESOLVE | Apply stated rule and record proof | Generalize beyond the rule | Record rule ID and evidence |
| D-03 | Next step would weaken durable publication or immutable snapshot visibility | HARD STOP | Halt affected work and request decision | Ship weaker guarantees | Human architecture approval |

## Execution protocol

1. Evaluate the matrix **before** acting on an actual ambiguity or blocker. For ordinary execution the default and mandatory decision is CONTINUE; do not classify an incomplete task as an unforeseen exception. If multiple exception categories apply to a task, use the most restrictive for that task; approved architectural invariants always prevail.
2. AUTO-RESOLVE requires verified preconditions and an explicit preapproved rule. A surprising source finding does not authorize reinterpretation.
3. DEFER AND CONTINUE requires a decision register, dependent-task map, and clear status of each open gate. Continue independent work; never report unresolved contracts as frozen or accepted.
4. HARD STOP applies to affected work. Continue unrelated work only when it is demonstrably safe and independent. Otherwise halt the PR.
5. If an actual unforeseen ambiguity, contradiction or blocker is not covered by the matrix, classify conservatively: DEFER AND CONTINUE if independent work is provably safe, otherwise HARD STOP. Request an amendment before dependent work proceeds. This fallback does not apply to routine transitions or missing work already prescribed by the plan; those require CONTINUE.
6. Investigation/documentation PRs may report open decisions for review; they cannot authorize subsequent implementation or mark blocked gates PASS until approvals occur.
7. Final reports must distinguish investigation, contract approval, implementation, test execution, and acceptance. Record applied rules, deferred decisions, and hard stops.
8. The matrix never waives repository QA, required real-boundary tests, coverage, fault classification, or source evidence.
9. Before ending execution with unfinished work, apply the termination admission rules in §3F. An exception affecting one task does not authorize a global stop if independent safe authorized work remains.

Typical HARD STOP triggers for affected work include unapproved distributed/vector scope, weakened commit durability or immutable readers, unverified RustFS/S3 safety assumptions, synchronous remote I/O in scoring loops, unapproved generic abstractions, uncontrolled external services, or an evidenced inability to meet a correctness gate without violating an approved invariant or requiring an unauthorized decision. An incomplete gate, a missing test, or a correctable failed assertion is not such an inability; execute the prescribed work or diagnosis. Existing implementations that differ from a proposed plan require evidence and reconciliation—not automatic replacement.

---

# 28. Recommended implementation sequence

Phase 0: inspect fresh main and implementation branch (if any), run **necessary scoped baseline checks** and record failures.

Phase 1: establish Rust API/format contracts and invariants.

Phase 2: implement the smallest segment/storage/query change.

Phase 3: integrate local filesystem and/or RustFS as required.

Phase 4: complete required implementation and test oracles; run **focused** deterministic unit, integration, recovery and fault-injection checks as changes are made.

Phase 5: audit terminal-gate readiness under Section 3G; if required implementation, fixtures or focused evidence are missing, CONTINUE the affected earlier phase. Run any required early diagnostic benchmarks only when independently justified as prerequisites or incremental checks. Do not freeze or execute final qualification on an incomplete candidate.

Phase 6: once pre-freeze readiness is satisfied, verify the completed implementation. Execute the **terminal** repository-prescribed verification matrix (including formatting, linting, testing, coverage, real-boundary gates, final correctness-gated benchmarks and instrumentation-overhead qualification as applicable), and reconcile documentation with delivered behavior.

Each phase transition is a routine continuation unless an express approval boundary or applicable blocker prevents it. Immediately execute the next prescribed unblocked task. Only the termination admission rules in §3F permit an incomplete handoff.

Do not invent exact command names; inspect the repository's current CI and scripts. The plan's stage definitions must distinguish routine focused checks from terminal campaigns and specify which changes require rerunning final checks. Required preliminary, safety-critical, CI and recovery gates remain mandatory.

---

# 29. Reviewer checklist

- [ ] Reused current-main abstractions; no duplicate framework.
- [ ] Committed generations are complete and reader-safe.
- [ ] Local durability or remote RustFS recovery verified as applicable.
- [ ] Cache eviction never deletes authoritative objects.
- [ ] Query/segment correctness and negative cases tested.
- [ ] No out-of-scope distribution or vector changes beyond the approved milestone.
- [ ] Independently traced the complete execution path, checked peak resource ownership and verified deterministic work and regression assertions where required.
- [ ] Benchmarks are correctness-gated and reproducible when applicable.
- [ ] Required commands actually passed at their specified stage on the correct tested inputs; unresolved failures classified.
- [ ] Routine checkpoints continued into the next authorized unfinished task; any incomplete handoff has an evidenced termination reason under §3F.
- [ ] Terminal gates were admitted only after their stated readiness prerequisites, with invalidating changes and reruns accounted for.
- [ ] Documentation reflects delivered behavior, not future promises.

---

# 30. PR-level acceptance criteria

State objective gates grouped by implementation, targeted/unit tests, integration/fault injection, correctness, benchmarking, regression, repository QA, and documentation. Required tests must **run and pass** in the specified environment. Exclude unsupported cross-engine semantics rather than presenting misleading comparisons. Mark roadmap completion only after mandatory gates pass. Relative Lucene/Tantivy performance parity is not a v0.1 release requirement.

---

# 31. Suggested PR description

Provide a short ready-to-use PR description.

It should summarize:

```text
what was added
what existing architecture was reused
what important invariant was established
what is explicitly not included
```

This is useful both for the coding agent and later review.

---

# 32. Dependency and next-PR context

Show the dependency-ordered sequence and identify the owner of deferred work. v0.1 covers standalone lexical search, v0.2 distribution, and v0.3 vector/hybrid retrieval.

---

# 33. Critical coding-agent rules

**Execute continuously under the approved plan:** a checkpoint is a persistence boundary, not an execution boundary. Apply CONTINUE after routine phase transitions, checkpoints, successful preflight, or AUTO-RESOLVE outcomes; immediately execute the next authorized unfinished task in the same execution session. A false terminal-readiness predicate requires continuing the missing work, not terminating execution or starting terminal gates. Apply the scoped HARD STOP / DEFER AND CONTINUE / external-blocker rules in §3F and §27; continue safe independent work. Do not interpret a status report as a request for reconfirmation. Do not issue a terminal response while safe authorized work remains unless an actual termination condition under §3F prevents it.

**Reuse existing contracts. Do not invent architecture to resolve uncertainty. Fake external boundaries, not the core execution path. Preserve immutable committed generations, local durability, remote cache correctness, and hot-path performance. STOP when the plan requires an architectural decision.**

---

# 34. Level of specificity

A detailed PR plan should be highly specific about:

```text
behavior
ownership
invariants
state transitions
persistence semantics
transaction boundaries
test cases
scope
failure behavior
reuse
```

It may be less prescriptive about:

```text
private helper names
minor file organization
local refactoring details
exact internal algorithms where multiple implementations satisfy the same contract
```

The goal is not to write the code in prose.

The goal is to remove architectural ambiguity.

---

# 35. What not to put in a detailed PR plan

Avoid speculative future-release designs, unrelated refactors, arbitrary helper naming, unbounded optional work, or generic advice detached from verified Rust code. Prefer precise existing-trait reuse and concrete correctness gates over generic "follow best practices" instructions.

---

# 36. Plan sizing and PR splitting heuristic

Split a PR if it combines independently reviewable concerns such as a new segment codec, new commit protocol, distributed placement, and query execution. Prefer small contract-first PRs, then implementation, integration, and correctness/benchmark hardening. Do not introduce v0.2 distribution or v0.3 vector functionality into v0.1 plans.

---

# 37. Fixup and follow-up plans

For review defects, create a narrow fixup with the observed defect, required invariant, minimal changes, regression test, non-goals and acceptance. Do not rewrite the original plan.

For stopped/partially implemented PRs, inspect fresh main and the implementation branch, reconcile status reports against actual code and test evidence, classify DONE + VERIFIED / DONE NOT VERIFIED / PARTIAL / NOT STARTED / BLOCKED, preserve verified work, and plan only the remaining delta. Keep feature-specific acceptance distinct from regression evidence.

---

# 38. Review process after implementation

Review the implementation against:

```text
current main
+
detailed PR plan
+
architectural invariants
+
tests
```

Do not review only the diff mechanically.

Verify:

1. required behavior exists;
2. existing architecture was reused;
3. STOP-boundary features did not leak in;
4. tests actually exercise the intended production path;
5. negative/boundary cases exist;
6. documentation matches delivered behavior;
7. acceptance criteria are satisfied.

If the implementation deviates but is architecturally superior, evaluate the deviation explicitly rather than declaring noncompliance solely because a suggested private implementation detail changed.

Behavioral and architectural contracts outrank incidental naming.

---

# 39. Reusable template

Copy this outline and fill in repository-verified details:

```text
# PR X — Narrow capability
Purpose and dominant invariant
Invariant/test traceability; state, boundary, failure, and cross-component matrices
Adversarial test and oracle strategy; pre-implementation correctness gate
Performance design assessment, work bounds and regression cases (section 3H)
Current-main facts and existing abstractions
In-progress branch/evidence reconciliation (if applicable)
In scope / explicitly out of scope
Detailed numbered implementation parts and steps
Index/storage identities, ownership and durability boundaries
Unit-test matrix with stable IDs
Local/RustFS integration and fault-injection matrix
Correctness and benchmark acceptance where applicable
Execution topology, exact authoritative commands and evidence
Verification classes, terminal-gate readiness, gate schedule and rerun/invalidation rules
Failure classification, cancellation and retry/idempotency behavior
Documentation updates
Expected files / normally unchanged files
Explicit reuse requirements
Preauthorized Architectural Decisions and Exception-Handling Matrix (mandatory CONTINUE rule and applicable exception rules)
CONTINUE / AUTO-RESOLVE / DEFER AND CONTINUE / HARD STOP handling
Checkpoint evidence, immediate next-task execution, termination admission and interruption/resume rules
Ordered phases (scoped baseline -> implementation and focused checks -> readiness admission and freeze -> terminal QA)
Reviewer checklist and objective PR acceptance gates
Suggested PR description and next-PR dependencies
Critical coding-agent rules
```

Do not copy illustrative paths or commands without checking current main.

---

# 40. Compact authoring checklist

Before delivering a detailed PR plan, verify:

- [ ] Fresh `main` was inspected.
- [ ] For an in-progress/follow-up plan, the implementation branch and status report were reconciled with actual code/evidence.
- [ ] Existing work is classified as DONE + VERIFIED, DONE NOT VERIFIED, PARTIAL, NOT STARTED, or BLOCKED where applicable.
- [ ] The roadmap scope was reconciled with actual implementation.
- [ ] Section 3H is covered, including the design, ownership, resource bounds and evidence appropriate to the change.
- [ ] Existing abstractions are explicitly identified.
- [ ] The PR has one dominant architectural concern.
- [ ] Invariants are explicit, falsifiable, and traced to acceptance tests and evidence.
- [ ] State transitions, boundaries, and applicable failure modes have been analyzed.
- [ ] Cross-component and sibling-API impact has been enumerated.
- [ ] Adversarial counterexamples and an independent oracle strategy (or justified alternative) are specified.
- [ ] The pre-implementation correctness gate and ambiguity-handling rules are explicit.
- [ ] The Preauthorized Architectural Decisions and Exception-Handling Matrix includes the mandatory CONTINUE rule and concrete applicable exception triggers, categories, actions, prohibitions, evidence, dependent gates, and escalation owners.
- [ ] CONTINUE is the default for authorized unfinished work, and AUTO-RESOLVE, DEFER AND CONTINUE, and HARD STOP preserve human approval for unresolved architectural changes.
- [ ] Every routine checkpoint explicitly requires persistence of progress followed by immediate execution of the next authorized task, not a terminal response or renewed permission.
- [ ] Incomplete handoffs require the explicit termination admission conditions in §3F; anticipated limits, voluntary stops and unfinished work alone do not qualify.
- [ ] Independent investigation can continue safely without prematurely closing dependent gates.
- [ ] Implementation and correctness acceptance gates are separate.
- [ ] Residual correctness risks and their dispositions are documented.
- [ ] Ownership boundaries are explicit.
- [ ] Transaction boundaries are explicit where relevant.
- [ ] Production vs test/fake boundaries are explicit.
- [ ] Each deterministic/fake substitution is named precisely; ambiguous "fake" terminology is avoided.
- [ ] The authoritative test harness/execution topology is named where relevant.
- [ ] Exact commands/options are specified when invocation semantics affect acceptance.
- [ ] External API assumptions were verified where relevant.
- [ ] Scope and non-goals are explicit.
- [ ] Implementation is broken into ordered steps.
- [ ] Boundary cases have deterministic tests.
- [ ] At least one production-path vertical slice exists where appropriate.
- [ ] Failure/idempotency semantics are specified.
- [ ] Expected files and normally-unchanged files are listed.
- [ ] Existing components that must be reused are listed.
- [ ] STOP conditions prevent architectural improvisation.
- [ ] Reviewer checklist exists.
- [ ] Objective PR-level acceptance criteria exist.
- [ ] Baseline, regression, and feature-acceptance evidence are distinguished where relevant.
- [ ] Required stability/stress evidence is explicit where relevant.
- [ ] Required-gate failures must be classified with evidence before being called pre-existing/flaky/unrelated.
- [ ] Roadmap/DONE status is explicitly downstream of successful acceptance gates.
- [ ] Local, hosted broad, selected real-boundary and full milestone gates are assigned; coverage equivalence and classifier impact are explicit.
- [ ] Baseline, incremental and terminal gates are classified, with task-specific timing, readiness and evidence.
- [ ] Known unfinished required work prevents premature terminal acceptance and requires CONTINUE on the missing work; normal-case full verification is scheduled after completion, not after each partial fix.
- [ ] Terminal reruns are tied to concrete failures or invalidating changes; no required gate is skipped and premature CI is not mistaken for acceptance.
- [ ] Future PR responsibilities are not accidentally absorbed.

---

# Final standard

A successful detailed PR plan should let a coding agent spend most of its effort on **implementation**, not architecture discovery.

The plan is sufficiently detailed when a reviewer can ask:

> "Did the implementation satisfy this contract?"

rather than:

> "What architecture did the coding agent decide to build?"

That is the standard.
