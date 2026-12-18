# D05 closeout — Search Node shard lifecycle

**Status: DONE (2026-12-17).** The D05-ARCH design PR [#171](https://github.com/yduchesne/quervant/pull/171) and all sixteen execution items are merged. Baseline is D05-I merge `ba843b9cf875290e047453a5a0dd11023a161127`. The final PR-head Rust CI workflow for each of the sixteen implementation PRs completed with conclusion success, verified from GitHub PR and workflow-run metadata on 2026-12-17. This is an operator-maintained status/handoff, not an additional acceptance artifact or proof of unrelated provider/release capabilities. The [D05 execution roadmap](D05-SEARCH-NODE-ROADMAP.md) retains its implementation definition and dependencies; only item status values become DONE.

## Delivered items

| Item | Merged PR | Final Rust CI | Responsibility |
|---|---|---|---|
| D05-A | [#174](https://github.com/yduchesne/quervant/pull/174) | PASS | Durable incarnation enrolment and sealed caller binding |
| D05-B | [#175](https://github.com/yduchesne/quervant/pull/175) | PASS | Static cluster capacity and placement admission |
| D05-B2 | [#176](https://github.com/yduchesne/quervant/pull/176) | PASS | Local operation ownership, reservations and cancellation |
| D05-C | [#177](https://github.com/yduchesne/quervant/pull/177) | PASS | Exact-generation reader bootstrap and local drain |
| D05-D | [#178](https://github.com/yduchesne/quervant/pull/178) | PASS | Reader reports and exact Empty representation |
| D05-D2 | [#179](https://github.com/yduchesne/quervant/pull/179) | PASS | Guarded replacement and placement reconciliation |
| D05-E | [#180](https://github.com/yduchesne/quervant/pull/180) | PASS | Publication Authority application admission |
| D05-E2 | [#181](https://github.com/yduchesne/quervant/pull/181) | PASS | Authenticated Authority transport and client |
| D05-F | [#182](https://github.com/yduchesne/quervant/pull/182) | PASS | Installed-grant writer activation and revocation |
| D05-F2 | [#183](https://github.com/yduchesne/quervant/pull/183) | PASS | Private publication, ambiguous outcomes and writer handoff |
| D05-G | [#184](https://github.com/yduchesne/quervant/pull/184) | PASS | Authenticated lifecycle observation endpoint |
| D05-G2 | [#185](https://github.com/yduchesne/quervant/pull/185) | PASS | Host supervision, reconciliation and restart |
| D05-H | [#186](https://github.com/yduchesne/quervant/pull/186) | PASS | Active codec and compatibility of existing consumers |
| D05-H2 | [#187](https://github.com/yduchesne/quervant/pull/187) | PASS | Read-only index activation evidence |
| D05-H3 | [#188](https://github.com/yduchesne/quervant/pull/188) | PASS | Fenced Provisioned-to-Active catalog transition |
| D05-I | [#189](https://github.com/yduchesne/quervant/pull/189) | PASS | Cross-process Search Node lifecycle integration qualification |

The final D05-I qualification covers the real cross-process lifecycle described in the [D05 architecture](D05-SEARCH-NODE-ARCHITECTURE.md) and its roadmap, building on D04. The PR and CI references are historical evidence; no native suite was rerun merely to write this record.

## Handoff

- D01 secure per-method internal transport/caller roles, D02 stable catalog topology and frozen Active lifecycle, D03 desired placement and live/incarnation control, D04 sole conditional ObjectStore pointer authority and exact historical reconciliation, and D05 authenticated enrolment, local writer/reader activation, resource ownership, lifecycle probes and host processes are available.
- A D05 activated writer has a verified installed grant and recovered authoritative base. D05-F2's private operation applies a Core batch and drives publication while guarding ownership and ambiguity; its result is a publication/lifecycle outcome, not a routed application-level mutation receipt. In actual source it discards the Core batch response. D06 must retain that response and bind it to proof without replacing the publication path.
- Independently activated reader and exact Empty/committed readiness exist. Active denotes an observed initial activation, not a continuing readiness promise. Neither a readiness report nor a local refresh is SEARCHABLE proof for a particular D06 batch.
- D06 must derive deterministic shard-local batches, preserve Core committed replay and revisions, enforce request identity and scoped application admission, expose bounded coordinator routing and truthful per-shard acknowledgments. D06 does not need to redesign Core mutation, D04 grant/publication or D05 host ownership.
- D05 did not implement routed ingestion, public mutation or query APIs, D07 query execution, D13 comprehensive operations, D14 GC/DR or D15 release qualification. Keep all existing tests and safety gates.

The [D06-PRE design](D06-PRE-CONTROL-PLANE-ARCHITECTURE.md) and [execution roadmap](D06-PRE-CONTROL-PLANE-ROADMAP.md) address the inherited control-plane limits first. The [D06 architecture](D06-INGESTION-ARCHITECTURE.md) and [ingestion roadmap](D06-INGESTION-ROADMAP.md) follow D06-PRE closeout. D06 remains pending until its own implementation and qualification merge.
