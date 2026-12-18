# D06-PRE roadmap assessment

[Design](D06-PRE-CONTROL-PLANE-ARCHITECTURE.md) · [Codegrinder roadmap](D06-PRE-CONTROL-PLANE-ROADMAP.md) · [Ingestion handoff](D06-INGESTION-ROADMAP.md)

## Decision

The [D05 baseline](D05-CLOSEOUT.md) still uses a whole-cluster D03 placement snapshot, a fixed host roster and an activation transaction sized for that snapshot. A larger constant would increase the cost of each observation, rewrite and proof. Resource-driven placement requires replacing those dependencies together. D06-PRE does that first so D06 can route through one stable point-read interface. This is a design and sequencing decision. No implementation or measured capacity is claimed.

The implementation is serialized on main. Each item depends on the preceding one. SYNC repairs the existing distributed tests before A0 introduces the shared fixture safeguards. A–C isolate encoding, snapshot consistency and complete topology publication. D–H separate identity, capacity arithmetic, transactional conservation and incremental scheduling. I–K2 carry the new projections through physical and publication boundaries. L–N keep production enablement behind verified offline conversion and end-to-end proof.

| Item | Review focus | Required boundary beyond ordinary crate gates |
|---|---|---|
| D06-PRE-SYNC | All eight synchronization findings in existing distributed tests | Controlled interleavings, authenticated etcd and scoped RustFS |
| D06-PRE-A0 | Shared fixture admission, monitoring and teardown | Authenticated etcd and scoped RustFS |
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

## Review gates

- **SYNC** must prove cache and writer contention, lock ownership, explicit gate release, lifecycle progress, cleanup, retry timing, worker startup and listener shutdown. Exercise both the intended order and a controlled failure for each finding. Keep production behavior and existing real-service coverage intact. SYNC uses existing fixtures and has no dependency on the A0 monitor.
- **A0** must establish a portable containment and accounting method for the actual runner environments. The real test has one combined maximum of 20 GB (20,000,000,000 bytes). Include setup, provider storage, three etcd members, overlap and teardown. Report measured peak or a conservative high-water bound and residual bytes. A free-space preflight alone cannot qualify the monitor. Fail closed if storage cannot be bounded. Separately budget build space and memory.
- **C and H** must demonstrate complete desired topology, deterministic bounded progress and no hidden roster, per-turn or per-request aggregate limit. Adding capacity must restore eligible pending work without rehashing. Fragmentation and retained debt may keep placement degraded even with apparent aggregate space.
- **J2 and K2** are safety gates. Preserve sole pointer authority, independent historical reconciliation and every live activation witness in one atomic transaction. Require real backend conformance for its enabled transaction envelope. A deployment with insufficient headroom reports the constraint. Larger backend settings require explicit provisioning. Never silently drop a guard.
- **L and M** require an operator-visible downtime and rollback boundary, old credential exclusion and proof that a mixed deployment cannot serve. Keep the existing singleton Authority in both layouts until D06-E2/E3. **N** qualifies behavior with bounded simulations and small real fixtures. No physical benchmark of a large cluster is implied.

Use Rust 1.98.1 and the [QA policy](../QA_EXECUTION_POLICY.md). Require native assertions and registration in the existing runners at introduction, per-affected-production-crate 85% line coverage, all distinct feature regimes, hosted workspace and Distributed coverage at 85%, independent review and hosted `rust`. Preserve legacy tests, scoped credentials and fail-closed classification. Use no log parsers, test receipts, stand-in provider or receipt-only acceptance. Changing the root configuration triggers FULL CI. A missing required service blocks verification.

## Selection and exit

Revision `d06-pre-v2` has 18 pending items. After the design reaches main, [grind.toml](../../grind.toml) selects this roadmap. D06-PRE-SYNC runs first. D06-PRE-A0 depends on its completion. All checks remain mandatory. The follow-on [D06 assessment](D06-ROADMAP-ASSESSMENT.md) covers 15 pending ingestion items. Codegrinder resolves dependencies within one roadmap. Only after N and all its predecessors merge with their required checks may a maintainer record closeout, review D06 against the delivered interfaces and switch the root selection to D06 ingestion. No automatic cross-roadmap chaining or execution from a planning branch.
