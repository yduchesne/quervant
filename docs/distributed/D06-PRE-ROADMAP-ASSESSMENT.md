# D06-PRE roadmap assessment

[Design](D06-PRE-CONTROL-PLANE-ARCHITECTURE.md) · [Codegrinder roadmap](D06-PRE-CONTROL-PLANE-ROADMAP.md) · [Ingestion handoff](D06-INGESTION-ROADMAP.md)

## Decision

The [D05 baseline](D05-CLOSEOUT.md) still uses a whole-cluster D03 placement snapshot, a fixed host roster and an activation transaction sized for that snapshot. A larger constant would increase the cost of each observation, rewrite and proof. Resource-driven placement requires replacing those dependencies together. D06-PRE does that first so D06 can route through one stable point-read interface. This is a design and sequencing decision. No implementation or measured capacity is claimed.

The implementation is serialized on main. Each item depends on the preceding one. SYNC repaired the distributed test synchronization issues. Six corrective prerequisites now isolate the fixture contracts before A0 integrates them. A–C isolate encoding, snapshot consistency and complete topology publication. D–H separate identity, capacity arithmetic, transactional conservation and incremental scheduling. I–K2 carry the new projections through physical and publication boundaries. L–N keep production enablement behind verified offline conversion and end-to-end proof.

| Item | Review focus | Required boundary beyond ordinary crate gates |
|---|---|---|
| D06-PRE-SYNC | All eight synchronization findings in existing distributed tests | Controlled interleavings, authenticated etcd and scoped RustFS |
| D06-PRE-A0-A | Storage and memory admission | Checked arithmetic, aliasing and competing reservations |
| D06-PRE-A0-B | Effective filesystem limits | Tiny real enforcement probe on local Podman and hosted Docker |
| D06-PRE-A0-C | Usage and peak accounting | Bursts, unlinked allocations, lost observations and admission closure |
| D06-PRE-A0-D | Worker ownership and recovery | Bounded lifecycle, stale resources and independent cleanup checks |
| D06-PRE-A0-E | Native results and temporary artifacts | Public helper, causal failure precedence and late cleanup errors |
| D06-PRE-A0-F | Rust host test children | Real subprocess readiness, bounded pipe drainage and reaping |
| D06-PRE-A0 | Integrate the six contracts in the existing runners and CI | Authenticated etcd, scoped RustFS and combined end-to-end qualification |
| D06-PRE-A | Bounded formats and compatibility | Pure contracts |
| D06-PRE-B | Revision consistency, access and isolation | Authenticated etcd |
| D06-PRE-C | All-or-nothing desired topology | Authenticated etcd |
| D06-PRE-D | Roster, peer identity and host budgets | Authenticated etcd |
| D06-PRE-E | Authentication and authority | Authenticated etcd |
| D06-PRE-F | Pure multidimensional admission | Pure contracts |
| D06-PRE-G | Placement consistency under faults | Authenticated etcd |
| D06-PRE-H | Bounded discovery and scheduling | Authenticated etcd |
| D06-PRE-I | Local handles and retained debt | Authenticated etcd and scoped RustFS |
| D06-PRE-J | Grant replay and installation | Authenticated etcd and scoped RustFS |
| D06-PRE-J2 | Single Authority and ambiguity | Authenticated etcd and scoped RustFS |
| D06-PRE-K | Activation evidence | Authenticated etcd and scoped RustFS |
| D06-PRE-K2 | Atomic lifecycle transition | Authenticated etcd and scoped RustFS |
| D06-PRE-L | Fenced migration and compatibility | Authenticated etcd and scoped RustFS |
| D06-PRE-M | Production rollout and recovery | Authenticated etcd and scoped RustFS |
| D06-PRE-N | End-to-end qualification | Authenticated etcd and scoped RustFS |

## How to split the fixture work

Start each prerequisite from the latest merged main. Keep its implementation, tests and documentation independently reviewable. The retained A0 candidate can inform the design. No prerequisite may require an unmerged branch, the parked worktree, private attempts or a later PR to pass. Carry each regression with the code that fixes it. Keep the same eight ordered A0 checks in each entry. Register new probes in the existing QA discovery or real runner at introduction. Preserve independent review and the hosted `rust` aggregate.

