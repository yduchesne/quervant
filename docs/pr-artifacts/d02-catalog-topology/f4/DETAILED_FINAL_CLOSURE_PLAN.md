# D02-F4 — Schema-version exhaustion, real-etcd acceptance ordering, and final D02 qualification

**Binding narrow corrective plan for existing PR #149. No architecture redesign.**

Repository: `yduchesne/quervant`; branch `dev/distributed-d02-catalog-topology`; base `main`. Intended executor: low-reasoning coding agent. This plan authorizes only the exact production change and test corrections below. All earlier approved D02 contracts and adequately completed F1–F3 work remain binding. This document follows `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, including correctness-first admission, continuous execution, explicit exception handling, and cost-aware terminal verification. It supersedes F3's production freeze **only** for §3.1; it does not authorize another catalog design iteration.

## 0. Execution authority and first action

> **Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

**FIRST ACTION:** perform §2, including the dirty-worktree check before switching branches and pulling the latest remote branch by fast-forward only. Preserve the existing PR/draft and all unrelated work. Do not create a second PR, merge, rebase, reset, stash, clean or force-push.

F3 correctly stopped the affected acceptance boundary when the schema-cap contract mismatch was identified. The decision is now made by this plan: preserve the approved `LimitExceeded` contract, correct the production successor method in the same D02 PR, and implement the missing exact acceptance test. Do **not** change the oracle to `InvalidInput`, defer the fix to D03, or interpret the schema cap as an invalid input to `replace_schema`.

Do not repeat F1–F3 implementation. Use focused tests during correction, close the finite inventory in this plan, then one terminal merged affected-package coverage group on a frozen candidate. No local full-workspace tests, RustFS campaign, benchmarks, comparative builds/scripts or Python benchmark suite. Hosted CI owns broad regression. No separate ordinary complete affected-package or real-etcd run after equivalent terminal instrumented verification. No new dependencies, changed format, new service, coverage exclusions, skipped tests or lowered thresholds.

## 1. Independent review, reconciliation and scope

### 1.1 Exact reviewed baseline

| Identity | Value observed during review |
|---|---|
| BASE / main / PR base | `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` |
| F2 final head / F3 START | `546e915299f0e54d0e97762abf67e137c0e9fc48` |
| F3 tested source | `660fac4a258f5fd01d4a9178a617bf74395939ab` |
| F3 tested tree (reported; verify object) | `e712071de5d717f431761fd44af097e183a57983` |
| F4 planned START / current remote head | `a3660e147d4d0fb3a3f184bb63a1290317c1486b` |
| PR #149 | OPEN, draft, unmerged |
| F3 hosted run | `47487051265`, etcd job `145571066799` **FAIL**, scope/adapter PASS at inspection; other jobs pending or in progress; recheck actual status |

Read `AGENTS.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/QA_EXECUTION_POLICY.md`, `docs/TESTING.md`, `docs/distributed/D02-CATALOG-TOPOLOGY.md`, and retained D02/F1/F2/F3 plans under `docs/pr-artifacts/d02-catalog-topology/`. In particular, F3 plan `f3/DETAILED_QUALIFICATION_PLAN.md` (at START, §§3–5 and 7–9) specifies the existing oracle topology, invariants and final qualification. This F4 plan is the binding narrower continuation; its exact authorization, scope, stages and decision matrix take precedence for the remaining work.

I inspected the actual PR, the complete F3 delta, F3 source and acceptance assertions, reports, and hosted job output. F2 -> F3 changed only four test files and F3 Markdown artifacts. F3 tested -> F3 final changed only seven F3 Markdown artifacts (independently compared); no product, dependency or workflow delta. F3 substantially closes the earlier integrity/harness qualification findings: checked owned child shutdown/reap, bounded output and setup, simultaneous port reservation, readiness with actual Status and Range, raw same-response MVCC oracle, literal full transaction fixtures, submitted-outcome matrices, stale CAS/replay, and expanded corruption/TLS/restart tests. Preserve these. The agent reports 201 library tests, six catalog contract tests, 102 QA tests and each R01–R10 passing in individual focused invocations. These are **reported focused** results, not independent local execution by the reviewer. F3 explicitly withheld Q3 terminal merged coverage because of the unresolved schema-cap case. Prior F2 merged coverage 94.59% is historical only. Current hosted logs independently prove the new R05 ordering failure below. No reviewer-side Rust/etcd execution is claimed.

### 1.2 Finite remaining findings and prescribed decisions

| ID / severity | Exact evidence at TESTED_F3 | Prescribed closure |
|---|---|---|
| F3-R01 / product correctness, blocker | `crates/quervant-distributed/src/catalog/types.rs:265–282`: `SchemaVersion::new(1025)` appropriately returns `InvalidInput`, but `checked_next()` passes the computed successor to `new()` and leaks that classification for valid current v1024. `store.rs:1298–1328` calls the successor only after receipt, current entry, expected version, lifecycle and no-op validation. F3 `tests.rs:5882–5886` records the unexecuted required cap discriminator. Original D02/F1/F3 expect exhaustion -> `LimitExceeded`. | §3.1 narrow method correction; §4.1 exact public and store-level boundary regressions. |
| F3-R02 / hosted acceptance, blocker | `tests/catalog_etcd.rs:1413–1415`: `fx.finish().await; emit_parent_pass("R05"); fx2.finish().await;` emits parent success before fixture 2's checked reap. Actual hosted job `145571066799` in run `47487051265`: at 06:05:56.0644955Z R05 fixture1 REAP, 06:05:56.0655325Z R05 REAL_PASS, 06:05:56.0681650Z R05 fixture2 REAP. All ten libtest parents returned ok, but `D02_REAL_ETCD_GATE_FAIL MISSING_CHILD_REAP` at 06:06:09.6823257Z correctly failed the job. This is a deterministic ordering defect in F3 test code, **not** an external acquisition error or a parser flaw. | §3.2 move parent marker after both checked finishes, retain validator unchanged. §4.3 focused R05 receipt order discriminator. |
| F3-R03 / narrow unfinished assertion closure | `tests.rs:5818–5899` F3-U04f leaves several existing prescribed negative lifecycle and no-write assertions unexecuted (the reserved-name comment precedes finish, not the competing mutations; `before`, `txns`, `sha` discarded). It also lacks the actual cap fixture. `catalog_etcd.rs:439–459` constructs a fresh `RoutingTopology::new(16)` in the route helper, not the admitted metadata value; R02/R08 calls therefore cannot themselves prove catalog-retained routing. R02 held/current schema/name/receipt checks and R08's actual returned receipts and replay inventory are partially omitted (some raw bytes compared, but returned metadata/receipts not fully compared as F3 prescribed). | §§4.1–4.2 and 4.4 explicitly close these test discriminators using the existing fixtures and exact expected values. No new R parent/child or architecture. |
| F3-R04 / qualification evidence, blocker | F3 Q3 correctly withheld. F3 `qa-routing-and-ci.md` identifies the synthetic classifier head as F3 START `546e9152…`, not TESTED_F3/current head. The fresh hosted run did execute on F3 but failed the required real gate. F3 evidence is not final D02 acceptance. | §5–7 close all source and test work before Q3, exact new tested/final synthetic merge identities, actual complete real roster and hosted required gate; supersede coarse historical reports rather than editing them. |

**Review disposition:** `D02_F3_NARROW_CORRECTION_AND_QUALIFICATION_REQUIRED`. All other F2 production changes and F3 test/harness design accepted for preservation. Do not infer that every possible state is proved; this plan specifies the actual remaining counterexamples, not an open-ended test rewrite. In particular, the checked reap helper and log validator are functioning as intended; leave both intact. The ONLY approved production difference is the schema-version exhaustion classification. Any additional product defect is a scoped HARD STOP under M19.

### 1.3 Exact allowlist and boundaries

The following paths are the entire permitted F4 delta vs admitted START:

```text
crates/quervant-distributed/src/catalog/types.rs
crates/quervant-distributed/src/catalog/tests.rs
crates/quervant-distributed/tests/catalog_contract.rs
crates/quervant-distributed/tests/catalog_etcd.rs
docs/pr-artifacts/d02-catalog-topology/f4/*.md
```

`types.rs`: only the body of `SchemaVersion::checked_next` and its doc comment as specified; all other production files byte-identical. `catalog/tests.rs`: the narrowly described U04f closure and cap fixture. `catalog_contract.rs`: exact typed boundary assertions in existing identity test. `catalog_etcd.rs`: only R02, R05, R08 and their private shared route/read assertion helpers/imports as specified. No edits to `fixture.rs`, `pki.rs`, runner, installer, QA tests, workflows, `check_gate.py`, `classify.py`, `protoc-path.py`, product `store.rs`, codec, etcd adapter, KV trait, core, ObjectStore, D01, manifests/locks, toolchain, benchmarks or unrelated docs. Prior F1/F2/F3 artifacts frozen; add new evidence, do not rewrite historical records. D02 normative docs already specify the correct exhaustion behavior; this is a conformance fix, not a new contract. If a truly conflicting normative requirement is discovered STOP M19. No PR merge/ready conversion, release, D03, HA, placement, fencing, provisioning or index-set authorization.

### 1.4 Correctness contract, boundary and impact

| Invariant | Positive discriminator | Adversarial discriminator |
|---|---|---|
| I1 raw version admission vs exhaustion | public `new(1)`, `new(1024)` valid, 1023 successor 1024, successful replacement at 1023 commits exactly one new immutable schema | `new(0/1025/MAX)` stays `InvalidInput`; valid 1024 successor and valid changed schema at current cap return exactly `LimitExceeded`, never corrupt/invalid-input/ambiguous success, no Txn, no new schema or receipt |
| I2 mutation semantics and error precedence | valid replay at cap succeeds with identical receipt, valid finish from Deleting removes only bound name | stale before lifecycle; lifecycle and canonical no-op checks before exhaustion; reserved name conflict, illegal transitions never mutate; cap rejection preserves full snapshot and never reads schema1025 |
| I3 real child acceptance | R05 actual two ready/reaped fixtures and then one PASS; all other parents keep existing exact roster | hosted validator rejects early marker/missing child; no weakened parser/ignored gate; no PASS from a failed cleanup |
| I4 routing/identity and held views | real metadata actual routing count16/tag1/version1 and literal routes before/after rename/schema/delete/recreate/restart; public pinned schema/receipt data exact | reconstructed independent topology is not evidence of stored topology, wrong ID/version/history/name/schema or replay write fails test |
| I5 final qualification provenance | exact frozen tested tree, two disjoint instrumented invocations, valid same-profile coverage, current FULL classification, all selected hosted checks + rust pass | no stale-head evidence, no premature terminal group, no skip or partial pass, no hidden repeat/retry |

Impact: `SchemaVersion::new`, `checked_next`, persisted schema/receipt decode, public `replace_schema`, historical replay, error formatting. Only successor changes; raw invalid inputs still `InvalidInput`, persisted invalid version still `CorruptMetadata` through existing codec, no new status code, no schema/tag bytes or max change. Store already performs the correct ordering and uses `?`; do not edit it. Catalog operations remain atomic via the existing transaction path. Exhaustion is pre-submission, not a transport/partial-write case; cancellation/uncertain post-send behavior remains as qualified by F3, not redesigned. R05 marker is test reporting only; no production behavior or QA routing change. F3 exact transaction and actual corruption oracles remain regression coverage. No new fuzz/property framework is justified for these finite boundary states. Residual risk: actual 1024-version synthetic unit state proves successor and admission, not a migration/recovery/retention policy. D03+ own quorum/placement/fencing; D14 owns DR. No production workload/performance claim.

## 2. P0 — synchronize, prove identities and prepare environment

From the actual repo root. First inspect and record `git status --porcelain=v1 --untracked-files=all`. If any tracked/staged/unknown untracked change, M01 global STOP before switch/fetch-dependent work; only exception M02 below is the exact prior foreign file. Fetch/read-only identity check permitted. Then:

```bash
set -euo pipefail
git fetch origin main dev/distributed-d02-catalog-topology
git switch dev/distributed-d02-catalog-topology
git merge --ff-only origin/dev/distributed-d02-catalog-topology
BASE=$(git rev-parse origin/main)
START=$(git rev-parse HEAD)
START_TREE=$(git rev-parse 'HEAD^{tree}')
git merge-base --is-ancestor "$BASE" "$START"
git ls-remote origin refs/heads/dev/distributed-d02-catalog-topology
gh pr view 149 --json number,state,isDraft,headRefName,headRefOid,baseRefName,baseRefOid,mergeCommit
git diff --name-status --no-renames 660fac4a258f5fd01d4a9178a617bf74395939ab "$START" --
```

Require BASE and START above, or only exact evidence-only continuation admitted by M03. Verify `TESTED_F3` tree and seven artifact paths. Verify F2 -> START product byte identity and protected path inventory. If unknown branch update, merge, base change, concurrent source or changed PR state M01/M19. No restore/overwrite. Recheck before commit/push.

Prior tolerated unrelated untracked file `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`, SHA256 `c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`, only if genuinely untracked and byte-identical, record hash/status, never modify/stage. Do not presume it still exists. Any other dirty content is M01.

Create absolute unique owned evidence directory **outside** repository (`EVIDENCE=$(mktemp -d "${TMPDIR:-/tmp}/quervant-d02-f4.XXXXXX")`; export; preserve logs for review). Record disk/tool availability. Capture previous failed job log, not just screenshot or status:

```bash
gh run view 47487051265 --json headSha,status,conclusion,jobs,url > "$EVIDENCE/f3-hosted-status.json"
gh run view 47487051265 --job 145571066799 --log > "$EVIDENCE/f3-etcd-hosted.log"
# Preserve failure lines and R05 READY/REAP/PASS order in sanitized evidence.
rustc -vV; cargo --version; rustup show active-toolchain
cargo llvm-cov --version
python3 tests/toolchain/check_policy.py
cargo fetch --locked
EXPECTED_PROTOC=$(python3 tests/etcd/protoc-path.py)
if [[ -n ${PROTOC:-} ]]; then
  test "$(realpath "$PROTOC")" = "$(realpath "$EXPECTED_PROTOC")"
fi
export PROTOC="$EXPECTED_PROTOC"
test "$("$PROTOC" --version)" = 'libprotoc 31.1'
```

Required toolchain Rust/Cargo 1.98.1, cargo-llvm-cov 0.9.1 (inspect actual help for documented merge flags), Linux x86_64, pinned etcd-client =0.20.0 raw-channel unchanged, pinned vendored protoc 3.2.0. Capture dependency graph for `quervant-core` default/all-features, `quervant-objectstore` default/all-features, `quervant-distributed` all-features with `cargo tree --locked -p <package> [--all-features]` in separate files; compare identically after change (only normalize actual absolute checkout prefix if needed, never omit packages/features). Preserve manifests/locks. No dependency upgrades. Check actual graph and expected package selection. No separate different Distributed feature regime (manifest has no `[features]`); verify unchanged.

Prepare real fixture once for focused and terminal runs, not a real acceptance campaign yet. Use existing exact installer, in owned precreated empty directory, fixed official archive and verified SHA/size/version:

```bash
mkdir "$EVIDENCE/fixture"
bash tests/etcd/install-fixture.sh "$EVIDENCE/fixture" | tee "$EVIDENCE/install.log"
export QUERVANT_D02_ETCD_BIN="$EVIDENCE/fixture/etcd-v3.6.17-linux-amd64/etcd"
export QUERVANT_D02_ETCDCTL_BIN="$EVIDENCE/fixture/etcd-v3.6.17-linux-amd64/etcdctl"
export QUERVANT_D02_REAL_ETCD=1
export CARGO_TERM_COLOR=never
test -x "$QUERVANT_D02_ETCD_BIN"; test -x "$QUERVANT_D02_ETCDCTL_BIN"
"$QUERVANT_D02_ETCD_BIN" --version
"$QUERVANT_D02_ETCDCTL_BIN" version
```

Verify installer actual paths, archive SHA `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`, size 25,282,039 bytes, release 3.6.17; use literal extracted paths and no PATH fallback. If prerequisites unavailable classify M05/M06/M09, continue safe independent pure work, no fake fixture or alternate compiler. For hosted access unavailable after baseline established M11. Do not run previous failed hosted gate again just to reproduce: actual log proves failure and source proves deterministic order; the fresh final candidate will get its own run.

**P1 correctness admission before production edit:** document I1–I5 -> F4-U/F4-R/Q/H oracles; verify exact call sites and original test contracts, actual R05 order. Record counterexamples: old cap returns wrong typed error; changing constructor instead would break invalid raw value contract; raising cap changes persisted admission; `LimitExceeded` from different earlier guard doesn't prove cap; fabricated parent PASS before second reap is rejected even with ten libtest successes; route helper built from fresh count doesn't test persisted topology. Record the decision to preserve raw constructor and correct successor; no outstanding architectural choice. Use §8 if any conflict or new issue. Do not start terminal tests at this stage.

## 3. P2 — exact implementation changes

### 3.1 F3-R01: narrow successor correction (only production change)

In `crates/quervant-distributed/src/catalog/types.rs`, `impl SchemaVersion`, replace only `checked_next` as follows. Leave `MAX_SCHEMA_VERSION=1024`, `new`, raw parse/decode and `INITIAL` unchanged:

```rust
/// Checked successor, returning `LimitExceeded` at the operational cap.
pub fn checked_next(self) -> CatalogResult<Self> {
    let next = self.0.checked_add(1).ok_or(CatalogError::LimitExceeded)?;
    if next > MAX_SCHEMA_VERSION {
        return Err(CatalogError::LimitExceeded);
    }
    Ok(Self(next))
}
```

`self` can only contain a validated positive version through safe constructors; `next` is positive, checked against cap before constructing. Do not map `new` errors globally, modify `CatalogVersion::checked_next`, add a new error, saturation/wrap/clamping, broaden constructor acceptance, change codec, or alter `store.rs`. On valid replacement at cap the existing store returns via `?` before reading a next schema key or constructing/submitting a transaction; previous entry/lifecycle/no-op and replay semantics unchanged. Direct raw `new(1025)` remains `InvalidInput`; persisted codec's existing mapping remains unchanged. No other production change authorized.

Implement F4-U01/U02 before this edit (red proof); run only focused contract and cap tests on unchanged production, expect precise `InvalidInput` vs `LimitExceeded` mismatch. Preserve actual red log, not synthetic failure. If instead fails for a different guard inspect fixture and correct only prescribed setup (M07); if actual prior source already passes, reconcile identities M03/M19, no redundant change. Then apply above exact patch and focused green verification. No other code design.

### 3.2 F3-R02: real acceptance marker order

In `tests/catalog_etcd.rs`, existing `d02_r05_receipts_replay_exactly_and_detect_changed_commands` final three statements (reviewed 1413–1415) must be exactly this order:

```rust
fx.finish().await;
fx2.finish().await;
fixture::emit_parent_pass("R05");
```

Do not emit PASS in fixture helper, Drop, error/fallback or before both awaited checked completions. Preserve all R05 assertions, independent concurrent client behavior, two fixture ordinals and actual checked shutdown. No extra marker, no new parent/fixture. Do not change `tests/etcd/run.sh` or validator; it correctly rejects the old source. No parser tolerance for reordered markers. Existing `F-QA03/F-QA05` remain unchanged. Inspect every parent final marker placement read-only (other nine already checked; R06 after all ten, R09 after four, R08/R10 after restart finish). If any additional actual marker ordering defect found, M19 rather than general rewrite; expected correction only R05. Run focused R05, verify exact order per §4.3. The failed hosted job's actual log is sufficient negative baseline evidence for this deterministic ordering defect; no need to re-execute all parents on broken source.

## 4. P3 — exact remaining tests and meaningful real acceptance oracles

Preserve the F3 implementation of literal transaction vectors and independent MVCC fake, real `RawClient`/checked child fixture, negative TLS/RBAC, exact 10 parents and 25 child runs, all other adequately executed F3 assertions. Scope is the following finite residual rows. Do not add alternative product hooks, mock backends, fixtures/parents or extra logging framework. Label failures by exact case ID and sanitized metadata. The test code must exercise actual production public or crate-private methods already available, not a duplicate domain algorithm.

### 4.1 F4-U01: public boundaries; F4-U02: exact cap discriminator and final legal version

In `tests/catalog_contract.rs::contract_identities_are_typed_and_validated`, import existing `CatalogError` from catalog. Replace weak schema-version `is_err()` assertions with exact enums; preserve other assertions. Require:

| Call | Exact expected result |
|---|---|
| `SchemaVersion::new(0)`, `new(1025)`, `new(u64::MAX)` | `Err(CatalogError::InvalidInput)` |
| `new(1).unwrap().checked_next()` | `Ok(new(2).unwrap())` |
| `new(1023).unwrap().checked_next()` | `Ok(new(1024).unwrap())` |
| `new(1024).unwrap().checked_next()` | `Err(CatalogError::LimitExceeded)` |

Do not add unrelated boundary cases or change public API. Use enum equality or `.unwrap_err()` with exact enum and `get()` for expected positive value. No general `.is_err()` for these rows.

In `src/catalog/tests.rs`, add `d02_f4_u02_schema_version_cap_and_last_replacement` (`#[tokio::test]`) and the private helper below. Keep F3-U04f test and supersede its BLOCKED comment with the exact new test symbol only once the test is implemented; prior historical artifact remains immutable. Do not add a synthetic public builder or modify `MemoryKv`.

**Fixture recipe (test-only):** Use existing `created_alpha()` (`id1`, alpha, A=`simple_schema()`, 16 shards, C1), F3 independent raw constants `F3_META1`, `F3_I1`, `F3_SCHEMA1`, `F3_CORE_A_SHA`, `F3_M`, `F3_NA`, `f3_index_body`, `f3_schema_key`, `body_of`, `qcat`, `hex`, `MemoryKv.seed_versioned`. `body_of` extracts the literal envelope body. Build a fresh synthetic near-limit snapshot at supplied `v ∈ {1023,1024}` as follows; this deliberately avoids 1023 unrelated transactions and does not simulate full history or recovery. Retain original valid schema v1, name binding and op1 receipt. Only the current version and relevant authority metadata are seeded. Use this exact helper (mechanical type import adaptation permitted, not changed semantics):

```rust
async fn f4_schema_cap_fixture(v: u64) -> (Catalog<MemoryKv>, MemoryKv) {
    assert!(v == 1023 || v == 1024);
    let (catalog, kv) = created_alpha().await;
    let mut meta_body = body_of(&hex(F3_META1));
    // cid[0..16], native[16..24], next_index=2[24..32], C[32..40].
    meta_body[32..40].copy_from_slice(&v.to_be_bytes());
    kv.seed_versioned(F3_M.to_vec(), qcat(1, &meta_body), i64::try_from(v + 1).unwrap());
    let sha = hex(F3_CORE_A_SHA);
    kv.seed_versioned(F3_I1.to_vec(), qcat(2, &f3_index_body(1, "alpha", 1, v, v, &sha, 16)), i64::try_from(v).unwrap());
    let mut schema_body = body_of(&hex(F3_SCHEMA1));
    // cid[0..16], id[16..24], version[24..32], descriptor/sha untouched.
    schema_body[24..32].copy_from_slice(&v.to_be_bytes());
    kv.seed_versioned(f3_schema_key(1, v), qcat(4, &schema_body), 1);
    (catalog, kv)
}
```

This independent fixture checksum comes from existing test `qcat` helper and literal core schema bytes, not the production record encoder. Check actual admission before each negative test: `view.catalog_version()==v`, `get_by_id(view,id1)` present, name alpha, lifecycle Creating, `entry_version==v`, `schema_version==v`, `schema_sha==F3_CORE_A_SHA`, exact current schema descriptor `F3_CORE_A`, `get_schema(view,id1,v)` present with exact bytes. Use existing validated type constructors only for actual calls. Expected entry version `EntryVersion::new(v).unwrap()`, free operation `op(0x72)` for replacement (base only op1). Read actual raw snapshot and Txn count. A corrupt/missing name/schema/receipt or stale/lifecycle error is not a cap proof. Do not insert malformed meta `next_index`, set mismatched digest, or fabricate a v1025 key to induce some other guard.

**Required isolated subcases:**

| Row | Action / independently prescribed expected result |
|---|---|
| U02a cap | fresh fixture v1024, use `simple_schema_u64()` (B=`F3_CORE_B`, different canonical bytes). Clear range log after positive admission. `replace_schema(op(0x72),id1,ev1024,&simple_schema_u64())` => exactly `LimitExceeded`. Exact 5 Range specs: latest M, pinned O72 absent, I1, NA, S(1,1024), each dependent `Some(R)` from the view. No read of S(1,1025), no Txn, no receipt O72, no schema1025. `kv.snapshot()` (full bytes/MVCC+revision) and `txn_count()` exactly unchanged. |
| U02b final legal commit | fresh fixture v1023, same B and op72, expected ev1023. `replace_schema` commits once; C1024, entry_version1024, schema_version1024, same ID/name/lifecycle/routing; digest/bytes exactly B; original v1 and v1023 immutable records unchanged, new S1024 version1 and O72 version1. Full expected changed/added key set exactly M,I1,S1024,O72, no deletion; all new/modified rows mod_revision=after revision=before R+1, no lease; M version increments from1024 to1025, I version increments from1023 to1024; new rows create=mod. All other raw map entries unchanged. Check positive receipt fields `operation_id`, command kind3, catalog/entry1024, ID1, alpha, Creating, schema1024/B SHA. Read fresh view and actual current + previous schema, exact bytes and SHA (B/A). |
| U02c replay at cap | on U02b resulting state, fresh handle or existing catalog, exact op72, original expected version1023 and exact B input yields exact saved `MutationReceipt`; same fresh view receipt lookup equals it; no Txn, entire snapshot unchanged. Must not return stale/version-limit because receipt replay precedes state checks. A new op73 replacing B with A at expected ev1024 => `LimitExceeded`, no Txn, no new O73 or S1025, full unchanged. |
| U02d precedence | separate fresh cap v1024 A. New op74, stale expected1023, different B => `StaleEntry`. New op75 expected1024 and exact same canonical A => `InvalidInput` (no-op). Both full unchanged and zero Txn. Optional existing F3 lifecycle rejection covered by U03, do not synthesize cap/lifecycle combination solely to expand testing. |

For U02b independent expected schema bytes: `body_of(&hex(F3_SCHEMA2))` with `[24..32] = 1024u64.to_be_bytes()`, `qcat(4,..)`. For expected meta C1024 mutate the F3_META1 body `[32..40]`; index expected qcat(2,f3_index_body(1,"alpha",1,1024,1024,&hex(F3_CORE_B_SHA),16)); independently check command digest with existing `f3_sha` of `b"quervant-catalog-command-v1\0" || cid16 || [0x72;16] || [3] || 1u64 BE || 1023u64 BE || u32 BE len(F3_CORE_B bytes) || F3_CORE_B bytes`. Expected receipt bytes via `qcat(5,&f3_receipt_body(F3ReceiptSpec{op_byte:0x72,kind:3,digest:&digest,catalog_version:1024,id:1,name:"alpha",lifecycle:1,sv:1024,sha:&hex(F3_CORE_B_SHA)}))`. Compare raw values exactly (not production output as expected). Use actual before map to check unchanged rows and independently prescribed values/metadata for four written keys. Do not duplicate production mutation planner. Use actual RawRecord fields already in tests.rs. Do not run all tests until P5 readiness.

### 4.2 F4-U03: close the rest of F3-U04f

Modify existing `d02_f3_u04f_lifecycle_and_schema_edges` only; remove discarded `before/txns/sha` and inaccurate comment; preserve original direct-finish, stale, delete, replay, unexpectedly-present-v2 guard. Use two fresh sequences, as follows (original op numbers in tests may be retained where no conflict; use exact numbers below in this test for deterministic ledger). After each rejected operation or a labelled group with no writes, compare full `kv.snapshot()` equality and exact `txn_count` equality, not just enum. Fresh valid source and correct expected versions are essential. Explicitly check no receipt for rejected op (full snapshot also proves this). Use valid different B `simple_schema_u64()` or existing `schema_b()` with actual different canonical bytes; use `schema_simple` only where same intended.

Sequence L (fresh created alpha C1/id1, create beta ID2 op0x60 C2, expected beta ev2). Verify raw before and both names. Direct finish alpha op0x61 expected1 => `InvalidLifecycle`. Begin alpha op0x62 expected1 => Deleting, C3/ev3, exact NA retained and full mutation effects already qualified by F3-U01. Take snapshot and count. For each of these fresh ops:

- op0x63 rename alpha expected1 -> free `zeta`: `StaleEntry` (must precede lifecycle).
- op0x64 rename alpha expected3 -> free `zeta`: `InvalidLifecycle`.
- op0x65 replace alpha expected3 with valid B: `InvalidLifecycle`.
- op0x66 begin alpha expected3: `InvalidLifecycle`.
- op0x67 create `alpha` with A/16: `NameConflict`.
- op0x68 rename still-Creating beta ID2 expected2 -> `alpha`: `NameConflict`.

Prove exact name reservation by fresh `get_by_name(alpha)` returns ID1 Deleting, beta still ID2 Creating. Check the group no-write snapshot/count and each error. Finish alpha op0x69 expected3 => Deleted C4/ev4, exactly NA removed, raw changed/new keys M,I1,O69 only; I1, all schemas and receipts retained; beta's records unchanged. Fresh by-name alpha None, get_by_id alpha Deleted. Take snapshot/count. Four distinct new operations op0x6a rename expected4, op0x6b replace expected4 B, op0x6c begin expected4, op0x6d finish expected4 -> all `InvalidLifecycle`, unchanged. Exact replay op0x69 with original expected3 => equals finish receipt, no write/count change. Do not accidentally use op ID from prior command for new denial, no fake lifecycle success. Keep direct finish and stale rejection exact.

Sequence S (fresh created alpha C1). Seed unexpectedly-present v2 under `f3_schema_key(1,2)` with literal `F3_SCHEMA2` version1 as existing test, current index references v1 A. Capture snapshot/count after deliberate seed. `replace_schema(op(0x71),id1,ev1,&simple_schema_u64())` (different from A) -> `CorruptMetadata`, unchanged full snapshot and zero Txn. This is distinct from U02 cap. Use existing raw `seed_versioned`, no product corruption support. All other F3-U04 tests remain unchanged. Remove only the obsolete cap BLOCKED comment and point to new U02; do not retroactively edit F3 report. Source proof that previous comments did not implement these calls is in §1.2.

### 4.3 F4-R05: focused marker order discriminator and retained real replay checks

No new ignored parent. Use the corrected existing R05 function and all its existing assertions, two fixtures. For focused run (not full roster), capture log with pipefail and exact selection:

```bash
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r05_ -- --ignored --test-threads=1 --nocapture --color never \
  2>&1 | tee "$EVIDENCE/f4-r05-focus.log"
```

Use this external **focused log check**, not a new production/runner file, not a substitute for terminal validator. It must verify actual focused output with literal expected roster, separate `READY/REAP`, and PASS last. Run against the exact captured log. Require zero exit and actual one parent success; preserve evidence:

```bash
python3 - "$EVIDENCE/f4-r05-focus.log" <<'PY'
from pathlib import Path
import re, sys
lines = Path(sys.argv[1]).read_text(encoding='utf-8', errors='replace').splitlines()
marks = [line.strip() for line in lines if line.strip().startswith(('D02_CHILD_READY','D02_CHILD_REAP','D02_REAL_PASS'))]
assert len(marks) == 5, marks
ready = {}; reaped = set(); passed = False
for i, line in enumerate(marks):
    m = re.fullmatch(r'D02_CHILD_READY case=R05 fixture=([12]) run=1 pid=([0-9]+) native=([0-9]+) port=([0-9]+) version=3\.6\.17', line)
    if m:
        f,p,n,port = map(int,m.groups()); assert f not in ready and not passed and p>0 and n>0 and 1<=port<=65535
        ready[f] = (p,n); continue
    m = re.fullmatch(r'D02_CHILD_REAP case=R05 fixture=([12]) run=1 pid=([0-9]+) native=([0-9]+)', line)
    if m:
        f,p,n = map(int,m.groups()); assert not passed and f in ready and f not in reaped and ready[f]==(p,n)
        reaped.add(f); continue
    assert line == 'D02_REAL_PASS case=R05' and i==4 and reaped=={1,2} and not passed
    passed = True
assert set(ready)==reaped=={1,2} and passed
assert sum(bool(re.fullmatch(r'test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out;.*',x.strip())) for x in lines)==1
print('F4_R05_FOCUS_PASS parents=1 children=2')
PY
```

Do not invoke this focused checker on full hosted logs or change normal `validate_log`; existing `bash tests/etcd/run.sh` remains authoritative full selected CI. Run Python without `-O`. If libtest actual pinned progress summary differs only mechanically, M04 permits precise adaptation to actual nontruncated log without dropping count, identities/order or result checks; no broad acceptance. Full validator remains strict 10/25. Existing R05 checked actual whole-receipt equality before/after name reuse and one allocation for same-op race; preserve. Actual R05 success + marker check required before terminal readiness. Do not retry this deterministic order defect as flaky or external.

### 4.4 F4-R02/R08: bind route/history assertions to admitted metadata and actual public reads

In `catalog_etcd.rs`, use `IndexMetadata` import from `quervant_distributed::catalog`; preserve other imports actually used (remove unused `RoutingTopology` import if no longer used). Replace private route helpers at reviewed lines439–459; no new topology created for the route test. `metadata.routing()` returns actual `RoutingTopology` (Copy), `metadata.cluster_id()`, `metadata.index_id()` existing public getters. Use expected cluster/ID and literal vectors, not production-derived expected shard values:

```rust
fn assert_route_table(metadata: &IndexMetadata, cid: ClusterId, index: IndexId) {
    assert_eq!(metadata.cluster_id(), cid);
    assert_eq!(metadata.index_id(), index);
    let topology = metadata.routing();
    assert_eq!(topology.shard_count(), 16);
    assert_eq!(topology.hash_tag(), 1);
    assert_eq!(topology.routing_version(), 1);
    let long = "x".repeat(1024);
    for (key, expected) in [("a",10u32),("abc",10),("quervant",8),("A",9),(" a ",12),("\u{00e9}",3),("e\u{0301}",2),(long.as_str(),0)] {
        let document = DocumentKey::new(key).unwrap();
        let shard = topology.route(cid, index, &document);
        assert_eq!(shard.shard(), expected, "literal route for {key:?}");
        assert_eq!(shard.cluster(), cid);
        assert_eq!(shard.index(), index);
    }
}
```

Use exact actual getter names in pinned types; these are the names in current `types.rs`; M04 mechanical syntax only. If compile requires type conversion use exact existing types, not alternative semantics. A single test helper may compare `CatalogEntry` against expected `IndexMetadata` fields and `SchemaDescriptor`; no duplicate production codec. Pass `entry.metadata()` at **each** existing and new routing check. Replace fresh-topology cross-index test with actual ID1 and ID2 obtained from `get_by_id` on same admitted view, use their own `routing().route(cid,expected_id,&document)`; both shard number 8, qualified values unequal, each actual table checked. For R02 retain all existing raw `assert_delta`, independent body parsers, digest tests, names, operations, and exact child roster. For actual schema/receipt comparison use typed `CatalogEntry::schema()` and `get_schema`/`get_receipt` existing APIs; expected canonical A/B descriptors already built in test and verified by independent F3 vectors/core parity. Check bytes + SHA + `to_schema()==schema_a()/schema_b()` as applicable, not only `is_some` or unequal bytes. Do not use a current latest view in place of a retained historical view. No new real process or unrelated refactor.

**R02 exact checkpoints (use existing variables/op numbering and actual stage views; add missing checks within existing parent):**

| Stage | Required public result on actual pinned view, alongside existing raw delta checks |
|---|---|
| C1, V1 retained | `alpha` resolves ID1, Creating ev1 sv1, actual entry.schema and get_schema(1,1) exact A/hash/reconstructed A, get_receipt(op1)==`created`; run actual metadata route table. |
| C2 | beta create save receipt `beta` (ID2,C2); fresh V2 lookup ID1/ID2, same key `quervant` both shard8, different qualified IDs from real metadata. Raw meta C2 next3. V1 beta absent. |
| C3 V3 | alpha absent on V3, gamma ID1 Creating ev3 sv1 A; actual route table; V1 still alpha ID1/A and gamma absent, original op1 receipt exact. Raw meta C3 next3. |
| C4 V4 | ID1/gamma Creating ev4 sv2 B, actual metadata table, `get_schema(V4,id1,1)` A, `get_schema(V4,id1,2)` B; held V1 current A, v2 absent, receipt op1 unchanged; save full raw records S1/S2 after replacement. Raw meta C4 next3. |
| C5 V5 | `gamma` still resolves ID1 DeletingUnprovisioned ev5 sv2 B; route actual metadata unchanged. Existing rejected create op6 exact NameConflict; unchanged raw snapshot; raw meta C5 next3. |
| C6 V6 | save `finished` receipt op7 (C6, Deleted), gamma absent by name, ID1 Deleted ev6 sv2 B; both schema versions retained; actual metadata route table; complete S1/S2 RawRecord equality to saved post-replace records; raw meta C6 next3. |
| C7 V7 | `recreated` op8 ID3,C7, gamma resolves ID3 Creating ev7 sv1 A; actual ID3 route table; ID1 tombstone and both history descriptors unchanged, route actual tombstone metadata; V1 still alpha ID1 Creating ev1/A and gamma/beta absent; V1 op1 exact original receipt. Raw meta C7 next4; exact raw full inventory = preserved existing literal `assert_delta` chain, no non-catalog keys. |

At every positive checkpoint verify correct C/next from independent `meta_fields` on already captured raw snapshot (not next guessed from op number), actual metadata field equality and routing, no extra writes. At final fresh V7 verify `get_receipt` for ops `[1,2,3,4,5,7,8]` equals saved returned receipts `[created,beta,renamed,replaced,begun,finished,recreated]` and op6 absent; compare raw parser fields (kind/C/id/name/lifecycle/schema version/SHA/digest) to the explicit stage values and receipt getters where available, preserve independent digest checks (add omitted beta/recreate create digest if necessary using existing `assert_receipt_digest` + `create_cmd_body` with actual A). Existing F3 independent full vectors provide byte-level negative discriminator. Use actual `RawRecord` equality for immutable schemas across tombstone, not just contains. All of these are read-only assertions in existing fixture, no additional product mutations. Existing final `InvalidLifecycle` check retained.

**R08 exact checkpoints:** retain actual raw snapshots, native identity, checked reap/restart, auth checks, held view and receipt raw byte comparisons. Save actual typed successful receipts `[create,rename,replace,gamma,begun,finished]` (clone or borrow as needed; do not consume `create` needed for replay). Before crash (C6) use `view_before`: ID1 Creating beta ev3 sv2 `schema_b`, ID2 Deleted gamma ev6 sv1 `schema_simple`; exact current entry schema bytes + hashes, old ID1 schema v1 `schema_simple`, current ID1 v2 B, ID2 v1 simple; actual routing table for both IDs. Save exact values and compare after restart using both held `view_before` and fresh admitted view. For every op1..6, `get_receipt` at both views equals respective saved typed receipt, raw receipt bytes unchanged (existing full raw snapshot comparison remains). Fresh beta->1, gamma absent; held name/ID unchanged, actual metadata versions exact as above; `v1.to_schema()==schema_simple()` and `v2.to_schema()==schema_b()` and exact canonical bytes/SHA, not merely `assert_ne!`. Both views C6, native ID preserved, fresh query returns identical expected state. Before replay save full raw snapshot; exact create replay equals `create`; after replay compare full raw snapshot **including revision and MVCC**, no change, not only C. Create epsilon op7 ID3, C7 and raw meta `(next=4,C=7)`; assert correct full delta using existing `assert_delta` for M,I3,NE,S(3,1),O7, no deletion. No new root product call or extra fixture. Remove discarded `let _ = finished;` by using receipt. Retain every existing child/receipt assertion.

Use existing helpers and actual public getters; if exact helper signature requires a private reusable `assert_entry_schema` function, implement only a straight assertion of `entry.schema().bytes/sha/to_schema` against passed expected descriptor/core Schema and actual read, no conditional skip. No new contract. Run focused R02 and R08 using same pinned env after these test changes. No full R campaign to obtain focus logs; terminal group verifies all ten/25 using authoritative parser.

## 5. Ordered execution, readiness and cost-aware gate schedule

### 5.1 Exact incremental sequence

1. P0/P1 above. Record actual HEAD/tree, failed hosted log and exact issue closure inventory before source edit.
2. P2a: implement F4-U01/U02 red tests. Execute the existing public identity test and new unit cap test on old successor, capture exact failing error. Fix fixture only under M07 if masked. Apply §3.1; run focused green tests. P2b: R05 ordering fix and focused R05 with marker check (can run independently while resolving typed cap). Do not change validator or ask approval for known fixes.
3. P3: complete F4-U03 and R02/R08 actual read/route oracles. Run focused U03, R02, R08. Preserve accepted F3 tests/fixtures. Run focused formatting/Clippy as needed while editing; no complete library or all-target tests before readiness. If compiler/test reveals exact planned defect, M08 narrow correction only; unforeseen semantic issue M19. Do not repeat full acceptance after each edit. No test-body deletion or broad rewrite.
4. P4: source-level review of exact changes, closure ledger, proof of intended cap guard and marker order, check allowed paths and unchanged manifests/core/D01/QA. Verify both focused positive/negative cap tests and actual real tests pass at current source. Do not claim acceptance from only F3 prior counts. Correct only exact prescribed work. Freeze one candidate after all readiness conditions satisfied, then terminal Q1–Q5 and evidence delivery. No preliminary terminal coverage campaign on known incomplete source.

Focused commands from root with verified `PROTOC` and real fixture env; use exact test filter, check actual one nonzero execution each. For red commands intentionally expect failure; save exit status outside pipe and never treat arbitrary failures as expected. For green commands `set -euo pipefail`:

```bash
cargo test --locked -p quervant-distributed --test catalog_contract contract_identities_are_typed_and_validated -- --exact
cargo test --locked -p quervant-distributed --lib d02_f4_u02_schema_version_cap_and_last_replacement
cargo test --locked -p quervant-distributed --lib d02_f3_u04f_lifecycle_and_schema_edges
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r02_ -- --ignored --test-threads=1 --nocapture --color never
# R05 exact command and focus log check §4.3
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r08_ -- --ignored --test-threads=1 --nocapture --color never
```

Retain full logs with exact candidate/diff identity, command flags, outcome/exit status, actual test names and child roster. When relevant source changes after a focused gate, rerun only affected focus before freeze. A combined explicit filter yielding exact intended tests is permitted M04 only if selection demonstrated; no full sweep as focus substitute. Real R02 expects one child, R05 two, R08 two runs same fixture, PID changed/native+port same and prior reap. Each parent PASS after expected reaps. F3 other focused cases preserved and exercised terminal; do not rerun every unchanged case as focused work.

### 5.2 Mandatory terminal readiness predicate (all must be true)

- P0 exact identity/protected path and prerequisite admission; no unresolved M19/required missing work.
- Exact production method change, F4-U01/U02/U03 and R02/R05/R08 corrections complete, actual focused tests passed (red discriminator preserved). Each R05 actual order check passed; no change to runner/fixture/CI. Cap and lifecycle cases exercise correct guard and full state/call-count preservation. F3 previously blocked U04f now complete. F3 independent vectors and other tests intact. All required assertions and documentation/evidence inventory closed; no known missing mandatory case, fake success, unexpected ignore or broad acceptable enum. No stale Q5 identity assumption.
- All actual verification inputs stable. Commit only explicit allowlisted source/test paths; `TESTED_F4=$(git rev-parse HEAD)` and `TESTED_TREE=$(git rev-parse 'HEAD^{tree}')`; tracked diff clean; only exact allowed foreign untracked path if present. Record hash, complete delta and git status. Source/test/manifest/runner/toolchain/feature changes invalidate dependent gates; if any after freeze, re-freeze and rerun affected mandatory group per policy. Do not call a dirty candidate tested.
- Real binary/PKI generation, pinned toolchain, coverage tool, bounded loopback topology and external evidence path available. Full log capture set up. If false, continue focused work or scoped blocker. Do not run terminal merely to record progress. Do not manufacture PASS from an unexecuted row.

### 5.3 Gate schedule and ownership

| Gate | Class / timing | Invocation / acceptance | Invalidation / disposition |
|---|---|---|---|
| P0/P1 | baseline/prerequisite | §2 exact remote/source/graph/toolchain/fixture and actual failed hosted logs; correctness map | any identity/inputs change -> revalidate; unknown -> STOP; external service missing blocks dependent work only |
| F-U/F-R | focused/incremental | §5.1 exact selected tests and red/green, one actual selected parent, actual ready/reap and typed oracle | rerun affected focused case after relevant edit; failed intended guard -> correct only per matrix; no local full sweep |
| Q1 | cheap terminal after §5.2 fixed SHA | §6.1 source scope, toolchain/deps graph, exact cap correction | unexpected paths/graph -> STOP; source change -> re-freeze |
| Q2 | terminal static and relevant QA | §6.2 fmt, affected Clippy/docs, shell syntax, QA contract 102 | source or QA changes invalidate corresponding gates; no lint bypass |
| Q3 | terminal affected package + owning real topology | §6.3 two disjoint merged coverage executions on one immutable profile group, actual R01–R10 25 child roster, >=85% Distributed line floor | if source/test change invalidates final group, rerun affected group on new freeze; preserve failed logs; no substitute, no redundant ordinary suite |
| Q4 | terminal evidence/source audit | §6.4 exact per-subcase closure, actual log and profile inventory | missing proof -> BLOCKED or narrow correction per matrix; never green by count alone |
| Q5 | cheap terminal routing proof | §6.5 actual full BASE->TESTED and BASE->FINAL synthetic merge verified; FULL/OTHER_PATHS | repeat after evidence-only final; wrong fixture -> M14; no scope forcing |
| H1/H2/H3 | hosted broad only | §7 actual current run full roster including real etcd and aggregator | only current exact head/base/merge; failures block acceptance; M16 external failed-job retry at most once |

All local gates required by owning D02 policy; CI owns broad workspace default and all-feature regression, RustFS, benchmark adapter and Python checks, not duplicated locally. No local performance/release/real multi-member/DR gate: N/A outside D02. Old F3 local focus is prior evidence only; preserve, do not substitute for final merged group. The independent review and actual hosted pass remain required; no merge authorization.

## 6. Terminal verification (only after readiness)

All commands execute from the verified repository root on fixed `TESTED_F4` / `TESTED_TREE`. Record UTC times, commands/flags, exit statuses, SHA/tree, actual test inventory, tool/fixture versions and full logs in the owned external evidence directory. `set -euo pipefail`; no ignored nonzero exit. Do not commit raw logs, profiles, PKI or binaries. Use the identical pinned feature/topology configuration throughout. These are task-specific gates derived from the authoring guide and existing QA policy; the executor does not need to design a test schedule.

### 6.1 Q1 — exact scope, toolchain and graph invariance

```bash
rustc -vV; cargo --version; rustup show active-toolchain
python3 tests/toolchain/check_policy.py
EXPECTED_PROTOC=$(python3 tests/etcd/protoc-path.py)
test "$(realpath "$PROTOC")" = "$(realpath "$EXPECTED_PROTOC")"
test "$("$PROTOC" --version)" = 'libprotoc 31.1'
git diff --check "$BASE" "$TESTED_F4" --
git diff --name-status --no-renames "$START" "$TESTED_F4" --
git diff --name-status --no-renames "$BASE" "$TESTED_F4" --
git diff "$START" "$TESTED_F4" -- crates/quervant-distributed/src/catalog/types.rs
```

Verify complete changed-path set against §1.3, not a partial expected-files filter. Verify exact single production successor diff; no other public/domain behavior modification. All manifest/lock inputs including benchmark adapter locks, pinned toolchain, workflows, QA routing, etcd runner/installer/fixture/PKI and prior artifacts byte-identical to START. Core, ObjectStore and D01 remain unchanged vs BASE. Repeat P0 cargo tree commands with identical flags, compare actual normalized outputs (`cmp`), no dependency/feature graph drift. No unapproved manifest/lock change. Verify no tracked/staged dirt and only allowed foreign untracked file; record actual source hashes. Any unrelated diff or unexpected graph -> M19, do not reset others' work. Actual prior F3 scope evidence used the wrong head; do not reuse it.

### 6.2 Q2 — affected static checks and relevant QA infrastructure

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
bash -n tests/etcd/install-fixture.sh
bash -n tests/etcd/run.sh
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
```

Expected QA registrations 102 (unchanged from F3), no omitted/failed/skipped acceptance. Compare actual inventory. If actual discrepancy inspect source/identity, never adjust count to conceal missing test. No new lint suppression or threshold change. Distributed manifest has no distinct package feature regime; all features covers package behavior, hosted workspace tests retain distinct workspace default/all-features. Existing RustFS, adapters and benchmark/Python gates are hosted-owned only. No full local workspace sweep, local RustFS, or redundant ordinary package test run.

### 6.3 Q3 — one complete merged affected-package coverage group including real etcd

Use the unique fresh owned target/profile path and exact verified fixture binaries prepared P0. This group executes all affected package tests including D01 existing real RPC children in ordinary integration tests, and the D02 real etcd parent suite separately because it is intentionally ignored in ordinary selection. The two invocations are disjoint acceptance selections with same source/profiles. This is the **single** terminal group, not two full campaigns. Inspect pinned cargo-llvm-cov 0.9.1 help before starting; use documented merged `--no-report` semantics. No cleaning between invocations. Never delete user/shared targets. Do not run Q3 until §5.2 all true. Use exactly:

```bash
set -euo pipefail
export CARGO_TERM_COLOR=never
export CARGO_TARGET_DIR="$EVIDENCE/coverage-target-f4"
export QUERVANT_D02_ETCD_BIN="$EVIDENCE/fixture/etcd-v3.6.17-linux-amd64/etcd"
export QUERVANT_D02_ETCDCTL_BIN="$EVIDENCE/fixture/etcd-v3.6.17-linux-amd64/etcdctl"
export QUERVANT_D02_REAL_ETCD=1
# PROTOC already verified/exported in P0/Q1; do not change it.
cargo llvm-cov --version
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report \
  2>&1 | tee "$EVIDENCE/f4-ordinary-coverage.log"
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd \
  --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never \
  2>&1 | tee "$EVIDENCE/f4-real-coverage.log"
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash "$EVIDENCE/f4-real-coverage.log" \
  | tee "$EVIDENCE/f4-roster.log"
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/f4-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/f4-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/f4-coverage-lines.json"
```

Before `clean --workspace`, establish actual resolved coverage/target/profile locations are uniquely owned by this candidate; if not proven M13 STOP affected group. Preserve exact resolved location/help receipts. Mechanical equivalent flags only under M04 with documented equivalent semantics; don't improvise profile manipulation. No reuse of earlier F3/F2 profiles. Both test executions and the validator must actually return zero. Ordinary selection: current 201 F3 lib registrations plus new F4-U02 (expect 202 if one new test), existing U04f and contract identity test enhanced without count change; catalog_contract6, rpc_contract17, rpc_process32 plus one existing ignored child entry, catalog_etcd registers exactly ten ignored parents and executes zero in ordinary run. Actual inventory checked against source and logs, not a fabricated count. Explicit real selection executes exactly R01–R10, ten pass, zero fail/ignored/filtered, exact 25 READY and 25 REAP with 10 REAL_PASS after actual waits; independent unchanged validator emits `D02_REAL_ETCD_GATE_PASS parents=10 children=25`. Verify R05 order in full log too. The fixture process code/marker ordering is validated by source and actual output; no fake receipt. Coverage authoritative `check_coverage.py` floor >=85% Distributed line coverage, integer covered/total and actual percentage; inspect changed production successor branch and actual real adapter/store profile evidence. Do not report aggregate test-containing lines as pure production-only; no exclusions. Existing D01 actual child profiles retained; prove they executed (don't directly run ignored child as acceptance). Real etcd external executable is not a Rust coverage target. If coverage fails/missing profiles follow M13; no separate whole ordinary package or full real suite after equivalent Q3. If new source required, freeze and rerun affected required terminal group only when invalidated. Preserve all failed logs. Reports are report-only, no new tests. No `--ignore-run-fail`, substitute mocks or lowered floors.

### 6.4 Q4 — final correctness/evidence audit, not a second suite

Verify actual diff and tests against I1–I5. Explicitly trace F3-R01..04 to source anchors and executed cases, including F4-U02a–d, U03 each exact lifecycle error/no-write and F4-R05/R02/R08 stage/read/route/replay assertions. Check cap error was not masked by earlier preconditions; constructor invalid-input remains; final legal write and replay have actual committed receipt/history and raw checks; marker after both awaits; actual 10/25 order; route uses admitted metadata, not constructed fresh topology; schema history and receipt typed equality; no hidden changed production path. Prior F3 test/harness work preserved; no duplicate test families or reopened unrelated design. Verify Q3 exact logs and profile provenance, final integer line floor. Record F3-U04f formerly BLOCKED subcase now executed PASS, only on actual evidence. Keep previous F3 reports as historical facts, do not alter their statuses retroactively. If a source/test/qualification input changes, re-freeze/re-run affected gates as required. If any concrete new issue cannot be resolved by prescribed fix, M19. No repeat merely to gather truncated log; recover actual existing evidence first. A source audit, 100% coverage, or ten names is not a replacement for actual passing assertions.

### 6.5 Q5 — whole PR classifier proof with exact tested and final identities

The whole PR remains `FULL` (`OTHER_PATHS`) because of original D02 delta, not F4 alone. Keep four scopes and all existing job rules. For `HEAD_TO_CLASSIFY=$TESTED_F4`, create a unique owned detached synthetic merge fixture with exact tree and ordered parents `[BASE, HEAD_TO_CLASSIFY]`, run the actual classifier against it, then remove only that owned worktree (never checkout/push synthetic merge). Use exact event schema; verify actual BASE/HEAD/ref/tree before execution. Use same block once for `TESTED_F4` and after evidence-only final commit for `FINAL_F4`, distinct label/worktree/output:

```bash
# Set LABEL=tested, HEAD_TO_CLASSIFY="$TESTED_F4"; later LABEL=final, HEAD_TO_CLASSIFY="$FINAL_F4".
TREE=$(git rev-parse "$HEAD_TO_CLASSIFY^{tree}")
FIXTURE=$(git -c commit.gpgsign=false -c user.name='D02 F4 QA' -c user.email='qa@example.invalid' \
  commit-tree "$TREE" -p "$BASE" -p "$HEAD_TO_CLASSIFY" -m 'D02 F4 QA routing fixture')
MERGE_FIXTURE_WT="$EVIDENCE/merge-fixture-$LABEL"
git worktree add --detach "$MERGE_FIXTURE_WT" "$FIXTURE"
python3 - "$BASE" "$HEAD_TO_CLASSIFY" "$EVIDENCE/f4-$LABEL-event.json" <<'PY'
import json,sys
base,head,out=sys.argv[1:]
with open(out,'w',encoding='utf-8') as f:
    json.dump({'pull_request':{'base':{'ref':'main','sha':base},'head':{'ref':'dev/distributed-d02-catalog-topology','sha':head}}},f)
PY
git show --no-patch --format='%H %T %P' "$FIXTURE"
python3 "$MERGE_FIXTURE_WT/tests/qa/classify.py" --root "$MERGE_FIXTURE_WT" \
  --event-name pull_request --event-path "$EVIDENCE/f4-$LABEL-event.json" \
  --expected-head "$FIXTURE" --github-output "$EVIDENCE/f4-$LABEL-scope.out"
git worktree remove "$MERGE_FIXTURE_WT"
```

Prove fixture tree equals actual tested/final tree, ordered parents exact, actual classifier exit0, output scope FULL, reason OTHER_PATHS, entire BASE->head name-status delta and docs/diff checks. Verify actual result, do not copy old Q5 with `START` as candidate. Record actual paths/counts. If fixture malformed solely known event identity fix M14, not classifier changes. Conservative FULL is correct and not grounds to locally duplicate broad CI. If missing/skipped selected job or altered aggregator admission M15 STOP. No scope override.

## 7. Deliver and qualify on existing PR

### Q6 — source/evidence identity and delivery

Create `docs/pr-artifacts/d02-catalog-topology/f4/` for this exact plan and truthful evidence only. P4 source commit `TESTED_F4` contains all product/test corrections. After successful local Q1–Q5, commit final evidence-only Markdown updates. `FINAL_F4=$(git rev-parse HEAD)`; verify `git diff --name-status --no-renames "$TESTED_F4" "$FINAL_F4" --` contains only f4 Markdown evidence, no source/test/config/manifest/build/contract change. Record full tested/final SHAs and trees. Re-run Q5 final cheap proof. If any relevant input changed do not label evidence-only; re-freeze and qualify. Do not edit earlier artifacts. No progress-only status commit.

Verify actual remote branch head still admitted START (including any admitted evidence-only continuation), main BASE unchanged, PR #149 open and draft. Then normal `git push origin dev/distributed-d02-catalog-topology`; verify remote current head equals FINAL_F4 (`git ls-remote`, `gh pr view 149`). Update existing PR description/comment with exact current local disposition and source/evidence identities; preserve prior relevant context, do not leave stale initial D02 numbers as current results. No duplicate PR, force push, merging, ready conversion or release. If blocked, preserve incomplete status and only push safely authorized partial work if necessary with exact explicit BLOCKED statement; never trigger another premature terminal campaign or mark accepted. Do not ask permission at routine successful stages.

### H1/H2/H3 — canonical hosted qualification

Check actual current PR run using `gh run list --branch dev/distributed-d02-catalog-topology --event pull_request --limit 20 --json databaseId,headSha,status,conclusion,workflowName` and `gh run view <actual-run-id> --json headSha,status,conclusion,jobs,url`. Confirm exact FINAL_F4/base and actual merge checkout parents/tree; hosted source tree must be equivalent to final tree, not previous F3 run. All seven selected jobs required: `scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`, required `rust`. Require each success, scope FULL, no skip/cancel/missing. Read actual etcd job log for pinned official release SHA/version, ten successful parents, correct ordered child receipts and validator pass 10/25; verify R05 actual order. Required aggregator log must contain `QA_GATE_PASS scope=FULL`. No old F3 success/partial counts substituted. F3 `MISSING_CHILD_REAP` is an actual source defect, never eligible for external retry. Current final source failure is classified by §8. For an actual documented external acquisition failure on unchanged exact head/base only M16 one failed-job retry, inspect actual logs, no all-green rerun. If hosted still pending, report `D02_F4_LOCAL_ACCEPTANCE_PASS_CI_PENDING`; do not claim DONE/READY or promise future execution. Record actual later hosted status in existing PR comment/description when observed, not a status-only commit. No local RustFS/workspace/benchmark run to substitute hosted.

### Required evidence artifacts (can consolidate Markdown without omitting fields)

| File | Mandatory contents |
|---|---|
| `DETAILED_FINAL_CLOSURE_PLAN.md` | this approved plan retained byte-identically |
| `preflight.md` | actual BASE/START/tested predecessor tree proof, branch/PR state, exact foreign path exception if present, toolchain/dependency/fixture provenance, full prior hosted failure source/log anchors |
| `correctness-and-traceability.md` | I1–I5, F3-R01..04; exact production diff; public red/green; U02a–d and U03 individual rows actual assertion/result/Txn count/snapshot; R02/R05/R08 actual stage and marker/route/history proof, preserved F3 other subcases; all executed states, not broad family-only pass |
| `commands-and-coverage.md` | exact commands, timestamps/status, full external logs location/hash, stable source/tree, focused test counts, two disjoint coverage invocations, actual integer coverage denominator/numerator, report/profile identity and actual changed source coverage, QA count and graph proof |
| `real-etcd-receipts.md` | full 10 parents/25 actual READY/REAP in chronological order (not grouped away from order), R05 actual PASS after both reaps, checked ownership proof, roster validator actual result, R02/R08 read/route/history and state invariants, actual pinned fixture provenance, no raw secret material |
| `qa-routing-and-ci.md` | exact tested/final complete delta and synthetic merge identity (not START), ordered parents/tree, scope/reason/paths, actual hosted current run/job statuses/log marker and aggregator or explicit pending |
| `decisions.md` | actual matrix triggers, failure classification, evidence, permitted action, remaining blockers. Record F3 scoped M19 now explicitly resolved by exact successor patch; original evidence retained. |

Do not fabricate logs, marker values, coverage counts or pass states. Store actual logs and reports externally (not in repo), preserve failed red and hosted attempts. Update existing PR description/comment with summary (template §9) after actual delivery. No secret or raw credentials in evidence, no new log framework. No source input changes after `TESTED_F4` hidden as evidence. If evidence access/hosted pending blocks completion, record exact state.

## 8. Binding preauthorized decision matrix — 19 exact rules

Evaluate before acting. AUTO-RESOLVE means act only as specified then continue. DEFER AND CONTINUE means affected gate BLOCKED and independent safe work continues. HARD STOP means stop affected work; global stop only for authority/baseline/safety ambiguity or inseparable work. Most restrictive matching row wins; unknown M19. No rule authorizes alternate design or a waiver. No routine stop after a successful stage.

| ID | Observable trigger / condition | Category | Exact permitted action and next step | Prohibited action / evidence and owner |
|---|---|---|---|---|
| M01 | Dirty tracked/staged/untracked other than exact M02 exception; actual main/base/PR/branch/ownership differs; not open draft or non-FF | HARD STOP global | Record status/ref/PR/tree discrepancy, no source edits or checkout that overwrites user work. Request maintainer decision. | No stash/reset/clean/merge/rebase/force, no second PR, no assumption. P0/Q6, maintainer. |
| M02 | Sole pre-recorded foreign path is still genuinely untracked with exact SHA in §2 | AUTO-RESOLVE | Leave untouched, record actual status/hash; explicit path staging. Continue P0. | Never stage/remove/edit or waive additional dirt. P0/Q1, maintainer. |
| M03 | Current remote advanced only prior plan/evidence Markdown; exact reviewed F3 production/tests/build/QA inputs unchanged, same BASE/branch/PR, verified FF | AUTO-RESOLVE | Prove complete delta and trees; adopt actual START and update evidence identities. Continue only if no relevant change. | No adopting changed code or ambiguous history; otherwise M01/M19. P0/Q6, maintainer. |
| M04 | Actual pinned API/import/CLI/progress-line differs only in spelling/ownership or documented equivalent flag | AUTO-RESOLVE mechanical | Inspect exact pinned source/help/log, apply minimal equivalent private syntax while preserving exact expected outcomes, bounds, count/order, evidence. Record before/after and focused test. | No new API design, different compiler/library, relaxed parser/oracle or command semantics. P2–Q, reviewer if not equivalent. |
| M05 | Dependency pin/graph, toolchain/pinned protoc/asset identity or protected source changed, SHA/size/version mismatch | HARD STOP affected/global if prerequisite | Preserve exact discrepancy, no dependent build/real gate; request explicit maintainer/security decision. | No Cargo update, manual lock, arbitrary installer/mirror, weaker TLS/digest or baseline change. P0/Q1, dependency owner. |
| M06 | Required pinned compiler/components, coverage tool, Python, actual binary/source or loopback prerequisite absent | DEFER AND CONTINUE / HARD STOP dependent work | Use only repository-documented pinned setup, locked fetch and exact fixture installer; record blocked gate. Continue safe independent source/pure tests. | No alternate compiler/fixture/service/mock/PATH substitution, no PASS on missing prerequisites. P0/Q3, operator. |
| M07 | Red cap case fails earlier guard due objectively wrong fixture setup; other literal test setup typo proven against exact plan | AUTO-RESOLVE fixture-only | Verify correct current descriptor/identity/version/call log; fix only setup to prescribed valid/isolated state, rerun focused test. Red expected mismatch must still be observed or documented exact existing source correction. | No changing expected LimitExceeded to InvalidInput, weakening assertion, fake positive, adding product hook. Unknown contract M19. P1–P3, reviewer. |
| M08 | Exact planned F3-R01/R02/R03 correction or compile/lint/test bug uniquely corrected by this plan within allowlist | AUTO-RESOLVE | Apply §3.1 one method change, §3.2 exact order, and §4 prescribed assertions/imports; focused red/green and affected tests. If invalidates frozen candidate re-freeze and rerun dependent terminal group. | No other production edit, no broad refactor, lint allowance/unsafe/ignore or altered error ordering. P2–Q, reviewer. |
| M09 | Exact official fixture asset/locked fetch transient 429/5xx/timeout before product check; no integrity discrepancy | AUTO-RESOLVE once then DEFER | Preserve first actual failure; one identical URL/locked fetch retry in owned temp. Verify pin/digest/version. If still unavailable mark dependent real/build blocked, continue independent safe work. | No alternate version/mirror, skip checks or repeated retry; integrity mismatch M05. P0/Q3, operator. |
| M10 | Owned fixture actual pre-readiness bind collision or demonstrably nondeterministic timing failure, proven source/conditions; no semantic failure | AUTO-RESOLVE exact once | Preserve failed actual log, reap only owned child; retry exact single affected scenario once with fresh owned dir/ports for proven bind collision only; no larger timeouts. If unresolved mandatory gate blocked. | Never classify R05 early PASS or schema cap wrong enum as flaky; no retry-until-green, unrelated PID, attach external service. R/Q3, operator/reviewer. |
| M11 | Hosted API/push unavailable after exact admitted baseline or required hosted checks pending | DEFER AND CONTINUE | Finish authorized local work and actual evidence; if push available deliver same draft with exact local status and CI_PENDING; record access/observed status. | No fabricated hosted result, duplicate PR, settings changes; baseline identity unavailable M01. Q6/H, maintainer. |
| M12 | Existing accepted product or actual pinned etcd semantics differ from required oracle beyond §3.1 exact cap change | HARD STOP affected | Preserve exact test/source/error and intended guard, independent actual evidence, request smallest maintainer decision. Continue independent safe allowed work. | No other product changes (store/codec etc.), no fallback, no new semantics/waiver. P2–Q, architecture maintainer. |
| M13 | Coverage profiles collision, missing actual child/real adapter production rows, wrong target ownership, below floor, truncated/missing mandatory evidence | DEFER AND CONTINUE / HARD STOP if unresolved | Recover complete same-candidate logs/profiles first; verify documented profile semantics; if necessary repeat affected required group on fresh uniquely owned target after readiness or new freeze. Narrow prescribed missing assertion correction only M08; any other issue M19. | No lowering floor/exclusions, fake counts, deleting shared targets, repeated full campaign on known incomplete source or substitute ordinary tests. Q3/Q4, coverage owner. |
| M14 | Synthetic merge event fixture malformed solely exact known base/head/ref/parent/schema/expected SHA error (including stale START from F3) | AUTO-RESOLVE fixture-only | Correct event/ordered parents/tree to actual TESTED_F4/FINAL_F4 and rerun cheap Q5. Preserve prior failure. | Never force scope/alter classifier, truncate delta or push fixture. Q5, QA owner. |
| M15 | Actual whole PR selects legitimate FULL; or selected job/required aggregator incorrectly omitted/skipped/cancelled/failed | AUTO-RESOLVE legitimate FULL; HARD STOP incorrect/failing mandatory gate | Accept FULL selected all seven; do not duplicate locally. Preserve actual classifier/job/log failure and stop readiness; M16 only external retry, M08 only prescribed source defect before freeze. | No changing runner/validator/workflow, forcing RPC, bypassing rust gate or merging incomplete. Q5/H, QA owner. |
| M16 | Hosted selected job fails **solely** documented external acquisition failure before product check; actual log proves it; same exact final head/base/run | AUTO-RESOLVE one failed-job retry, otherwise DEFER | Preserve first failed log and actual run/attempt/head; if available `gh run rerun <run-id> --failed` once, verify selected re-execution and aggregator. If still fails/unsupported mark hosted blocked. | Never retry F3 actual marker defect as external, rerun all green jobs, change Gradle/deps/policy, multiple attempts. H1–H3, CI owner. |
| M17 | Alleged pre-existing unrelated failure or old advisory; exact graph unchanged | DEFER AND CONTINUE until proof | Establish deterministic actual baseline reproduction/equivalent source/graph evidence only in relevant narrow scope. Record category, exact affected mandatory gate still blocks unless explicitly maintainer resolved. Unchanged documented advisories remain. | No unrelated source edit, full local RustFS/workspace to label failure, unproven pre-existing/flaky claim, threshold waiver. Q/H, owning maintainer. |
| M18 | Final evidence-only Markdown delta after TESTED_F4 and all acceptance inputs truly byte-identical | AUTO-RESOLVE | Verify complete tested->final path/diff, record exact SHAs/trees, repeat cheap Q5 final. No local package rerun solely documentation evidence. Hosted status via existing PR comment. | No hidden source/test edits, stale-head evidence or status-only CI commit. Q6/H, reviewer. |
| M19 | Any unforeseen condition not exactly covered above, another defect or semantic ambiguity, new authority/format/lifecycle/QA/architecture decision, path outside allowlist, mandatory discriminator cannot be proven | HARD STOP affected (global if inseparable) | Report exact file/symbol/command/actual outcome, invariant/evidence, blocked tasks and smallest required decision; continue only demonstrably independent safe authorized work. Request explicit reviewed amendment before dependent action. | Never improvise, choose alternate architecture, silently weaken oracle, hide failure, declare PASS/DONE or merge. Any dependent gate, maintainer. |

Classify failures under guide §3C as introduced regression, feature implementation defect, deterministic pre-existing failure (proof required), nondeterministic/flaky (evidence required), or environment/harness failure. The two known primary blockers have exact classification: schema exhaustion is a D02 feature implementation defect; early R05 marker is an introduced F3 qualification/harness defect. F3 Q3 withholding was correct blocker handling, not a failure of coverage tool. Unknown condition cannot be turned into generic authorization. Do not stop for a routine report; continue through all authorized stages until complete or actual scoped blocker.

## 9. Objective completion, independent review checklist, and handoff

Before calling local acceptance passed confirm **all**:

- Reviewed BASE/START, exact source/branch and controlled scope; only one production method changed; constructor, format, state/transaction/identity policies and D01/core/ObjectStore/dependencies/CI frozen.
- Public boundary and store cap tests actual exact red/green, valid 1023->1024 commit, 1024 exhaustion, no-write and exact replay proof; U04f lifecycle/schema edges implemented, no masked guard or unused expected result. F3 previously blocked test is now actually executed. No known unfinished row.
- R05 emits one PASS only after checked finish of both real fixtures; actual focus order check and terminal parser success. R02/R08 use actual admitted topology and pinned schema/receipt/history/replay assertions; prior F3 actual corruption/TLS/transaction oracles unchanged. All ten parents execute successfully, exact 25 ready/reaped, no synthetic markers or weakened runner.
- Focused checks and terminal Q1–Q5 complete on exact frozen source, valid merged coverage >=85% integer line count, relevant QA contracts PASS, no hidden broad local sweep. Complete artifact ledger with actual error/status/source/log references. Actual full tested/final classifier proof, not predecessor START. Evidence-only delta verified and push remote verified on existing draft.
- Hosted qualification separate: all seven current exact FULL selected jobs including etcd and required rust success with actual markers. No pending, missing, failed or cancelled job presented as pass. If not observed, record CI_PENDING/BLOCKED, not READY. Human independent review and merge remain separate.

**Terminal dispositions** (report exact actual state, not merely most optimistic):

- `D02_F4_BLOCKED` — concrete unresolved matrix blocker, missing mandatory work/qualification, include exact scope and next smallest decision.
- `D02_F4_LOCAL_ACCEPTANCE_PASS_CI_PENDING` — all local required acceptance genuinely passed and current hosted run is not yet terminal; no acceptance/merge claim.
- `D02_F4_LOCAL_PASS_HOSTED_BLOCKED` — all local gates pass, actual required hosted failure/missing result; classify, preserve evidence; no merge.
- `D02_F4_READY_FOR_INDEPENDENT_REVIEW` — all local and exact current hosted gates actually pass, source/evidence identity verified; reviewer/maintainer still decides merge. Never mark PR ready or merge autonomously.

Suggested existing PR comment (fill actual results only):

```text
D02-F4 disposition: <exact terminal disposition>
BASE=<full sha> START=<full sha>
TESTED_F4=<full sha> TESTED_TREE=<full tree>
FINAL_F4=<full sha> FINAL_TREE=<full tree>
Review closures: F3-R01..04 <actual statuses>
Production delta: SchemaVersion::checked_next only; all other product/dependency/CI inputs unchanged
Local: focused <actual>; Q1..Q5 <actual>; package lines=<covered>/<total>=<percent>
Real etcd: <actual 10/25 roster and validator outcome>, R05 marker order <actual>
Hosted current head/base/run/attempt/merge: <actual>, seven selected job results and rust marker <actual>
Unresolved blockers / deviations: <actual, or none verified>
Evidence: docs/pr-artifacts/d02-catalog-topology/f4/
No merge performed; independent review pending.
```

If user/maintainer rejects F4, rollback only by separate reviewed revert authorized by maintainer; do not reset/force or change existing records. No production data migration or physical deletion is part of this work. No claim of multi-member etcd/quorum/leadership, placement, writer grants, ObjectStore integration, DR, retention, query/index-set authorization or performance; D03 and later roadmap remain outside this PR. Preserve the stable catalog architecture. Do not begin D03 until actual D02 acceptance and maintainer merge.

## 10. Source and governing references

All reviewed sources use immutable revisions so line anchors remain meaningful. Actual latest remote state must be rechecked P0.

- [PR #149](https://github.com/yduchesne/quervant/pull/149), [F3 tested source](https://github.com/yduchesne/quervant/commit/660fac4a258f5fd01d4a9178a617bf74395939ab), [F3 delivered head](https://github.com/yduchesne/quervant/commit/a3660e147d4d0fb3a3f184bb63a1290317c1486b).
- [SchemaVersion successor](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/src/catalog/types.rs#L254-L283), [replace-schema guard order](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/src/catalog/store.rs#L1298-L1328).
- [F3-U04f](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/src/catalog/tests.rs#L5818-L5899), [R05 premature marker](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/tests/catalog_etcd.rs#L1413-L1416), [route helper](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/tests/catalog_etcd.rs#L439-L459), [R08](https://github.com/yduchesne/quervant/blob/660fac4a258f5fd01d4a9178a617bf74395939ab/crates/quervant-distributed/tests/catalog_etcd.rs#L2283-L2433).
- [Actual F3 hosted run](https://github.com/yduchesne/quervant/actions/runs/47487051265), [failed etcd gate](https://github.com/yduchesne/quervant/actions/runs/47487051265/job/145571066799). Actual log was independently retrieved during review and concrete failure/order is recorded §1.2.
- `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` (inspected at BASE, §§3A–3G, 27–32, 37); `docs/QA_EXECUTION_POLICY.md` at reviewed source; `docs/pr-artifacts/d02-catalog-topology/f3/DETAILED_QUALIFICATION_PLAN.md` at START (§4.4, §5.1/5.4, §§6–9); earlier D02/F1/F2 plans retain approved domain invariants. This document supplies exact remaining corrections, not a request for the executor to infer another design.