A0-A owns reservations. A0-B realizes those limits and verifies mounts. A0-C accounts for them and closes admission. A0-D coordinates cancellation, ownership and reclamation. A0-E finalizes the result only after cleanup. A0-F proves the Rust test children actually exit. Keep the existing service paths operational throughout. Before the full lifecycle exists, confine new probes to tiny, independently bounded resources with their own verified cleanup. Keep all large shard counts metadata-only.

On return to A0, reconcile the preserved candidate against the six merged changes. Use the merged implementations, remove duplicate logic and retain distinct regression cases. A0 still owns every original acceptance criterion. Wire the etcd, RustFS and combined runners to one outer budget, including setup, bounded installer output, nested work and final cleanup. Replace unbounded hosted provider startup for the bounded run while preserving the required CI jobs, exact suites, ordering and classification. Qualify the real worker and provider under both runtimes. Preserve legacy entry points and externally supplied services. Recheck the full contract on the reconciled candidate.

## Review gates

- **SYNC** must prove cache and writer contention, lock ownership, explicit gate release, lifecycle progress, cleanup, retry timing, worker startup and listener shutdown. Exercise both the intended order and a controlled failure for each finding. Keep production behavior and existing real-service coverage intact. SYNC uses existing fixtures and has no dependency on the A0 monitor.
- **A0** must establish a portable containment and accounting method for the actual runner environments. The real test has one combined maximum of 20 GB (20,000,000,000 bytes). Include setup, provider storage, three etcd members, overlap and teardown. Report measured peak or a conservative high-water bound and residual bytes. A free-space preflight alone cannot qualify the monitor. Fail closed if storage cannot be bounded. Separately budget build space and memory.
- **C and H** must demonstrate complete desired topology, deterministic bounded progress and no hidden roster, per-turn or per-request aggregate limit. Adding capacity must restore eligible pending work without rehashing. Fragmentation and retained debt may keep placement degraded even with apparent aggregate space.
- **J2 and K2** are safety gates. Preserve sole pointer authority, independent historical reconciliation and every live activation witness in one atomic transaction. Require real backend conformance for its enabled transaction envelope. A deployment with insufficient headroom reports the constraint. Larger backend settings require explicit provisioning. Never silently drop a guard.
- **L and M** require an operator-visible downtime and rollback boundary, old credential exclusion and proof that a mixed deployment cannot serve. Keep the existing singleton Authority in both layouts until D06-E2/E3. **N** qualifies behavior with bounded simulations and small real fixtures. No physical benchmark of a large cluster is implied.

Use Rust 1.98.1 and the [QA policy](../QA_EXECUTION_POLICY.md). Require native assertions and registration in the existing runners at introduction, per-affected-production-crate 85% line coverage, all distinct feature regimes, hosted workspace and Distributed coverage at 85%, independent review and hosted `rust`. Preserve legacy tests, scoped credentials and fail-closed classification. Use no log parsers, test receipts, stand-in provider or receipt-only acceptance. Changing the root configuration triggers FULL CI. A missing required service blocks verification.

## Selection and exit

Revision `d06-pre-v3` contains 24 entries. SYNC is complete on main. A0 is marked `SUSPENDED` and the other 22 entries are pending. [grind.toml](../../grind.toml) continues to select the same roadmap.

The suspension requires the original Codegrinder checkpoint for [PR #193](https://github.com/yduchesne/quervant/pull/193). Keep that PR open and retain its branch, worktree and journals. Before adopting this revision, let the old runner exit at an eligible checkpoint with no active worker or pending merge. An interruption during verification alone does not establish one. After the roadmap change merges, fast-forward the original checkout and use ordinary sequential execution. Codegrinder must accept the suspension and start D06-PRE-A0-A. A fresh checkout cannot infer a suspension from the status alone.

After A0-F merges, Codegrinder returns to the original A0 with its prior attempts preserved. Require fresh planning, verification, independent review and hosted CI before A0 can merge. D06-PRE-A remains dependent on A0. Record A0 as complete only after confirming its merge.

The follow-on [D06 assessment](D06-ROADMAP-ASSESSMENT.md) covers 15 pending ingestion items. Codegrinder resolves dependencies within one roadmap. Only after N and all its predecessors merge with their required checks may a maintainer record closeout, review D06 against the delivered interfaces and switch the root selection to D06 ingestion. No automatic cross-roadmap chaining or execution from a planning branch.
