# PERF-07-B — Reuse complete postings validation for non-positional document/frequency reads

**Status:** implementation contract, **revision A1**; design complete. Original execution stopped before B source edits; A1 corrects the two plan defects described in §0.2.

**Original planning date:** 2026-11-27. **A1 amendment date:** 2026-11-28, America/Los_Angeles. Repository observations retain their UTC timestamps.

**Supersedes:** the original full plan with SHA-256 `a61bc6fcc63e378079ff0b3c3a7aa56059304f4b5cf793acdd7a20485bb76eac`. This is the complete replacement plan, not a patch the coding agent must design or combine.

**Repository:** `yduchesne/quervant`. **New branch:** `dev/perf-07-b`. **PR title:** `PERF-07-B: reuse validated postings for non-positional reads`.

**Predecessor:** PERF-07-A and its F1 fixes are observed merged in PR #135, merge `8a89fc6d1bca88941967ddc9b29d686b64a0a97a`. Reconfirm actual refs using §2; do not restore source whitespace or revert A-F1 to satisfy the former checker.

**Deliverable:** one code-bearing implementation PR, its tests, contract documentation and immutable execution evidence. PERF-07-I owns performance acquisition.

## 0. Execution contract and authority

This document fixes the architecture, representation, state transitions, algorithms, compatibility rules, fixtures, tests, evidence and permitted exceptions. The coding agent implements this design. It does not select a different cache policy, validation boundary, codec, execution strategy, budget, or oracle.

**Continuous execution authorization:** Once assigned execution of this plan, execute it from admission through implementation, local acceptance, evidence, normal push and creation/update of the task's draft PR without routine reconfirmation. Continue after successful preflight, stage completion, AUTO-RESOLVE decisions and ordinary checkpoints. Apply the exact decision matrix in §15 before pausing. An isolated external blocker blocks its dependent gate; continue all independent safe work. An unknown condition stops affected work until a plan amendment resolves it. Status updates and completion reports are not permission requests.

The original plan was based on source reviewed at `f7437954c87e070ffc5df15bbc4d80c826ace3e7`, while #135 was still open and main was `c9ca7975ab6f29fc4fe1fac65951cede3799cb8c`. Those were historical observations. For A1, the plan author re-read GitHub and verified merged #135, head `f229742ecbcf1799895df3026820bd17893da226`, merge/main `8a89fc6d1bca88941967ddc9b29d686b64a0a97a`, and the exact remaining source difference described below. The authoring guide remains at its original blob. B uses the actual admitted merged baseline; no merge action is authorized by this plan.

Read the current `AGENTS.md`, `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, `docs/TESTING.md`, relevant architecture contracts and this complete file. This plan adds concrete obligations to those documents. It does not waive their correctness, real-boundary, coverage or source-identity requirements. The earlier C4 benchmark-only QA waiver does not apply to B. The roadmap assigns timing to I; this plan changes no public iterator/scorer API or dispatch strategy and makes no speed claim, so it does not open a separate dispatch benchmark campaign.

### 0.1 Mandatory restrictions

- Keep every existing public signature, segment feature/version, encoder byte grammar, error variant, query demand, returned score and logical work/memory charge unchanged.
- Never trust checksum/header validation as proof of positional semantics. Never publish on the last returned posting, on cursor drop, after an error, after unwind, or after incomplete consumption.
- Never make proof retention necessary for correctness. A miss, eviction, admission refusal, contention, poisoned optional cache or unmetered owner uses ordinary validation.
- Never turn a positional query into a non-positional query. Full/phrase access still decodes actual occurrences.
- Never alter a prescribed expected result, byte-layout guard, error payload, row count, limit, coverage floor, ignore state or protected production path to make a test pass.
- Do not run a benchmark, profiler, timing campaign, baseline promotion, schema migration, merge, force push or subsequent PERF-07 stage.
- Preserve foreign untracked files and unrelated branches, services and worktrees. The known historical `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` is not a B artifact.

### 0.2 A1 — Exact admission and regression-command correction

The original coding agent correctly obeyed the prior STOP rule. The two blockers are plan defects: the predecessor checker omitted one reviewed inter-item blank-line deletion, and the postings regression command named a namespace with no registered tests. No PERF-07-B production implementation had started. This amendment changes **admission/evidence instructions only**; the B design, allowed implementation files, fixtures, expected semantics, 20 new unit tests, two filesystem tests, one RustFS test and 17 QA commands remain unchanged.

#### A1-01 — Admit one exact reviewed separator deletion

The following identities were verified while authoring A1:

| Item | Verified value |
| --- | --- |
| A merged head | `f229742ecbcf1799895df3026820bd17893da226` |
| A merge / then-current main | `8a89fc6d1bca88941967ddc9b29d686b64a0a97a` |
| Merge tree | `20bb3f91f21ebde47a84378530f60db3eaecafee` |
| Merged unified.rs Git blob | `b60322503baa099ef333c9221a9577cd779f6322` |
| Merged unified.rs byte length | `768086` |
| Merged unified.rs SHA-256 | `1183590dd8bd6951c611ae4b48d89babc2237d1f099f30a84b562f35032d1b25` |
| A_REVIEWED unified.rs after the existing U02/U03 body masks, SHA-256 | `d17778aeb6168527c123e94061b16355d44d2fb560a53295092ef2a0975ded2d` |
| Merged unified.rs after the same masks, SHA-256 | `b88e26fcbd6d52c3241f3fcdecafb917a6b3140982dadf104c884d3c376f1894` |

The only additional admitted change is deletion of **one LF byte** between the closing brace of `perf07a_u03_projection_selected_order_and_parity` and this exact following comment:

```rust
    // U04 — lazy corruption through the real projector precedes STORED.
```

Appendix A now retains all 23 original authoring anchors and all five original function-body masks, then recognizes this one extra difference only if the complete source blob/hash/length and both complete masked hashes above match. It checks a unique exact boundary, substitutes one LF in an **in-memory comparison copy**, and requires full byte equality afterward. Its JSON records `admission_amendments_applied` with `rule: A1-01`, `removed_bytes: 1` and `source_modified: false`.

Do not edit main, restore the blank line, change B source to repair admission, normalize whitespace generally, mask comments/attributes or broaden the exception. An extra blank-line deletion, changed comment, changed token, different source blob or any other unlisted difference remains STOP. This is an explicit plan-author amendment; it is not an exception the coding agent may extend.

#### A1-02 — Execute the actual codec-test module

The old `segment::postings::` filter selected zero tests. Retain its receipt as `NOT_EXECUTED / VACUOUS_FILTER` with its real exit code; it is not passing regression evidence or a production defect. The tests live under `segment::tests::`, declared by `segment/mod.rs`. Replace the two commands in §§12.1 and 13.3 with the already-corrected forms below. Both must select the exact **83 existing tests, zero ignored**, listed in Appendix D. This bounded module includes the existing legacy, A2, A3 and A5 postings regressions.

The source anchors are `segment/mod.rs` blob `ef18d3bbfa12f67ffbf22667dd237cd7c86d81de` and `segment/tests.rs` blob `0d50dc3d07034e4c23f73b0a294002520b3d7792`; these match A_REVIEWED and the merged baseline. No test/source/workflow modification is required. For **every mandatory filtered run**, exit0 with zero selected tests is non-acceptance, even if the harness says `test result: ok`.

#### A1-03 — Resume without repeating completed work or requesting authorization

1. Preserve `target/perf07-b-evidence-1429722/` and all original plan/helper/STOP/zero-test receipts unchanged. Verify the original plan's SHA above and the original helper's SHA `dd82fc7ce75b992b67ec97fb4719a7fed0adbfb2ac64df21474f45d8e150583f`. Do not overwrite their paths with A1 bytes.
2. Create a separate task-owned ignored directory `target/perf07-b-evidence-a1-<pid>/`. Save this full A1 plan and extract its three helpers there. Appendix A has a new hash; Appendices B and C are byte-identical to the original. Keep their filenames/import relationship unchanged. Record original and A1 hashes separately in the new ledger.
3. Re-read PR #135, origin/main, HEAD/tree and worktree status. Run the new Appendix A against the actual merged baseline. Require exit0/PASS and exactly the expected A1-01 receipt when using the known merged unified blob. Reuse no original failing G0 result as a pass. If any new mismatch appears, apply D03/D30.
4. Existing successful **baseline** receipts may be adopted only when their argv exactly matches a still-required baseline command, source HEAD/tree equals the newly admitted BASE_B/tree, tracked source was clean, actual return code is0, actual selection is nonzero where applicable, and the raw bytes match their recorded SHA and original manifest. Copy the adopted JSON/raw pairs under the new directory's `historical-admission/commands/`, preserving contents and dates; record the adoption explicitly. Missing/mismatched evidence means rerun that bounded baseline command once on the admitted base. Never adopt BASE_B results as later TESTED acceptance.
5. Reuse the verified complete lib/integration listings to check Appendix D's name set when the conditions above hold. Execute the corrected baseline `segment::tests::` command once and require 83 passed/0 failed/0 ignored. The former zero-test command never satisfies this row. The earlier 15-test A and 14-test filesystem baseline commands need not be repeated if their receipts pass step4.
6. After admission/baseline are satisfied, create `dev/perf-07-b` from the admitted BASE_B as §2 prescribes and resume S1/immutable RED. The reported original attempt created no B branch, commit, push or PR; do not invent such identities. If live state differs, use D04/D05/D20 rather than resetting it.
7. Include the original STOP and the A1 resolution in the eventual execution report; preserve both plan/helper identities. Continue the authorized implementation and delivery workflow without a new permission checkpoint. Unknown cases still stop their dependent scope.

The amendment author replayed the complete checker comparison against fetched immutable GitHub tree/file snapshots: original logic returns the reported single failure; A1 accepts only the recorded separator change. Six negative controls (wrong path/blob/source, changed old mask, extra LF deletion, changed comment) remain rejected. This is source-based validation of the plan helper, **not the coding agent's actual G0 run or a Cargo test execution**.

## 1. Purpose, reconciliation and scope

The existing document/frequency reader avoids allocating occurrence vectors, but its shared decoder still parses five positional components per occurrence: position delta, position length, value index, start offset and end offset. Split and adaptive compact payloads already separate document, frequency and position streams. Re-reading their positions on every ordinary term/statistics traversal is the remaining work B removes.

**Dominant invariant:** a document/frequency cursor may omit positional payload access only after a complete, error-free semantic traversal of the exact same immutable term extent under the same decoder interpretation and limits has been retained by its verified owner.

B reuses the existing first traversal to establish that fact. It performs no eager whole-term validation pass and no second cold scan. The first normal traversal preserves the current interleaving of decoding, cancellation, query work, memory admission and later errors. A subsequent eligible cursor with a resident matching proof reads only the document/frequency streams while preserving their checks and charges.

### 1.1 Existing work versus B's delta

| Existing capability | Classification for this plan | Required treatment |
| --- | --- | --- |
| Verified immutable `Arc<Vec<u8>>` state and snapshot-owned reader reuse | Implemented; inherited regression boundary | Reuse `VerifiedSegmentState`; do not create another owner/cache framework. |
| Optional retained metadata accounting and RAII release | Implemented; inherited regression boundary | Reuse `MetadataBudget`, `MetadataMeter`, `MetadataReservation` and capacity helpers. |
| `DocFreqPosting` / consuming `.into_doc_freq()` | Implemented | Preserve public API and the no-occurrence-vector property. |
| Legacy, A3 split, A5 adaptive encoders/decoders | Implemented | Preserve all bytes and feature-selected constructor dispatch. |
| Full semantic positional validation | Implemented per traversal | Retain on first use, fallback and all full/phrase reads. |
| Complete postings-validation proof retained at the owner lifetime | Not started at inspected source | Implement exactly §3–§5. |
| Zero positional payload reads on certified doc/frequency reuse | Not started | Prove at the actual read sites, not from allocations or an eligibility flag. |
| A arbitrary-K projection and its accepted F1 fixes | Observed merged prerequisite, reconfirm at execution | Preserve them; admit only the specified predecessor variation in §2 and A1-01. |
| Measured B latency or cross-engine improvement | Not established | No claim or acquisition; I owns integrated qualification. |

### 1.2 Deliberately deferred work

C owns effective-live state and counting at snapshot lifetime. D owns explicit score/query demand. E owns per-field document/frequency/position storage capabilities and new formats. F owns bounded block execution and remaining whole-match arrays. G/H own real seek, exact skip counts and sort pruning. I owns timing, construction/reuse costs and low-hit guards. B does not skip document/frequency validation, eliminate their M-sized intermediates, remove scores, change `advance` into a seek, or reduce whole-segment remote materialization.

## 2. Source basis and deterministic admission

### 2.1 Authoring anchors

Use full object IDs in evidence. `A_REVIEWED = f7437954c87e070ffc5df15bbc4d80c826ace3e7`. The original authoring main was `c9ca7975ab6f29fc4fe1fac65951cede3799cb8c`; A1 verified the merged main and tree recorded in §0.2. Between original main c9ca7975 and A_REVIEWED f7437954, A adds its reader/projection production changes. Between A_REVIEWED and merged A 8a89fc6d, production is unchanged: the admitted differences are the five A-F1 test bodies, the exact A1-01 separator deletion and documentation. The postings, limits, metadata and execution-consumer design basis remains unchanged.

| File | Git blob at A_REVIEWED |
| --- | --- |
| `AGENTS.md` | `08fcd3dea6e4cd62bde52d597e0a6be7ddf4f39c` |
| `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` | `c871d370dc050fad9457bfa81a8421dbb846fbf2` |
| `docs/TESTING.md` | `91c8643eaa041b0cb475949bcefa7c074ae27fe3` |
| `docs/ARCHITECTURE.md` | `061844b4bec843f705b4bdfbbb34318b9703f9d1` |
| `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md` | `795d49671ce2e312c313f4dcbaf03a3a266f0d8b` |
| `crates/quervant-core/src/segment/postings.rs` | `4a3abeeb921cb5ca8ecbbd93a2b71c49c4f3f538` |
| `crates/quervant-core/src/segment/reader.rs` | `a4c16170ebf2402707a1e75598899698f948c140` |
| `crates/quervant-core/src/segment/metadata.rs` | `4e471b87bc79d7c91f45039775a11ad366a6e7f1` |
| `crates/quervant-core/src/segment/format.rs` | `296b7c5ca7d8211890667745956116ace8f4c6fe` |
| `crates/quervant-core/src/segment/limits.rs` | `bf222b67e0675aadf6137642748d6b7f4c781328` |
| `crates/quervant-core/src/segment/dictionary.rs` | `0e04d73b7b18c3f356b1c472790710e0d153ab81` |
| `crates/quervant-core/src/index/snapshot.rs` | `65fef3bc9b66467580ee3f2e9c367a1bdaf8543e` |
| `crates/quervant-core/src/search/execute.rs` | `dbc863219716475db21cbb9739bf52557c2e61c3` |
| `crates/quervant-core/src/search/score.rs` | `7c181a556dca5f69614c739a466478a7bee0b7da` |
| `crates/quervant-core/src/search/work.rs` | `e1f3b2ff06ad44ec27256dbc1d15939ce41e2532` |
| `crates/quervant-core/src/search/memory.rs` | `001b69b98d94cb806b5993ccc0645d46df43b844` |
| `crates/quervant-core/src/search/unified.rs` | `4fd2f2aef8aa606db6571a14f3238a02f28a931e` |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | `1b51044349e0457cdd55b68c3f15172c2ea1bada` |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | `a364e2a129a8bec3718f2e1fbcf2ed4f77510d72` |
| `.github/workflows/ci.yml` | `e8aeae6a892c76a295c27541397c1a504c77c4e3` |
| `Cargo.toml` | `40bd37bd5314009eeb7b81f201f5ae0180be26f7` |
| `Cargo.lock` | `a230eb28d692c543fd541e7a9eaa0980e678e40e` |
| `rust-toolchain.toml` | `73cb934de4706a914c15e8db2a3c037ce75699d9` |

These are source admission anchors, not future B test revisions. The guide/CI/toolchain source is authoritative over an illustrative command from another project. At this source, CI's main Rust job pins **1.98.1**, MSRV is **1.85.0**, and the ordinary PR workflow has five jobs. Do not silently update either toolchain, Cargo files or CI.

### 2.2 Admission algorithm

1. Record repository root, `git remote -v`, branch, `git status --porcelain=v1 --untracked-files=all`, HEAD and its tree. Inspect names before staging; do not expose credentials embedded in remote URLs.
2. Fetch main with `git fetch origin main`. Read `gh pr view 135 --repo yduchesne/quervant --json number,url,state,mergedAt,mergeCommit,headRefName,headRefOid,baseRefName,isDraft`. Resolve `A_MERGE` from the actual merged PR and record its reviewed head `A_MERGED_HEAD`. If the merged branch was deleted, use the PR metadata and `git fetch origin refs/pull/135/head:refs/perf07-b/predecessor-head` to obtain the head when needed; branch deletion is not a blocker. Require merged #135, base `main`, and ancestry of `A_MERGE` in `origin/main`. If A is still open, do independent read-only preparation; do not start B source edits, merge A, or report this prerequisite passed.
3. Set `BASE_B = git rev-parse origin/main` exactly once after admission. Record `BASE_B^{tree}` from Git. Do not substitute the authoring main or invent a tree ID.
4. Verify `BASE_B` against A_REVIEWED. For all executable/build/CI paths, require equality except **five already-prescribed A-F1 test function bodies**: reader `perf07a_r05_post_scan_finalize_refusal_no_rescan`, reader `perf07a_r07_selection_order_and_singleton_boundary`, unified `perf07a_u02_projection_first_use_and_zero_metadata`, unified `perf07a_u03_projection_selected_order_and_parity`, and integration `perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection`. No attributes, helper definitions, production statements or additional test-body changes are covered by that mask exception. The only extra outside-body admission is the exact one-LF separator deletion in A1-01. Run the exact revised Appendix A checker; it delimits those five bodies, preserves their signatures/attributes, and compares all outside bytes with only A1-01's guarded in-memory substitution. Do not replace it with another extractor or broaden its exception list. Unchanged permitted bodies are also admitted; the actual merged-PR/source predicates still apply. The agent does not execute A-F1 as part of B.
5. Documentation additions/reports/roadmap status from A-F1 may differ. The guide, AGENTS, TESTING, CI, manifests, limits, format and authoritative architecture blobs above must remain equal. A changed critical contract or any executable delta beyond the five masks and exact A1-01 separator is D03, not permission to redesign B. Record all actual predecessor differences and the applied admission rule.
6. Create `dev/perf-07-b` from BASE_B in a clean task-owned checkout/worktree. If it does not exist, `git switch -c dev/perf-07-b BASE_B` is permitted. If the branch already exists and is exactly BASE_B with no PR/task edits, continue it. If it contains an unambiguously identifiable prior attempt of this exact plan, record and follow D04; never reset or overwrite an unexplained branch. A disjoint dirty/untracked user checkout may be left untouched while using a separate clean worktree.
7. Copy this supplied file verbatim to `docs/pr-artifacts/perf-07-b/PERF07B_DETAILED_IMPLEMENTATION_PLAN.md` only at the evidence stage; record its SHA-256 at admission. Keep source/plan identities separate. Create a new task-owned scratch directory under `target/perf07-b-evidence-a1-<pid>` for logs when resuming this amendment; leave the original attempt directory untouched. Do not delete or reuse A's evidence directory.
8. Record baseline inventories (§12), targeted baseline results and committed-range whitespace. Unknown/incompatible source means stop dependent implementation; do not execute an alternate interpretation.

A later main advance does not silently change BASE_B. A documentation-only advance, with the production/build/CI trees unchanged, may be recorded under D02 without rebasing. Any other movement blocks final base-sensitive closure until reviewed; preserve the already-tested branch and evidence.

## 3. Fixed architecture and identity

### 3.1 Owner and proof meaning

Add one `PostingsValidationCache` to `VerifiedSegmentState`. Keep its implementation in `segment/postings.rs`, its ownership in `segment/reader.rs`, and its interfaces visible only within the segment module. No new general cache framework, snapshot slot, process-global registry, public configuration, or `DictionaryEntry` field is authorized.

An entry is a completed validation fact. Its exact key inside that owner is:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PostingsValidationKey {
    offset: u64,   // relative to this owner's POSTINGS body
    length: u64,   // complete exact per-term payload extent
    doc_freq: u64, // checked equal to the parsed posting count before attachment
}
```

The owner fixes the exact immutable byte allocation, whole `SegmentLimits`, segment document count and required/optional feature interpretation. The key fixes the term extent and dictionary count within that owner. A term name, content digest, pointer alone, or selected subset of limits is insufficient identity. Two independent verified owners are cold even if they hold equal bytes or the same `Arc<Vec<u8>>`. Clones of the same owner may share the fact. A foreign dictionary entry with a wrong `doc_freq` must still fail before attachment. An entry with the exact same extent and `doc_freq`, despite a different term string, describes the same bytes and may safely reuse the fact; do not invent an additional public rejection.

The proof establishes all checks performed by the ordinary traversal through its terminal `finish`: positional canonical varints and semantic relationships, document/frequency validation, split directory-to-stream relationships, exact stream exhaustion and applicable totals/limits. It does not prove query membership, visibility, BM25 statistics, final response success, STORED data or keys. Those remain checked normally.

### 3.2 Fixed eligible representations

| Existing constructor/family | Marker and representation | B behavior |
| --- | --- | --- |
| Legacy `new` | 0, doc-only interleaved | Existing zero-position behavior; no proof binding/allocation. |
| Legacy `new` | 1, positional interleaved | Always ordinary validation; positions separate adjacent doc/frequency records. |
| A3 `new_split` | 2, split doc-only | Existing zero-position behavior; no proof binding/allocation. |
| A3 `new_split` | 3, split positional, any currently admitted count | Eligible. |
| A5 `new_adaptive` delegating to split | 2/3 with count >128 | 2 unchanged; 3 eligible. Existing rejection of split count <=128 remains. |
| A5 compact singleton | 4/5, implicit count 1 | 4 unchanged; 5 eligible. |
| A5 compact short | 6/7, count 2..=128 | 6 unchanged; 7 eligible. |
| Any unsupported marker/version, conflicting feature or malformed extent | Existing constructor error | Return that exact error; never retry another family. |
| Direct raw `PostingsReader` construction without a segment-owner binding | Any supported layout | Ordinary validation forever; no caller-supplied ready boolean. |

Select eligibility from the successfully constructed private `PostingStreams` variant and `positional`, not a new marker-sniffing dispatcher. Existing constructors and header/directory validation still execute on every open. The ready path avoids positional **payload** reads; parsing a position-stream length or a directory offset is still ordinary metadata work.

### 3.3 Bounded retention: exactly 64 FIFO entries

Use exactly one lazy `Vec<Option<PostingsValidationKey>>` of length 64 per owner, FIFO replacement. This is a fixed bounded first implementation, not a measured optimum. A lookup scans at most 64 keys; it never scales with dictionary cardinality or allocates. Hits and duplicate publications do not reorder entries. No LRU, hashing, timestamps, configurable count, O(number-of-terms) directory, unbounded map or decoded postings cache.

```rust
const POSTINGS_VALIDATION_SLOTS: usize = 64;

#[derive(Debug)]
enum PostingsValidationState {
    Empty,
    Ready {
        slots: Vec<Option<PostingsValidationKey>>, // len exactly 64
        next: usize,                              // next FIFO replacement slot
        _reservation: MetadataReservation,
    },
    Unavailable, // sticky optional capacity/allocation refusal
}

#[derive(Debug)]
pub(super) struct PostingsValidationCache {
    state: std::sync::Mutex<PostingsValidationState>,
}
```

`Empty` allocates nothing. To publish a new identity in `Ready`, first search for exact equality. On a duplicate, return without changing `next`. Otherwise assign `slots[next] = Some(key)` and `next = (next + 1) % 64`. First insertion goes to slot 0 and leaves `next=1`. The 65th distinct insertion replaces the first. No operation grows/shrinks the vector after admission.

Both lookup and publication use `Mutex::try_lock` once. `WouldBlock` or `Poisoned` means miss/skipped publication, with no new query error, waiting, retry, cancellation poll or recovery of poisoned data. Never call `PoisonError::into_inner` on this optional cache. This policy applies only to the new optional proof cache; it does not change error behavior of existing verified-state or fingerprint locks.

There is no Building state and no Condvar. Concurrent cold cursors independently do their already-required validation. A complete cursor can publish if the short lock is available. This may duplicate cold work under concurrency; it cannot publish incomplete data. No production cancellation/user callback runs while the lock is held. The first bounded optional allocation may occur under the publication lock; competing requests fall back immediately.

### 3.4 Exact accounting and refusal

The existing `parser_allowance` and `DecodedMetadata::measured_charge` include `size_of::<VerifiedSegmentState>()`; they automatically cover the new inline cache/mutex/state size. Do not charge it twice or hardcode a new state-size total. Do not change either function's accounting model.

For the table's only additional retained allocation:

1. Let `C = element_bytes::<Option<PostingsValidationKey>>(64)` using checked arithmetic.
2. Run `limits.check_alloc::<Option<PostingsValidationKey>>(64)` before allocation.
3. Reserve `C` through `MetadataMeter::reserve(owner_access_budget, C)`.
4. Charge `meter.charge_vec::<Option<PostingsValidationKey>>(64)` before allocation.
5. Use existing `reserve_exact_vec(&mut slots, 64, limits)` on an empty Vec. Fill 64 `None` values without further growth.
6. Compute `actual = capacity_bytes::<Option<PostingsValidationKey>>(slots.capacity())` and call `meter.finalize(actual)`. Never replace actual capacity by length. Never increase the allowance after observing overcapacity.
7. Move the successful reservation and vector into Ready and insert the key. No fallible work follows publication.

Only allocation/capacity/accounting refusal in this **optional table helper** becomes `Unavailable`; it returns query success unchanged and releases temporary reservation/vector. Corruption and query errors never enter that helper's fallback classifier. `Unavailable` is sticky for that owner. Another owner can attempt normally. Contention is not a refusal and does not change Empty/Ready. No `access_budget` means no binding, lookup, allocation or publication.

The table reservation remains live until the last owning verified state drops. Reader/guard/snapshot lifetimes retain their current rules. Evicting a key does not resize/recharge the table. Poisoning a ready table makes it untrusted, but its reservation stays owned until final drop. Allocator bookkeeping/RSS and already-resident segment bytes remain outside this existing retained-payload accounting model.

The proof competes with other optional key/STORED metadata in the same budget. Their fallbacks must remain correct. Do not increase public limits or weaken their tests to make room.

## 4. Cursor algorithm and preserved semantics

### 4.1 Bind after the authoritative open checks

In `SegmentReader::postings_for_entry`, preserve the existing body lookup, extent arithmetic/slice, feature-selected constructor, and `posting_doc_count == entry.doc_freq` check in order. After those checks, attach a private borrowed binding only when access_budget exists and the resulting cursor is eligible. The binding borrows the owner's cache and budget and copies the exact key. It performs no allocation, validation pass, cache lookup, cancellation poll or new public error. Rust lifetimes must keep the owner/bytes valid throughout the cursor.

Use a private binding shape equivalent to:

```rust
#[derive(Debug)]
struct PostingsValidationBinding<'a> {
    cache: &'a PostingsValidationCache,
    budget: &'a std::sync::Arc<MetadataBudget>,
    key: PostingsValidationKey,
}
```

A segment-private `PostingsReader::with_validation_cache(...) -> Self` accepts these owner references and extent/count scalars. Its only production caller is the checked `postings_for_entry` tail. Key construction/fields and certified-detail construction remain private. Never expose binding or a proof factory as a public API.

### 4.2 Freeze the access choice at consuming conversion

Extend private `DecodeDetail` with `CertifiedDocFreq` and add `Debug` to its existing derives; the containing DocFreq reader already derives Debug. Add a private `detail: DecodeDetail` field to `DocFreqPostingsReader` and pass it to the existing shared read routine. At `into_doc_freq`, retain `self.current = None` and select detail **once**:

- ordinary DocFreq by default;
- CertifiedDocFreq only if this cursor has a legal binding, its validation history is still clean, the layout is eligible, the test-only force-validation guard is not armed, and the binding's single `try_lock` lookup finds the exact key;
- no subsequent lookup or upgrade in `next_with` or in the per-posting loop.

A complete proof published after open but before conversion may be used. A proof published after conversion is not picked up by that cursor. A clean full-reader prefix may convert and use a proof available at conversion: existing `docs_read`, `previous_doc` and frequency totals carry forward, and the previous full posting must not be re-emitted. A cursor that previously returned any error remains ordinary even if another cursor later supplies a proof.

A private captured proof remains valid after FIFO eviction because the bytes/interpretation are immutable. Do not pin a slot, clone an Arc for every term, or recheck the cache per posting. Full `next`/`next_with`/`advance` always request Full detail and continue decoding occurrences, whether or not a proof exists.

### 4.3 Exactly three omissions, all discharged by the proof

Keep one shared decoder body. For CertifiedDocFreq only, omit:

1. The positional occurrence loop that calls `position_varint` five times per occurrence.
2. The split block-start comparison of `split.positions.position()` against directory `pos_byte_offset`.
3. The split/compact terminal `positions.is_empty()` check.

Do not advance/skip the position cursor, scan/hash/copy its bytes, allocate a position-offset table, or suppress other checks. In particular retain, in the same order:

- existing cancellation checks before finished/EOF handling;
- `check_entries`, document ID decode/range/monotonicity, every document/frequency directory check and absolute block first-doc check;
- frequency decode, zero-frequency rejection, decoded-entry ceiling;
- `limits.check_alloc::<Occurrence>(freq)` for positional payloads even in CertifiedDocFreq;
- ordinary Full reserve/push/current-clone behavior;
- `docs_read`, previous doc and observed frequency updates and overflow handling;
- document/frequency exhaustion and observed-frequency-total comparison;
- every query-level scanned/work/candidate/memory admission, release and callback.

The certified path still reads M document/frequency pairs, checks relevant limits and retains the existing query intermediates. Logical `charge_scanned(freq)` remains `1 + freq` total work and `freq` scanned units.

### 4.4 A clean history is required in addition to EOF

Add private `validation_clean: bool`, initially true, and an optional binding to PostingsReader. Move the existing shared body into a narrowly named `read_one_body_with(cancel, detail)` and make `read_one_with` a wrapper. Its required ordering is:

```rust
let prior_clean = self.validation_clean;
let was_finished = self.finished;
self.validation_clean = false;
let result = self.read_one_body_with(cancel, detail);
if result.is_ok() {
    if prior_clean
        && !was_finished
        && self.finished
        && matches!(&result, Ok(None))
        && detail != DecodeDetail::CertifiedDocFreq
    {
        // Best-effort publication through a legal binding only.
        // No query error, cancellation callback or unbounded work here.
        // validation_clean is STILL false if this operation unwinds.
        self.publish_completed_validation_if_bound();
    }
    self.validation_clean = prior_clean;
}
result
```

This is an ordering contract; use the current return type and normal Rust borrow rules without altering its semantics. On every Err, including cancellation before any bytes or at EOF, clean remains false permanently. On unwind anywhere in the wrapper, it remains false. A caller that catches an unwind or resumes a partially advanced cursor may continue the old decoder behavior, but that cursor can never publish. A new ordinary cursor can validate from the start and publish normally.

The `!was_finished` guard prevents repeated EOF from republishing or retrying a missed/refused publication. No certificate publication occurs in `finish` itself or Drop. The last `Some` alone is insufficient. Full ordinary reads and ordinary DocFreq reads may publish after successful terminal validation. CertifiedDocFreq must not republish: it did not revalidate positions and cache hits must not alter FIFO order.

A later score/key/projection/query error after successful postings EOF does not revoke the completed immutable-byte fact. A resource/cancellation error before EOF prevents that cursor from publishing. Tests must cover both boundaries.

### 4.5 Publication state table

| Situation | Decoder result/continuation | Cache consequence |
| --- | --- | --- |
| Bound cold cursor, all checks through terminal EOF succeed | Existing Some sequence then None | Best-effort admit/insert exact key once. |
| Last Some returned; caller drops | No extra validation is run | No insertion. |
| Cursor dropped after zero/prefix records | Existing behavior | No insertion. |
| Any decoding error, later same-cursor successful EOF | Preserve existing returned errors/records | No insertion for that cursor, permanently. |
| Cancellation or unwind, later same-cursor recovery | Preserve existing behavior | No insertion for that cursor. |
| Warm certified cursor succeeds or cancels | Existing values/error/poll order | Existing proof retained; no reinsert/FIFO refresh. |
| Unavailable/no-budget/legacy/raw cursor | Ordinary validation | No certificate or hidden unmetered retention. |
| Publication lock busy/poisoned | Ordinary success still returned | Skip publication; do not retry at repeated EOF. |
| Full ordinary validation succeeds, later query error | Query returns its later error | Completed postings proof may remain. |
| Different owner, limits, extent or feature interpretation | Open/validate normally | Never borrow another owner's fact. |

## 5. Correctness contract, failure analysis and pre-code worksheet

### 5.1 Invariant-to-implementation-to-test traceability

The implementation report must reproduce this map with actual command/receipt links. “Present in source” is not “executed,” and execution on a different tree or topology is not acceptance.

| ID | Falsifiable invariant | Implementation sites | Positive / adversarial acceptance |
| --- | --- | --- | --- |
| B-I01 | Only the same owner, exact extent/count and fixed complete interpretation can authorize omission. | Private binding; owner cache; checked reader attachment | R02/R07/R10, different owner/limits/extent and wrong-df rows. |
| B-I02 | A clean complete ordinary traversal through successful terminal validation is necessary before publication. | `read_one_with` wrapper; successful finish hook | R01/R03/R04/R05/R14, including real error→successful-EOF sequence. |
| B-I03 | A ready eligible DocFreq traversal executes zero positional payload reads/decodes. | Certified detail; three guarded omissions | R01/R02/R06/R15; Q01/Q02/P01 actual read counters. |
| B-I04 | First use and all fallbacks retain the original error/limit/cancellation ordering without an extra pass. | Existing shared decoder body | R04/R08/R13/R14; Q04 early cap versus late corruption. |
| B-I05 | Full positional/phrase access and consuming conversion preserve literal occurrences and cursor order. | Full path and unchanged advance APIs | R02/R06; Q01 phrase/reverse phrase; I01/RF01. |
| B-I06 | Retention is at most 64 keys and actual allocated capacity is charged before publication and released once. | FIFO/cache admission; existing meter | R08/R09/R10/R11/R12; zero/one-under/exact/refusal/unwind. |
| B-I07 | No cache lock, wait, I/O, callback, allocation or lookup is introduced in the per-posting hit path. | One conversion lookup; one finish publication | Source audit; R11/R12 contention and poison. |
| B-I08 | Scanned units, total work, candidate ledgers, callback order and response atomicity remain exact. | Protected consumers; decoder check order | P01 six literal rows × four modes; Q02/Q03/Q04; retained C2/C3. |
| B-I09 | A certificate proves bytes, not current visibility or query success. | Owner scope; unmodified stats/query path | Q04 later key failure; I02 PIT/update/compaction; R07 new owners. |
| B-I10 | Formats, encoders, public APIs, stored fields, scores/bits, exact totals and full cursors remain compatible. | Protected sources and frozen signatures | R02/R15, Q01–Q03, I01/I02/RF01; old A/C2/C3 inventories. |
| B-I11 | Production behavior has no test counters, forcing modes or injected faults. | All observations and fault seams under `cfg(test)` | Source audit plus default/all-feature non-test checks and CI. |
| B-I12 | Delivered evidence identifies the exact executed and delivered code honestly. | RED/TESTED/source freeze/manifest/terminal report | G0/G1/G6/G8/G9, immutable command records. |

### 5.2 Failure and recovery matrix

| Boundary/failure | Required result | State/cleanup | Recovery |
| --- | --- | --- | --- |
| Missing term | Existing `Ok(None)` from `postings` | No binding or optional table allocation | Other terms unchanged. |
| Invalid header/extent/feature/df | Existing typed error before binding | No new entry | Correct bytes require a distinct/rebuilt owner. |
| Corrupt positional field, directory relationship, trailing bytes or total | Existing error at its ordinary decode/finish site | No proof from failing cursor; clean=false | Same cursor retains old decode behavior but never certifies; fresh corrupt cursor fails again. |
| Stricter decoder limit | Existing exact LimitExceeded | No foreign owner proof; no suppressed preflight | Valid data under an independently admitted compatible owner only. |
| Query work/candidate cap before EOF | Existing exact ResourceLimit, no partial response | No unfinished proof; existing ledgers release | Same snapshot and prescribed budget recovery, P01/Q02. |
| Later key/score/projection error after postings EOF | Existing later error | Completed proof may stay; query ledgers still release | Repeated query still exposes later error. |
| Cancellation before/within/after postings | Existing poll boundary and Cancelled nesting | Failed cursor disarmed; previously valid proofs unaffected | New uncancelled cursor/request may recover. |
| Panic/unwind in traversal or optional admission | No new panic handling in production; unwind normally | Cursor disarmed, RAII temporary charge released; poisoned optional cache untrusted | Tests catch only to prove cleanup; fresh query validates conservatively. |
| Optional metadata cap/allocator/finalize refusal | Existing decoder result unchanged | Sticky Unavailable; no retained candidate charge | Same owner validates; a new owner may admit. |
| Cache lock contention | Existing result through ordinary traversal | No wait and no sticky refusal | Next independent access may hit or publish. |
| Optional cache poisoned | Existing result through ordinary traversal | Never trust recovered contents; retained ready charge lives until owner drop | Fresh owner may admit; do not clear poison. |
| FIFO eviction | Existing result | Fixed table size/charge; captured private proof remains valid | A later miss validates and may replace another key. |
| Provider failure/corrupt download | Existing remote/bootstrap error and cleanup | No unverified owner or proof | Existing real/fault harness regressions govern retry; B adds no provider policy. |
| Process crash | No persisted certificate exists | All proofs disappear with process | Normal verified open and first-use traversal; no journal/migration required. |
| Wall-clock timeout | B adds no new deadline or timer | Existing cancellation policy only | Do not invent a timeout API. |

### 5.3 Cross-component impact

| Component / path | Required action | Verification |
| --- | --- | --- |
| `segment/postings.rs` decoder + private cache | Change only §6 allowlist | R01–R15, source audit. |
| `segment/reader.rs` checked open and owner | Add cache/binding only; preserve A | Reader tests, A tests, source audit. |
| Term and MultiTerm `build_leaf_data` | No production change | Q01/P01, old execution suites. |
| `compute_stats`: persisted all-live, masked and legacy | No production change | Q01 first-use counts; I02 masks; existing scoring regressions. |
| Phrase/full reader and sequential advance | No production semantic change | R02/R06/Q01/I01/RF01. |
| Strict C2 / deferred C3 / ordinal / legacy collectors | No production change | P01/Q01–Q04; complete old C2/C3 suites. |
| Writer, merge, schema, features, codecs, golden fixtures | No change | Full workspace and existing codec/merge/compatibility tests. |
| Projection A, key/STORED certificates, active reader budgets | No production change | A/F1, retained reader suites, I01/I02/RF01. |
| Local Directory / SegmentStore / SegmentCache / remote ObjectStore | No implementation change | Real FsDirectory and RustFS; existing real remote regression targets. |
| Public API, limits/error types, manifests, toolchains, dependencies, CI | No change | Protected-path audit and default/MSRV builds. |

### 5.4 Pre-implementation correctness worksheet

Before editing production, answer each item from source in the report, with symbols and concrete counterexamples. A missing answer is not delegated design; apply D03/D30.

1. Why does a checksum-valid container not prove valid positions? Identify the lazy decoder and the R14 wrong block-position-offset case.
2. Which ordinary call performs terminal exhaustion checks, and why is the last Some insufficient?
3. Trace R05's error→Some→Some→None sequence. Where does the clean flag remain false?
4. Which three operations are omitted, and which retained limit check bounds occurrences even without allocation?
5. How do owner scope and the three key fields prevent reuse across incompatible bytes/limits without rehashing positions?
6. Why are raw constructors, legacy interleaved and already doc-only payloads excluded from proof retention?
7. What is the exact retained capacity formula, and which existing formulas already include inline state size?
8. Why does try-lock contention/poison not add a query error or cancellation poll? What happens to a poisoned Ready reservation?
9. At what precise moment is a doc/frequency cursor's mode fixed? Explain both before-conversion and after-conversion publication races.
10. Why may a valid proof survive a later query error, while a failed/resumed cursor may never publish?
11. Which consumers use DocFreq and which require Full? Explain masked-statistics priming and why a forced reference may itself populate proofs.
12. Map every B-I invariant to a test and a command. Name one plausible incorrect implementation per high-risk invariant and the test that rejects it.

## 6. Prescribed implementation steps and edit boundaries

### S1 — Add observations and the immutable RED test first

Add only the new test-only observation module and actual position-read observation sites, the reader test fixtures, and R01. No production behavior change yet. Preserve existing `decode_observation::counts()` and its two counters unchanged; other tests depend on that tuple. Commit this state before running the expected failure (§12).

The new module is `segment::postings::perf07b_observation`, `#[cfg(test)] pub(crate)`. Its fixed public-to-tests names are `reset()`, `counts() -> Counts`, and `ForceValidationGuard::arm()`. Use thread-local counters and RAII guard restoration. The baseline RED module need only implement counters actually used by R01; add remaining observations/guards with their sites during S2–S5.

Required `Counts` fields:

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub position_varints: u64,
    pub position_bytes: u64,
    pub cache_hits: u64,
    pub fully_validated_finishes: u64,
    pub inserted_keys: u64,
    pub cache_admissions: u64,
    pub cache_refusals: u64,
    pub cache_evictions: u64,
}
```

- Count `position_varints` at each actual `position_varint` attempt. Under cfg(test), record the underlying selected ByteReader position before and after the call, including partial advancement on error, into `position_bytes`. Keep the normal-build match and result/error unchanged. Do not count declared lengths or estimated occurrences as reads.
- Count `cache_hits` only when conversion actually selects CertifiedDocFreq. Full access is not a certified hit.
- Count `fully_validated_finishes` when an ordinary cursor first successfully finishes with a clean history. A repeated EOF or error-resumed EOF does not qualify.
- Count insertions/admission/refusal/eviction at their actual cache mutations, not at attempted eligibility. Duplicate publication is not an insertion.
- `reset()` clears only counters; it never clears a proof, owner or armed guard. Concurrent tests gather counters inside each worker and inspect owner state, never a shared process-global integer.
- `ForceValidationGuard` forces ordinary DocFreq only at conversion. It neither changes Full, resource charging, caches outside B, nor blocks successful ordinary publication. It is a differential oracle seam, not a production fallback selector.

### S2 — Implement private bounded cache

In `postings.rs`, implement the exact key/binding/cache/state shapes and FIFO/try-lock/accounting algorithm from §3. All state is initialized locally before assignment to Ready. Implement the single optional table constructor returning a local result; classify only its capacity failures as refusal. No postings error is caught or rewritten by it. No blanket `unwrap`, recovered poison, unbounded allocation, custom hashing or synchronization framework.

Add test-only read-only snapshots and an allowance getter on `PostingsValidationCache`, visible `pub(super)` for the sibling reader tests. Keep `PostingsValidationKey` private: snapshots expose occupied keys as plain `(offset, length, doc_freq)` tuples, not key values. The snapshot reports one of Empty/Ready/Unavailable/Contended/Poisoned; Ready alone returns the tuple list, next index and actual capacity. Contended/Poisoned return no key/capacity data and never recover the guarded state. The getter returns `element_bytes::<Option<PostingsValidationKey>>(64)` as `SegmentResult<u64>`. Add a cfg(test)-only closure-based lock holder for deterministic contention/poison tests; production always uses try_lock. These methods cannot fabricate Ready, clear poison, mutate keys or attach another owner's cache to a reader. Bounded snapshot copies are test-only; no public observation API is added.

Authorized one-shot fault points in this new code only: `BeforeTableAllocate`, `BeforeTableFinalize`, and `BeforeReadBody`. The first two support an explicit optional refusal and an explicit panic; the third supports panic only. Use a thread-local RAII arm that restores its previous setting. Refusal before allocation must occur after successful reservation/charge, proving release; finalize refusal must exercise the actual meter failure using a test-only measured value `C+1` while the reserved value is C. Label this `INJECTED_METADATA_FINALIZE_REFUSAL`; do not claim it is a real allocator overcapacity event. Every unarmed operation follows production code. Do not inject fake codec/query errors or output rows.

### S3 — Add owner field and checked attachment

In `reader.rs`, import the segment-private cache type, add `postings_validation: PostingsValidationCache` to `VerifiedSegmentState`, and initialize it with Empty in `from_decoded`. Add no field to `DecodedMetadata` and no new metadata account. Update only the nearby ownership comments to acknowledge the bounded optional proof cache; underlying bytes/metadata remain immutable.

At the successful tail of `postings_for_entry`, attach the private binding from `self.shared.postings_validation` and its existing `access_budget`, with `entry.postings_offset`, `entry.postings_length`, `entry.doc_freq`. Bind only after the existing constructor/count check. With no access budget, return the same unbound reader. Existing extent casts/error precedence are outside B; do not opportunistically rewrite them.

### S4 — Add certified detail and fail-closed wrapper

Apply §4 literally:

- private PostingsReader fields for optional binding and clean history, initialized in all three constructors;
- private CertifiedDocFreq variant and frozen detail field in DocFreqPostingsReader;
- one conversion-time lookup and unchanged cached-previous-posting drop;
- the wrapper with clean=false before body, through optional publication, and no re-publication after prior EOF;
- original decoder body with exactly the three approved conditional omissions;
- `read_doc_id(detail)` and `finish(detail)` parameters only to guard their respective positional checks;
- updated API documentation describing full validation unless a valid owner-bound proof authorizes non-positional reuse.

Preserve every encoder and `validate_source_postings` body, all constructor parsing/check statements, ordinary decoding statements, frequency/work/limit formulas, `next`/`next_with` return types, and `advance`/`advance_with` bodies. Do not split into independently maintained full and fast decoder algorithms or introduce a trait-object call in their inner loops.

### S5 — Add prescribed acceptance without changing old tests

Add R01–R15 in a new `#[cfg(test)] mod perf07b_tests` at the end of reader.rs, using real containers and owner acquisition. Add Q01–Q04 inside the existing unified `c2_tests` module and P01 inside existing execute `c2_physical_tests`, reusing their private helpers. Append I01/I02 to the existing physical integration target and RF01 to the already-hosted RustFS target. Existing tests/helpers/ignore states are frozen. Any new helper is test-only, narrowly local to these cases and follows the fixture algorithms below.

There are **20 new unit registrations** (15 R + 4 Q + 1 P), **2 new FsDirectory registrations**, and **1 new ignored-by-default real RustFS registration**. No other new test registration is authorized. Table rows/calls are separate evidence from registration counts.

## 7. Expected files, protected files and source audit

### 7.1 Allowed changes

| File | Exact allowed delta |
| --- | --- |
| `crates/quervant-core/src/segment/postings.rs` | Private B types/cache/binding/fields, constructor field initializers, conversion/wrapper/three omissions, relevant documentation and cfg(test) observations/fault support. |
| `crates/quervant-core/src/segment/reader.rs` | One owner field/import/init, checked binding tail, nearby ownership comments, appended B test module. |
| `crates/quervant-core/src/search/execute.rs` | Appended P01/helper inside existing cfg(test) physical module only. |
| `crates/quervant-core/src/search/unified.rs` | Appended Q01–Q04/test-only helpers inside existing C2 module only. |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | Appended I01/I02 and their narrow test helpers only. |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | Appended RF01 and narrow helper only; preserve prior F1 body as admitted. |
| `docs/architecture/PERF07B_POSTINGS_VALIDATION_CONTRACT.md` | New delivered contract, distilled from §§3–5, explicit fallbacks/retention/error timing. |
| `docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md` | Append one B addendum and link; no historical rewriting. |
| `docs/ARCHITECTURE.md` | Append one scoped B qualification/link; annotate older unconditional all-position-validation prose as historical/pre-B, without rewriting formats. |
| `docs/PERF_OPTIMIZATION_ROADMAP.md` | B implementation/evidence status and link; A status reflects actual merge; dependencies C–I preserved. |
| `docs/pr-artifacts/perf-07-b/**` | Verbatim plan, report, bounded evidence/manifests/scripts and terminal-template documentation only. |

All other files are protected, especially score/work/memory/plan/typed/topk/cursor/error/limits, index/**, storage/**, objectstore/distributed crates, builder/encoder/format/dictionary/schema/metadata sources, old fixtures and historical evidence, Cargo files, toolchains, workflows and benchmarks/**. No new public feature or dependency.

### 7.2 Required source audit

Produce an auditable checklist with actual BASE_B and TESTED blob IDs and diffs, not a list of unchecked assertions. Check:

1. Only the six authorized Rust files changed; four of those are additions to test code only. Existing test functions/helpers are byte-identical to BASE_B.
2. All non-test search production is byte-identical, including `compute_stats`, `build_leaf_data`, `build_phrase`, C2/C3 visitors, collectors, scorers, projection and work/memory accounting.
3. All encoder/source-validator bodies and format/limit/error/public signatures are unchanged. Constructors add fields only; their parsing/check order remains intact.
4. The only decoder omissions are the three §4.3 cases and each is guarded by private CertifiedDocFreq. Safety preflights, doc/freq checks, cancellation-before-EOF and counter update order remain.
5. The only production creation of a binding is the checked segment-reader tail; the only production selection of CertifiedDocFreq is conversion after exact lookup and clean history.
6. No cache read/mutation or allocation was added inside per-posting processing. No position stream read/hash/skip/copy exists in the certified branch.
7. Metadata reservation precedes allocation; actual capacity finalization precedes Ready; Vec cannot grow after Ready; poisoned data is never recovered.
8. The clean flag is false through decoding and publication; any error/unwind disarms permanently; repeated EOF never inserts or retries; certified completion never refreshes FIFO.
9. Tests and faults compile out of normal builds. Existing counters and production telemetry are unchanged.
10. The full TESTED→FINAL diff contains only the authorized documentation/evidence paths. Normal-build source and test blobs at FINAL equal TESTED.

Run Appendix C for exact additive-test isolation and the frozen R01 body, and inspect the actual enclosing cfg(test) modules. Preserve its script hash and raw output. Review the two authorized production diffs separately against all ten audit items. An extraction ambiguity is a scoped STOP under D30, not permission to replace the checker or swallow a larger region.

## 8. Fixed unit fixtures and independent oracles

### 8.1 Codec fixture builder (test-only; not a query corpus)

Use a new local helper in reader `perf07b_tests` to build a genuine container with a deliberately specified postings body:

1. Use the existing `column_geometry_tests::fixture_schema()` and `doc(key)` plus `SegmentBuilder`, `Layout::Insertion`, `AnalyzerRegistry::builtin()` and default SegmentLimits to build `segment_doc_count` keys `k{index:06}`. No production builder changes.
2. Open/parse those bytes, obtain `schema().field_id("tag")`, and preserve all sections/features except the DICTIONARY/POSTINGS pair and the split/adaptive family selectors. `ContainerBuilder::new` supplies baseline feature 1/1; do not add it twice. Preserve other required/optional features, flags, auxiliary values and section bodies. Ensure the existing positional/postings feature is present when installing the new pair, using `FEATURE_POSITIONAL` from the current format module.
3. Select **Legacy / forced A3 Split / A5 Adaptive** from a local test enum. Encode the literal input postings with the corresponding existing `encode_postings_block`, `encode_split_postings_block`, or `encode_adaptive_postings_block`. Required family feature: none / `FEATURE_SPLIT_POSTINGS,1` / `FEATURE_ADAPTIVE_POSTINGS,1`, respectively. Never set both family features.
4. Install `encode_dictionary(&[(tag_field_id, entries)], &limits)` and the concatenated payloads as Dictionary/Postings sections with flags0/aux0, matching the real producer. Each entry has a unique sorted literal term, exact offset/length and input posting count. Preserve ordinary container digest generation through `ContainerBuilder::build`.
5. For corruption rows mutate the prescribed payload bytes before reconstruction; keep original dictionary extent/count unless that row expressly changes them. Rebuild checksums through the real container builder. Assert all pre-mutation layout guards and exact mutation count.
6. Create real `VerifiedSegmentState::build_cached` with budget `candidate_allowance_for_test(bytes, limits) + 65_536`, using checked addition. This fixed generous spare is used unchanged in RED and GREEN, so R01 has no dependency on production cache types before S2. Exact-C tests below use the separate prescribed account; do not substitute the 65,536-byte spare for their boundaries. Hold/reuse this Arc through `SegmentReader::from_shared`. The ordinary reference is an independently opened unmetered `SegmentReader::open` or a raw constructor with no binding.

These codec fixtures test genuine parser/reader/cache behavior. Their reconstructed postings need not agree with the original empty document field/norm content, so **do not run query/statistics acceptance on them**. §10/§11 use real writer/analyzer corpora with consistent norms. This separation prevents an artificial codec fixture from becoming a misleading search oracle.

For isolated table-budget tests only, reuse the established reader-test pattern: `VerifiedSegmentState::validate(...)`, while uniquely owned set its private `access_budget` to the test account, then create reader handles. Label those rows `ISOLATED_OPTIONAL_ACCOUNT`; they prove optional table accounting, not base-owner accounting. R09 separately exercises the actual `build_cached` production account/lifetime.

### 8.2 Literal valid postings family

For posting count `N`, use `segment_doc_count = 2*N`, `doc_id = 2*i`, `freq = 1 + i%3` for `i=0..N`. Positional occurrences for `j=0..freq` are exactly:

```text
position = 1 + 2*j
position_length = 1
value_index = j
start_offset = 4*j
end_offset = 4*j + 1
```

For doc-only variants, keep the same positive frequencies and use an empty occurrences Vec. The independent oracle is this literal input vector. Full decode must equal every input Posting; DocFreq must equal the literal `(doc_id,freq)` projection in order. The oracle must not be another copy of the decoder.

| N | 1 | 2 | 127 | 128 | 129 | 257 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Sum frequencies F | 1 | 3 | 253 | 255 | 258 | 513 |
| Ordinary positional component reads and bytes, 5F | 5 | 15 | 1265 | 1275 | 1290 | 2565 |

Every positional component is one-byte canonical LEB128 in this fixture. Document varint width may change at block boundaries and does not enter the positional count.

### 8.3 Tiny corrupt fixtures with fixed byte guards

For the two-document semantic corruption fixture, use `segment_doc_count=4`, IDs `[0,2]`, frequencies `[2,2]`, and each document's two occurrences:

```text
(position,length,value,start,end) = (1,1,1,0,1), (2,1,2,2,3)
```

All five encoded fields per occurrence are one byte. Before mutation assert the exact header/length/stream grammar below:

| Family | Original extent | Header/stream bounds | Last occurrence's five fields |
| --- | ---: | --- | --- |
| Legacy | 41 bytes | Header 17; interleaved two records | bytes 36..41 |
| A3 split | 120 bytes | Header 56; docs 56..58; freqs 58..60; positions 60..80; directory 80..120 | bytes 75..80 |
| A5 compact short | 31 bytes | Header `[7,1,2,4,2,2,20]`; docs 7..9; freqs 9..11; positions 11..31 | bytes 26..31 |
| A5 singleton counterpart | 18 bytes | One doc 0, freq 2; header `[5,1,2,1,1,10]`; docs 6..7; freq 7..8; positions 8..18 | bytes 13..18 |

Here and throughout, `a..b` denotes an exclusive-end range. A fixed-byte test must assert the valid source byte before replacement. Do not rewrite an offset when a guard fails.

### 8.4 The real error-resumption counterexample

R05 uses this complete **25-byte** A5 compact payload, not an injected error:

```text
header:    [7,1,2,2,3,3,12]
docs:      [0,1,1]
freqs:     [1,1,1]
positions: [0x80,0x00, 1,1,0,0,1, 1,1,0,0,1]
```

Set segment_doc_count=4 and dictionary doc_freq=2. Constructor counts/extents are legal. `80 00` is an overlong positional varint. Existing behavior on **the same cursor** is:

| Call | Result | docs_read / previous / observed frequency after call |
| --- | --- | --- |
| 1 | `InvalidVarint { context:"position delta" }` | 0 / None / 0 |
| 2 | `Some((doc_id:1,freq:1))` | 1 / Some(1) / 1 |
| 3 | `Some((doc_id:2,freq:1))` | 2 / Some(2) / 2 |
| 4 | `None` with all streams exhausted | 2 / Some(2) / 2 |

The resumed sequence attempts 11 positional components and consumes 12 positional bytes. This is why successful EOF alone is insufficient. Preserve these existing results; require zero insertion and a fresh cursor on the same owner to fail with the original first-call InvalidVarint. Do not “fix” public post-error cursor semantics in B.

## 9. Reader/codec acceptance: exactly R01–R15

All names below are new registrations in `segment::reader::perf07b_tests`. Each matrix prints completed row IDs/counts derived only after its assertions. Helpers are not extra test registrations. Every table must execute completely; no silent skip for an unsupported planned fixture.

### R01 — `perf07b_r01_reuse_reads_no_positions` (immutable RED witness)

Use §8.2 A5 positional N129, a real admitted owner and two fresh SegmentReader handles sharing that owner. For each traversal collect every literal DocFreq pair and call again until terminal None. First traversal must read 1290 positional components/bytes. Reset only observations; second traversal must have identical literal pairs and **zero** positional component/byte reads. Put the named failure assertion `PERF07B R01 warm positional reads must be zero` after all semantic/first-use assertions. At RED, expected observed warm count 1290 versus0, exactly one selected failing test, exit 101. At GREEN, zero. Do not add an eligibility assertion before this failure that depends on not-yet-implemented code. Freeze this witness body and its input after RED.

### R02 — `perf07b_r02_format_boundary_matrix`

Run all 3 families × 2 occurrence modes × 6 N values from §8.2 = **36 rows**. Per row run five complete traversals: raw Full, raw DocFreq, cold owner DocFreq, repeated owner DocFreq, and owner Full after reuse = **180 traversals**.

Assert literal pairs/full occurrences; exact constructors/markers/counts; first positional reads5F; zero occurrence-vector reserves/clones in every DocFreq call. Eligible positional rows (forced split/A5) have second owner DocFreq reads0/hit1. Legacy positional remains5F/hit0. All doc-only reads0/hit0 and allocate/insert no proof. Owner Full remains5F and literal occurrences, regardless of a ready proof. Raw constructors always remain ordinary and never seed an owner. Preserve the existing full-mode allocation/clone witnesses.

### R03 — `perf07b_r03_terminal_publication_boundary`

Use fresh A5 two-posting owners for five explicit histories: no next call then drop; one Some then drop; exactly two Some then drop; complete two Some plus None; complete then two repeated None calls. The first three leave no entry/admission and no new retained charge. The fourth admits/inserts exactly once. Repeated EOF does not insert, refresh FIFO, retry a publication miss or increase charge. On each incomplete owner's next fresh complete traversal, validate positions normally and publish only on its terminal None. Include an absent-term lookup on a genuinely empty built segment as a separately labelled control: None, no cache allocation. Count histories5 plus control1 explicitly.

### R04 — `perf07b_r04_cancel_and_unwind_disarm`

For A5 positional N2, cancel once at each of the three original call boundaries (first record, second record, terminal EOF). For each cold case, require exact Cancelled, then disable the cancellation source and continue **that same cursor** to completion; no insertion is permitted. Fresh uncancelled traversal on the same owner can certify, and its successor reads no positions. Repeat the three boundary cases with a proof already bound at conversion: existing proof survives and subsequent uncancelled traversal is positional-read-free. No new polling is authorized.

Add one `BeforeReadBody` panic caught by the test around the same cursor. The arm must reset after catch; resume that cursor to EOF and require no insertion. A new cursor recovers. This is seven explicit histories (3 cold + 3 ready + 1 panic), not seven proof publications. A cursor already carrying a valid CertifiedDocFreq proof may keep that detail after cancellation; only learning eligibility is permanently disarmed.

### R05 — `perf07b_r05_error_resume_never_certifies`

Execute §8.4 exactly, first through ordinary DocFreq and in a separate fresh owner through Full. Require the exact Err→Some(1,1)→Some(2,1)→None sequence, complete literal occurrences on Full's two successful records, 11 positional attempts/12 bytes, zero insertion and zero optional table retention. Then open a new reader/cursor on each **same** owner/extent: first call must still produce InvalidVarint at position delta. Two histories. This test must fail an implementation that publishes merely because finish returned Ok after an earlier error.

### R06 — `perf07b_r06_conversion_and_proof_timing`

Use A5 positional N129 and test six isolated histories:

1. Cold Full first Some then convert before any other proof: DocFreq continues from the next record; remaining validation is ordinary; full complete history may publish at EOF.
2. Pre-certified owner, Full first Some then convert: literal prefix once, remaining128 pairs only, no additional positional reads after conversion, no reinsert.
3. Pre-certified owner, sequential `advance_with(256, NeverCancel)` then convert: target is doc 256, conversion must not re-emit it; next returns None. Preserve current sequential work and Full occurrences.
4. Open a bound reader before another cursor completely certifies, then convert: the single conversion lookup may hit and remaining reading is certified.
5. Convert cold first, then another cursor certifies: the first DocFreq cursor remains ordinary for its entire remaining traversal, with no midstream upgrade.
6. An early Cancelled error on Full, followed by another cursor's complete certification, then conversion: prior-error cursor remains ordinary and never publishes.

Reset observations around specified prefixes/suffixes and compare exact remaining `(doc_id,freq)` sequences. Keep original next/advance cancellation semantics. The cold-open barrier for concurrency tests is **after conversion**, not merely after creating PostingsReader.

### R07 — `perf07b_r07_owner_extent_feature_and_limit_identity`

Use independent real owners/constructors, never mutate bytes/limits in a published owner. Execute these eight rows:

| Row | Construction | Required result |
| --- | --- | --- |
| Same owner clone | Certify then reopen with Arc clone | Exact hit; zero positions. |
| Same bytes, distinct owners | Build two owners from same Arc bytes | Second owner's first read is ordinary; no shared key/table. |
| Different extent, same counts | Two positional terms in one container, equal df/length, distinct offsets | Certifying first does not certify second. |
| Wrong dictionary df | Clone entry and change df, leave extent | Existing `Corrupt {context:"postings",detail:"dictionary doc_freq does not match posting count"}` before binding/reads. |
| Same exact extent/df, different term string | Clone entry, alter term only | Existing API remains usable; same byte fact may hit. |
| Rechecksummed bad owner | Good owner certified; equal-length second owner has late zero position length | Second owner returns exact real corruption; no cross-owner hit. |
| Entries limit | §8 tiny owner with segment_doc_count=4, two postings freqs[5,1]; generous owner then same bytes under `with_max_decoded_entries(4)` | Strict owner opens under its actual limits and first posting fails `LimitExceeded{limit:4,requested:5}`; no borrowed proof. |
| Occurrence-allocation limit | One posting doc 0, segment_doc_count=2, freq 2048, valid occurrences; generous owner then same bytes under `with_max_single_allocation(65536)` | Existing occurrence preflight fails `LimitExceeded{limit:65536,requested:81920}`; no borrowed proof. |

The last two use a **minimal one-keyword-field schema with indexed/nonstored/noncolumnar options**, two/four physical docs, and otherwise ordinary minimal built container sections, to avoid unrelated column/schema allocation limits; check owner construction succeeds before invoking postings. Their 40-byte Occurrence is five u64 fields; assert `size_of::<Occurrence>()==40`. If the minimal fixture encounters an earlier baseline limit, stop that row as a fixture/plan incompatibility rather than raising its ceiling. R02 already covers feature dispatch; these rows establish owner isolation with complete differing limits.

### R08 — `perf07b_r08_admission_refusal_and_capacity`

Use the isolated optional account from §8.1, real valid eligible bytes, C from §3.4, and six rows: cap 0; cap C-1; cap C; no access account; injected refusal BeforeTableAllocate; injected finalize refusal C+1. Every first full traversal succeeds with ordinary positional reads. For cap C, if actual capacity is 64, require one admitted table, later hit with zero positions and used==C. If the allocator actually returns capacity above 64, require sticky refusal, used 0 and ordinary repeat; print `ACTUAL_CAPACITY_EXCEEDS_ALLOWANCE` with requested/actual capacity. That is the sole predefined conditional row: the fallback passes its semantic check, but certified-path acceptance remains blocked on that environment under D08. Never report the zero-position gates passed without their real admitted runs. Cap 0/C-1 and the injected refusals become sticky Unavailable, used 0; repeat remains ordinary and does not retry allocation. No account remains unbound, used 0/no admission attempt. Every row compares literal values to the independent reference. Drop last owner and assert budget 0.

BeforeTableAllocate refusal is after reserve+charge and proves cleanup. BeforeTableFinalize refusal is after a real bounded allocation and proves actual meter finalization refusal. Never relabel either synthetic refusal as an OS allocator failure. Do not change allocation size/allowance if measured capacity exceeds C; the authorized result is refusal.

### R09 — `perf07b_r09_real_owner_reservation_lifetime`

Use genuine `build_cached` owner accounting. Record base retained usage B0 before any postings read and require B0>0. Complete a valid term: usage becomes B0+C_actual. Drop cursors and temporary reader handles while retaining an owner clone: unchanged. Release the original owner while a reader still owns it: unchanged. Drop the last reader/owner: exactly 0. Use Weak to assert owner lifetime where useful; it must not retain the owner itself. Repeat on a second genuine `build_cached` owner and arm the one-shot `BeforeTableAllocate` refusal after successful reserve/charge. Require B0 before and after the refused publication, no retained table charge, ordinary same-owner repeat, and zero after last drop. Do not try to force this by choosing total cap B0+C-1: the earlier conservative parser allowance may require more than B0. Assert `VerifiedSegmentState: Send + Sync` at compile time. No extra snapshot ownership or unmetered production retention is introduced.

### R10 — `perf07b_r10_fifo_bound_and_captured_proof`

Build one real container with 65 literal sorted terms `t000` through `t064` inclusive, each with separate valid A5 two-posting payload and equal df/length. Fully validate term indices 0..64: occupancy=64, one table allocation and fixed capacity/charge, next 0. Read/hit term 0 without reordering; also perform one ordinary forced-validating duplicate completion and require no insertion/next change. Bind a term 0 certified cursor and keep it alive. Complete previously uncached term 64: evicts 0, keeps 1, occupancy=64/charge unchanged, next 1. The held term 0 cursor still finishes with zero positional reads and no reinsert. A newly opened term 0 cursor must be ordinary, fully validate, insert, evict 1 and leave next 2. Assert exact occupied key sets at every boundary; never infer FIFO from count alone.

### R11 — `perf07b_r11_concurrent_first_use`

Two worker threads receive clones of one verified owner and each construct their query-local SegmentReader inside its own thread. Each opens **and converts** the same cold term before a two-party barrier; both then drain real DocFreq cursors. Gather each thread's literal results and TLS counts. Both validate 5F positions; after joins there is one table, one exact key, one charge, no duplicate retained allocation. Which worker publishes is immaterial. A later single-thread read hits with zero positions. No sleeps, process-global counters or serialized whole-test mutex. Do not demand one total validation pass under concurrent first use; the chosen design explicitly permits two.

### R12 — `perf07b_r12_contention_poison_and_unwind_release`

Four states/cases, all with valid data:

- Hold an Empty cache lock from the parent test; worker converts and fully drains while lock is held. It must finish through ordinary validation and skip publication. Use a channel to receive completion before releasing the lock; a 5-second receive timeout is a deadlock safeguard, not a performance assertion. On failure release lock and join before panicking. After release a new reader can validate/publish.
- Repeat with Ready held: worker must miss conservatively, succeed normally and leave ready keys/charge unchanged; later unlocked lookup hits.
- Poison a Ready cache in a joined test thread. Fresh reads validate ordinarily, succeed and never trust recovered data. Charge remains until owner drop, then 0. Do not call clear_poison.
- Panic under the publication lock at BeforeTableFinalize, caught by the test. The temporary meter/vector release their charge; the cursor stays disarmed and the cache is untrusted. A new reader succeeds by ordinary decoding; no entry is fabricated. Final owner drop leaves0.

Count four completed cases. Every worker returns its observations and uses real decoding. A poisoned optional cache is not an introduced public Corrupt error.

### R13 — `perf07b_r13_real_positional_corruption_matrix`

Apply each of six mutations to all three two-doc families in §8.3 and the singleton counterpart: **24 rows**. Use two fresh cursors on the same admitted owner per row; both must fail identically and no proof may be inserted. Also compare to a separately opened ordinary/unbound reference with the explicit expected error below. No broad `is_err`/substring-only acceptance.

| Mutation to last occurrence | Exact expected error |
| --- | --- |
| Position delta→0 | `NonMonotonePosition{doc_id:2}`; singleton doc_id=0. |
| Position length→0 | `Corrupt{context:"postings",detail:"zero position length"}`. |
| Value index→0 after earlier value1 | `Corrupt{context:"postings",detail:"value index decreased"}`. |
| Start offset→4 while end3 | `Corrupt{context:"postings",detail:"start offset exceeds end offset"}`. |
| Final end-offset byte→0x80 | `Truncated{context:"end offset",needed:1,available:0}`. |
| One extra positional byte, correctly framed | Split/compact: family context `"split postings"` / `"adaptive postings"`, detail `"position stream trailing bytes"`; legacy context `"postings"`, detail `"1 trailing bytes"`. |

For the last row: Legacy appends one byte. Split inserts it immediately before the directory and updates u64 pos_stream_len at header offset 48 from 20 to 21. Compact short changes header byte 6 from 20 to 21 and appends; singleton changes header byte 5 from 10 to 11 and appends. Container/entry lengths are rebuilt accordingly. Do not accidentally produce an earlier length/digest error and count it as positional acceptance.

### R14 — `perf07b_r14_terminal_directory_and_competing_faults`

Eight rows:

1. Tiny split fixture declared freq_total=4→3 at u64 header offset 24, actual frequencies remain[2,2]: exact `split postings / frequency total mismatch` at EOF.
2. Tiny adaptive short declared freq_total=4→3 at header byte 3: exact `adaptive postings / frequency total mismatch` at EOF.
3. A3 split 129 postings, doc IDs 2*i, segment_doc_count=258, each freq 2 with §8.3's occurrences. Guard total 1685, docs 130/freqs 129/positions 1290/directory 80. The second block directory's pos offset is1280 at payload bytes 1677..1685; replace only that little-endian u64 by 1281. Constructor must succeed; at posting ordinal 128 return `Corrupt{context:"split postings",detail:"block position offset mismatch"}` after 1280 positional component reads/bytes. No proof.
4–6. Each tiny family: first frequency→0 plus later zero position length. Return `ZeroFrequency{doc_id:0}` before any position read or later fault; no proof. Guard actual first frequency offset: Legacy18; split 58; compact short9.
7. Feed a tiny compact-short payload to raw `new_split`: exact `split postings / invalid occurrence marker`, no fallback or proof.
8. Feed a valid forced-split positional count 128 payload to raw `new_adaptive`: exact `adaptive postings / noncanonical split posting count`, no fallback or proof.

Use typed pattern matches for variants/fields; context/detail are exact. The last two are constructor compatibility rows, not proof reuse rows. For each mutable-cursor row, stop and drop that cursor immediately after the first prescribed error, assert no proof, and repeat from a fresh cursor with the same exact expected error. Do not add an unspecified resumption loop here; R05 alone owns the fixed error-to-successful-EOF history.

### R15 — `perf07b_r15_deterministic_input_differential`

Run exactly 64 deterministic case numbers 0..64, each across Legacy/Split/Adaptive: **192 rows**. This is arithmetic enumeration, not a custom PRNG. Let N come from `[1,2,3,7,31,127,128,129,257][case % 9]`, doc_id=`3*i + case%3`, segment_doc_count=`3*N+3`, freq=`1+(i+case)%7`. Occurrence j: position=`1+2*j`, length=`1+j%2`, value_index=`j/2`, start=`3*j`, end=`3*j+1`. All are independently specified valid input data.

Compare raw Full to the complete literal input, cold owner DocFreq to its literal pair projection, and repeated owner DocFreq to the same pairs. Ordinary positions equal5*input frequency sum; eligible warm rows equal0, legacy warm remains5F. Include complete EOF and exact cache-hit/no-hit assertions. Log the failing case number/family and stop on mismatch; never change the arithmetic or reduce row count. No new fuzzing/property-testing dependency.

## 10. Query, error-order and logical-resource acceptance

Append these tests to the existing test modules so they can reuse actual helpers. No production search edit. Ordinary/reference comparisons always hold query, snapshot, limits, duplicate policy and scoring route constant; only `ForceValidationGuard` changes positional validation reuse. A forced ordinary traversal may publish a proof; never run it first and then call the next read “cold.”

### Q01 — `perf07b_q01_query_shapes_and_nonpositional_reuse`

Inside unified `c2_tests`, for each shape below and both Asc/Desc create a fresh `Fixture::new(&[documents(40)])`. Its actual corpus has grp/common everywhere, even body `alpha beta`, odd body `gamma delta`, key/doc_id `doc{index:06}`, persisted norms and all-live state. K3, `doc_id_sort(direction, MissingValuePosition::Last)`, the existing `request` helper/projection Fields(doc_id), default duplicate config. Guard those corpus facts before asserting counts.

| Shape | Actual Query | Matching indices / total | First ordinary and forced-reference position varints/bytes | Repeated ordinary position varints/bytes / hits |
| --- | --- | --- | ---: | --- |
| keyword | `term_common()` | 0..40 / 40 | 200 | 0 / 1 |
| text | `term_body()` | even 0..40 / 20 | 100 | 0 / 1 |
| and | `Query::And(vec![term_body()])` | even / 20 | 100 | 0 / 1 |
| prefix | `Query::Prefix { field:"body".into(), prefix:"alp".into() }` | even / 20 | 100 | 0 / 1 |
| or | `Query::Or(vec![term_body(), Query::Term { field:"body".into(), value:FieldValue::Text("gamma".into()) }])` | 0..40 / 40 | 200 | 0 / 2 |
| phrase | `Query::Phrase {field:"body".into(),terms:vec!["alpha".into(),"beta".into()]}` | even / 20 | 200 | 200 / 0 |
| reverse phrase | Same with terms beta,alpha | empty / 0 | 200 | 200 / 0 |
| absent | `term_absent()` | empty / 0 | 0 | 0 / 0 |

For each row/direction perform, in order: first ordinary request; forced-validating identical request; ordinary identical reuse. Reset only B observations before each. Assert the literal total, ordered first K keys, full projected doc_id values and actual counters; forced-reference cache_hits must be0. Compare entire `UnifiedResponse` with existing `c3_assert_full_response`, including explicit score bits, complete cursor and aggregation. Nonempty rows have a next cursor; empty rows have no hits/cursor. Scores are still returned normally.

Complete **16 rows / 48 actual searches**. Different direction starts with a fresh fixture, so each claimed first read is actually cold. Phrase rows prove continuing positional work, not a regression to be optimized away.

### Q02 — `perf07b_q02_query_limits_and_same_snapshot_recovery`

Use `Fixture::new(&[body_documents(12)])`, `request_asc(term_body(),10)`, default duplicate config. Keep the exact helper's **Keyword doc_id sort**, not numeric n-sort; its resource oracle depends on that collector shape. Alpha total frequency 30; all 12 match. Existing C3 resource contracts give candidate entries36 and bytes 1536 for this shape. First obtain a healthy control under E36/B1536/S30, assert literal first ten keys, total 12, fields, scores and cursor; this primes the actual proof.

| Row | Entry cap | Byte cap | Scanned cap | Exact outcome |
| --- | ---: | ---: | ---: | --- |
| E | 35 | 1536 | 30 | `ResourceLimit{limit:35,requested:36}` |
| B | 36 | 1535 | 30 | `ResourceLimit{limit:1535,requested:1536}` |
| S | 36 | 1536 | 29 | `ResourceLimit{limit:29,requested:30}` |
| X | 36 | 1536 | 30 | Complete response equal to control. |

Run each primary row under forced validation and ordinary certified mode, same snapshot. Forced primary reads150 positional varints/bytes; certified reads0/hit1. The scanned one-under error occurs after decoding the last posting, so the reference still reads all 30 occurrences. Compare exact typed error/payload or complete response/score bits.

After each failed primary, drop forcing guard and immediately execute X on the same snapshot, requiring complete control equality and zero position reads. Do not rebuild/clear the snapshot. Counts: **8 primary + 6 recovery + 1 control = 15 searches**. This is request recovery; direct same-ledger recovery is P01, not an inference from public request construction.

### Q03 — `perf07b_q03_cancel_poll_parity`

Reuse the existing C3 U10 setup exactly: `Fixture::new(&[body_documents(40)])`, `request_asc(term_body(),3)`, `exact_set_config_threshold_one()`, existing `CancelAfter`. Keep normal production scoring selection; compare B ordinary/certified access only.

1. Healthy ordinary control: total 40, keys 0/1/2, complete response and actual C3 score calls 3. Prime real owner.
2. Forced-validating probe with `cancel_at=0`: derive P from its real callback count; require `0<P<=4096`. Its complete positional count is500 (frequency sum 100). Never tune P or import historical P96 as a new observed fact.
3. Certified probe: exact same P, response/score bits, position reads0. Reset counters between probes.
4. For every `cancel_at` in `1..=P+1`, use fresh cancellation objects and run both modes on the same snapshot. Require identical actual poll counts. For 1..P both return exactly SearchError::Cancelled and no partial page. P+1 succeeds, fully equals control and has unchanged score bits. Certified mode always reads0 positions; the ordinary cancelled prefix is observed, not assigned an invented fixed count.
5. Pre-cancelled CancellationFlag in both modes returns Cancelled. One healthy same-snapshot certified recovery fully equals control and still reads0 positions.

Report P cancellation pairs, one success pair, two probes, two pre-cancelled calls and control/recovery. The exact total search count is `2*(P+1)+6`. Preserve existing cancellation boundaries and restore all guards; no added polls or test-thread workaround.

### Q04 — `perf07b_q04_position_corruption_and_error_precedence`

Use the actual U12 corpus: `documents(30)` plus `other_documents(2,30)`, one segment, `request_asc(term_common(),3)`. Use `CopiedSegment`, `c2_f1_snapshot`, `c2_f1_run_snapshot`, `u12_corrupt_doc_key`, `u12_corrupt_sort_column`. The historical run helper hardcodes default limits; preserve it. For Early-cap+P29 alone, construct the same `UnifiedSearcher::new(snapshot, &fixture.schema, &fixture.registry, SearchLimits::default().with_max_scanned_posting_occurrences(5).unwrap())`, apply `TopKDuplicateConfig::default()`, and call `.search(request, &Budgets::new(), &NeverCancel)` directly from the new test. Do not modify or overload the old helper. Verify physical key indices 0..32, doc_count=32, grp/common df30, persisted norms/all-live mask and the real per-term extent.

The native grp/common payload must have length 218 and header `[7,1,30,30,30,30,0x96,0x01]`. Docs 8..38, freqs 38..68 all 1, positions 68..218. Change exactly relative payload byte 214 (`68+29*5+1`) from 1 to 0: final posting's position length. Rebuild genuine container digests with `CopiedSegment::rebuild`. A separate unmetered full-reader probe must accept doc IDs 0..29 then return zero-position-length on doc 29; it cannot prime the query owner.

| Row | Bytes / limits | Exact primary error | Positional reads on first / repeated / forced attempt |
| --- | --- | --- | --- |
| P29 | Final position length 0 | `SearchError::Segment(SegmentError::Corrupt{context:"postings",detail:"zero position length"})` | 147 / 147 / 147 |
| P29+D0 | P29 plus key 0 InvalidUtf8 | Same position error wins | 147 / 147 / 147 |
| C0+P29+D0 | Also eager keyword-column corruption | Existing `SearchError::Index(IndexError::Segment(SegmentError::InvalidUtf8{context:"keyword"}))` | 0 / 0 / 0 |
| D0 | Key0 corruption only | `SearchError::Segment(SegmentError::InvalidUtf8{context:"doc key"})` | 150 / 0 / 150 |
| Early-cap+P29 | P29 with `with_max_scanned_posting_occurrences(5)`, otherwise default limits | `SearchError::ResourceLimit{limit:5,requested:6}` precedes late corruption | 30 / 30 / 30 |

Use actual enum imports/nesting from the existing U12/C3 assertions. Each number applies to both varint attempts and bytes in this one-byte corpus. For every row run ordinary first attempt, ordinary same-snapshot repeat, then forced validation. No candidate callback completes on any of these error rows; use the existing callback observation, not response absence alone. P29 and Early-cap rows insert no proof and never hit. C0 has no postings access. D0's first complete postings traversal may insert, its repeat must hit and still expose the later key error, and forced validation rechecks positions.

Before/after the matrix run a healthy same-query control. For each of the five mutated row snapshots run the absent-group query as a separately counted control: successful empty response without damaged postings/key access except C0, which retains its eager column error. Counts: **5 rows / 15 primary searches**, plus 5 absent controls and2 healthy controls = **22 searches**; direct codec probes are separately identified. This row set specifically rejects eager prevalidation that would move P29 ahead of the earlier scanned cap.

### P01 — `perf07b_p01_certified_work_and_ledger_parity`

Inside execute `c2_physical_tests`, reuse `index(20)`, `strict_inputs`, `make_budget`, real reader, existing eager/deferred visitors and the genuine deferred certificate. Mask physical indices divisible by 3 as in P05/P01. Literal live IDs are `[1,2,4,5,7,8,10,11,13,14,16,17,19]`. All20 physical frequencies1; query total work=`20*(1+1)+13=53`. Prepare inputs outside measurement; masked stats may legitimately prime proof. Ensure actual complete priming, never fabricate a ready entry.

Run each row with both eager/deferred visitors and forced/certified DocFreq: **24 primary calls**.

| Total cap | Scanned cap | Exact error | Callbacks | Total used | Forced positional reads/bytes | Certified |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| MAX | 10 | ResourceLimit10/11 | 0 | 20 | 55 | 0 |
| MAX | 19 | ResourceLimit19/20 | 0 | 38 | 100 | 0 |
| MAX | 20 | success | 13 | 53 | 100 | 0 |
| MAX | 21 | success | 13 | 53 | 100 | 0 |
| 52 | 20 | ResourceLimit52/53 | 0 | 40 | 100 | 0 |
| 53 | 20 | success | 13 | 53 | 100 | 0 |

Success emits the literal live order, matched_count13, deferred tf1, and eager scores with the same bits as the existing real scorer/reference. Every outcome leaves segment_entries, segment_bytes, global_bytes exactly 0. Immediately run ordinary successful total 53/scanned20 recovery on the **same budget variable and same reader**, with a fresh work meter, verifying IDs, exact total 53, all ledgers0 and positions 0. That is24 recoveries, **48 evaluator calls**. No decrease in candidate/work charges is claimed from proof reuse.

## 11. Real-boundary integration acceptance

### I01 — `perf07b_i01_real_fs_scores_consumers_and_cursors`

Append to `tests/perf06_c2_physical.rs`. Use `reopen_scoring_corpus("perf07b-i01",260,6)` to build/commit/close/reopen a real FsDirectory corpus. This creates six-doc and254-doc segments, exercising compact-short and split payloads without assuming manifest order. Guard `(0..260).map(scoring_dl).sum::<u64>() == 1170`.

For five query shapes × Asc/Desc, K10, doc_id sort and `scoring_projection()`, obtain page1 and page2 using the full first-page cursor; repeat both exact requests on the same snapshot with the original `after` values.

| Shape | Literal membership/total | Score oracle |
| --- | --- | --- |
| Text alpha | all 260 | Existing scalar `scoring_oracle(tf(i),dl(i),260,260,1170)`, exact bits. |
| And([Text alpha]) | all 260 | Same exact scalar bits. |
| Prefix body/al | all 260 | Same exact scalar bits. |
| Keyword grp/common | all 260 | `scoring_oracle(1,1,260,260,260)`, exact bits. |
| Phrase body [alpha,alpha] | `i%4 != 0`, total 195 | Literal independent membership; exact score-bit equality on identical repeats. |

For each hit assert input-derived key, full doc_id/body fields and order; for each page assert total, generation/view, full cursor/aggregation. Same-snapshot repeated responses must be fully equal, with a separate explicit score-bit vector comparison. Both pages have10hits and another cursor. **10 combinations / 40 searches / 400 per-hit checks / 20 full-response pairs.** These are black-box boundary tests; do not import cfg(test) counters or call every shape's first pass cache-cold.

### I02 — `perf07b_i02_real_fs_pit_mutation_compaction_reuse`

Reuse `reopen_scoring_corpus("perf07b-i02",40,6)` and source-verified `p07a_i02_pages`/literal oracles. Use alpha, K10, ascending doc_id, full scoring projection. Old statistics: n=df40, total_length=180. Perform exactly A's existing lifecycle mutation: delete s0002; upsert s0006 with `P07A_I02_UPDATED_BODY` (alpha4/gamma2, length 6); insert `scoring_document(40)`; commit/refresh. Updated count 40, total_length=178. Compact/commit and reopen with actual Index/FsDirectory APIs; compacted snapshot has one segment.

| Phase | Four-page walks | Required comparison |
| --- | ---: | --- |
| Old snapshot, first and repeat | 2 | Full vector equality and explicit score bits. |
| Updated snapshot, first and repeat | 2 | Full equality; s0002 absent, s0040 present, s0006 fields/score updated. |
| Held old snapshot after mutation | 1 | Full equality with original old result. |
| Compacted/reopened snapshot, first and repeat | 2 | Full equality within new snapshot; updated logical semantics retained. |
| Held old snapshot after compaction | 1 | Full equality with original old result. |

**8 walks / 32 successful searches / 320 per-hit checks.** Add one stale-cursor request using old page1 cursor on updated snapshot: exact `SearchError::Query(QueryError::InvalidQuery(InvalidQueryReason::CursorPitMismatch))`.

Across updated-versus-compacted snapshots compare exact hits/fields/score bits/totals/aggregation; for present cursors compare last_key, last_sort_values and last_score while separately requiring `cursor.snapshot_binding() == snapshot.binding_id()` for each present cursor. Assert `response.generation == snapshot.generation()` and `response.view_ordinal == snapshot.view_ordinal()` independently. Full cursor identity is required within the same snapshot, not across distinct snapshots. Cursor presence alone is insufficient. This test proves isolation, not C's future removal of N-sized live-state work.

### RF01 — `perf07b_rf01_real_rustfs_lexical_cold_and_warm`

Append one `#[test] #[ignore = "requires a running pinned RustFS instance"]` body to `tests/pr15g_b_rustfs.rs`, using its real `run(async { ... })`, `require_env`, `schema`, `registry`, `document`, `request`, `search`, `keys` helpers. It is automatically included by the existing hosted RustFS target; no workflow edit.

Use task-unique prefix `perf07-b/rf01-<pid>-<run_id>` and workspace `quervant-perf07b-rf01-<pid>-<run_id>`. Real S3ObjectStore/RustFS, real RemoteIndex. Insert 260 docs via existing document helper: key d00000..d00259; title alpha repeated1+i%4 followed by gamma repeated i%5; n=i; tag=t{i}. Commit generation1. Drop index/writer, remove only that task-owned disposable workspace, then `RemoteIndex::open_existing` on the committed remote prefix. Require one segment, doc_count=260, generation1. Complete segment materialization remains unchanged.

First pass contains 14 exact requests:

- Term title/alpha; Prefix title/al; Phrase title [alpha,alpha], each Asc/Desc n-sort, K10, page1 and page2 =12 requests.
- Keyword tag/t7, Asc n-sort K10 =1 request.
- Absent Text title/never =1 request.

Projection is title,n,tag. Main term/prefix total 260; phrase total 195 with literal `i%4!=0`; singleton total 1/keyd00007/no cursor; absent total 0/empty/no cursor. Assert each hit's complete generated fields/order and every response generation/view. Copy the existing scalar BM25 test expression/operation grouping into a narrow local oracle: term/prefix use tf1+i%4, dl1+i%4+i%5, df=n260,total 1170; singleton tf1,dl1,df1,global live n260,tag-field token-length sum 260. The numeric n field is unrelated to that token-length sum. Compare exact bits. Phrase uses independent literal membership and explicit repeated score-bit equality.

Keep all 14 exact requests including actual page cursors and all 14 full responses. Capture provider request total only after all 14 complete. Repeat those exact requests on the same snapshot: full response/cursor equality, explicit score-bit arrays, and no added provider requests. **28 successful requests / 14 complete response pairs / 242 per-hit checks.** Observed provider requests are separate from local positional decoding; zero additional GETs is not evidence of zero positional network bytes.

Drop readers/index before deleting the task-owned workspace. Do not delete authoritative remote objects outside the task-owned test bucket/prefix. The local harness may remove its own container/bucket; never clean a shared service.

### 11.1 Required RustFS topology and commands

Use the current CI-pinned image exactly:

```text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Prefer an available Podman runtime, otherwise Docker, for one task-owned container with host `127.0.0.1:19007` mapped to container9000. Test credentials are `quervanttest` / `quervantsecret`. Set task-unique container/bucket/workspace names. Export `QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007`, `QUERVANT_RUSTFS_REGION=us-east-1`, `QUERVANT_RUSTFS_BUCKET=<task-owned-name>`, `QUERVANT_RUSTFS_ACCESS_KEY=quervanttest` and `QUERVANT_RUSTFS_SECRET_KEY=quervantsecret` for only the real-service commands. Never print pre-existing real credentials or repurpose HOME/CODEX_HOME.

Check port19007 before launch; if occupied by an unrelated service, do not stop/reconfigure it or select another unprescribed port. Defer real-service acceptance and continue local independent work. Wait for `/health` with at most30 probes, curl max-time2 seconds and2 seconds between probes; preserve launch/health outcome. Missing runtime, image pull, service or credentials is an environment blocker, not permission to fake RustFS or skip its acceptance gate.

Run the **whole existing target**, which includes the new body and both prior bodies, serially against the service:

```sh
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
```

Require the three named real bodies in pr15g_b_rustfs, no failures/ignored skips in that invocation, and the retained B1 body in its own target. An all-features compile/default ignored test summary does not satisfy this requirement. Preserve actual test-body lines/counts and service identity. Remove only the task-owned container after evidence is captured, on success or failure. CI separately runs the unchanged broader remote regression topology, including adapter/fault paths.

## 12. End-to-end execution sequence

Execute these stages in order. A deferred service/CI gate does not authorize skipping independent stages; it changes the final disposition. A hard source/semantic stop prevents dependent implementation or delivery. Use the rules in §15, not an improvised exception.

### 12.1 Admit and prepare

1. Complete §2 and the exact Appendix A admission check. Record A_REVIEWED, actual A_MERGED_HEAD/A_MERGE, BASE_B and each tree. Read the current instructions and answer the twelve-item worksheet before production edits.
2. Record installed compiler/tool versions (`rustc +1.98.1 -Vv`, `rustc +1.85.0 -Vv`, `cargo llvm-cov --version`, Python, Git, gh, container runtime). The CI pin is 1.98.1 even though rust-toolchain.toml says stable. Use the explicit toolchains below throughout this run. An unavailable pinned toolchain is an environment issue; do not change the pins.
3. Record relevant environment variable **names**, tool versions and effective Cargo profile/target directory. Unset inherited `QUERVANT_PR15I_*` test-injection variables and inherited `RUST_TEST_THREADS` for ordinary acceptance. Do not print credentials or blanket-dump the environment. Set only the prescribed real-service variables during §11.1. Record any pre-existing rustflags/target override; an unexplained override that changes compilation is D27, not permission to ignore it.
4. Capture baseline inventories before editing, with the commands in §13.2. Retain sorted fully qualified test names, counts and ignore registrations. Record committed-range/worktree/staged whitespace separately. Preserve unrelated files without staging them.
5. Run this small baseline regression set from clean BASE_B, with separate immutable receipts:

```sh
cargo +1.98.1 test -p quervant-core --lib segment::tests:: -- --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07a_ -- --test-threads=1
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --test-threads=1
```

Require the first command to select and pass exactly Appendix D's 83 tests, with 0 failed/ignored. For the A1 resume, adopt verified unchanged baseline receipts only under §0.2 A1-03. These checks establish the relevant starting point; they do not replace final feature acceptance or the final complete QA suite. Do not run all final QA twice merely to create baseline evidence. If a later failure needs baseline reproduction, use D16's bounded isolated check.

### 12.2 Commit and execute the expected RED witness

1. Implement S1 only. The new R01 and position observations must compile without the production cache types. Use the fixed 65,536-byte fixture spare from §8.1. Introduce the remainder of the B test-only observation API with production changes only when its types exist; R01 cannot assert cache state before the prescribed failing assertion.
2. Format only the authorized edits as routine development. Inspect the diff: production behavior is unchanged; actual position-read counting is cfg(test); R01's literal semantic assertions precede its final repeated-position assertion.
3. Commit this source/test state as `RED`, record `RED^{tree}`, and require clean tracked source before execution. Do not first run the failure and later call another commit the RED revision.
4. Execute exactly one fully qualified test using Appendix B's recorder:

```sh
cargo +1.98.1 test -p quervant-core --lib segment::reader::perf07b_tests::perf07b_r01_reuse_reads_no_positions -- --exact --nocapture --test-threads=1
```

5. Require exit 101, exactly one selected/failed test, all preceding literal semantic assertions successful, and the named repeated-position assertion showing actual **1290** versus required **0**. The witness must identify the actual repeated cursor, not a fabricated print. Classify this as `EXPECTED_RED_WITNESS`, preserving the raw failure. A compiler error, zero selected tests, different assertion/value or an unexpected pass is D12/D13.
6. Freeze R01's test body and its prescribed literal expectations after the successful RED witness. Record its extracted body SHA-256. Mechanical shared-helper changes necessary to bind the new cache are permitted only as explicitly described in S2–S4; the fixed fixture budget/oracle and R01 body must remain unchanged. No replacement red test or new baseline is authorized.

### 12.3 Implement, debug and freeze the final source

1. Execute S2, S3 and S4 in that order, then S5's prescribed acceptance tests. Use the existing current source and §3–§11 recipes. Run targeted tests during implementation to locate violations of those recipes. Preserve all failed attempts that influence a diagnosis; development passes are not final gate evidence until the immutable freeze.
2. Fix an implementation error by bringing the code into this contract. Do not “fix” a prescribed byte layout, literal result, exact resource payload, row count, expected panic or test filter. The finite mechanical adaptations in D11 are the only automatic design-neutral deviations.
3. Review the source audit in §7. Compile test and non-test feature regimes through the final commands; do not infer cfg(test) isolation from a successful unit build.
4. Finish all source/test changes, format them, inspect `git diff --check`, and commit as `TESTED`. Record its full commit/tree, complete BASE_B..TESTED changed-file list, Git blobs, source-diff SHA-256 and clean tracked status. Complete the invariants-to-tests map and exact inventories.
5. Run every final focused acceptance command in §13.3, required real-service commands in §11.1 and all local QA in §13.4 on that immutable source. Commands may build outputs under ignored task-owned directories; they must not change tracked source. Use sequential execution for tests sharing the service, worktree or Cargo output locks. Do not run unrelated performance acquisition concurrently.
6. Perform a final adversarial self-review on the actual TESTED revision. Update the B-I invariant map with one plausible remaining violation for each high-risk invariant, the exact executed test/receipt that rejects it, and any residual risk with its disposition. Review original failed attempts as well as green results. Reuse the prescribed evidence; this is not permission to invent new fixtures or test campaigns. An uncovered design case uses D30.
7. Any source/test/build/CI change after TESTED produces a **new TESTED identity** and requires all affected mandatory checks, including the full §13.4 suite and both coverage runs for a code/test change. Superseded receipts stay clearly superseded. A development retest cannot retroactively validate the earlier revision.

### 12.4 Evidence, documentation and delivery

1. Copy this plan verbatim to its §2 destination. Save the new contract, source audit, decision ledger, test/row inventories, complete results and bounded receipts as §14 prescribes. Assemble and verify a manifest of relative path, byte length and SHA-256. No manifest entry hashes the manifest itself.
2. Update only authorized documentation. Preserve historical A/F1/C4 reports and their outcomes. Report each failed attempt, unexecuted gate, synthetic row and residual limitation. Completion markers follow gates; do not set B to DONE on the strength of implemented code.
3. Commit documentation/evidence as `DOCS_FINAL`. Set `H = git rev-parse HEAD`. Run the protected-source freeze: TESTED..H may change only the authorized docs paths; every source/test/build/CI blob must equal TESTED. Run all five whitespace checks in §13.5. Re-verify the evidence manifest.
4. Immediately before push, fetch/read the remote B ref and any B PR. If absent, a normal `git push -u origin dev/perf-07-b` is authorized. If present at the recorded prior task-owned head and the local update is a fast-forward, a normal push is authorized. Any unexplained divergence or independent new change is D20. Never force push, reset remote history or overwrite a concurrent actor's work.
5. If no PR exists for this exact branch/base, create one draft PR with title from the header and body prepared in §14.3. Use `gh pr create --repo yduchesne/quervant --base main --head dev/perf-07-b --draft --title ... --body-file <task-owned-body.md>`. Record the **actual returned number and URL**; do not predict #136 or reuse #135. For an existing task PR, preserve its observed readiness state; do not toggle it. Read back the complete body and verify intended bytes, head, base, state and unmerged status. No reviewer invitation, comment to another person, merge or release is included.
6. Verify `git ls-remote --heads origin dev/perf-07-b`, local H and PR `headRefOid` agree. Record BASE_B separately from any later base head and CI merge checkout. The normal pull_request workflow is the only trigger; do not edit workflows or dispatch a duplicate full run.
7. Observe the matching hosted run at most **20 polls, 30 seconds apart**. Record `event`, workflow `head_sha`, run/attempt, job IDs/conclusions and actual checkout revision. Do not treat GitHub's PR merge checkout as the PR branch head. Require five job outcomes and the new real RustFS test body in retrieved logs for G8 PASS. A successful rustfs job without retrievable named-body evidence remains unverified for that part. Pending after the bound is D18; failed/cancelled is D19. Do not wait forever or silently rerun a failing run.
8. After H is fixed, produce the final terminal receipt **outside the checkout**, so it can truthfully name H without a self-referential commit loop. Include the current CI disposition and manifest hash. Update the task PR body with the same factual result if necessary, preserving unrelated prior body content and checking for concurrent edits. A routine terminal update need not create another code or docs commit/CI run. Never claim an unpushed terminal file is a committed artifact.
9. Finish with §17's report and actual downloadable evidence paths/PR URL. If a required independent gate is blocked, deliver the reviewable work with the exact incomplete disposition; no request for routine authorization is needed. Any unknown plan issue names the violated rule and the smallest evidence-backed amendment needed.

## 13. Commands, inventories and evidence requirements

### 13.1 Immutable command receipts

Use the exact recorder in Appendix B, placed in task-owned scratch and later copied to evidence. It executes argv without a shell, records UTC times, actual exit code, HEAD/tree/status before and after, and raw-output SHA-256. It refuses an existing label and refuses dirty tracked source. Its own failure must never be mistaken for a command pass. Test outputs must come from real executions, not expected-count text printed by the recorder.

Use one label per command/attempt (`base-01`, `red-01`, `r-01`, `qa-01`, etc.); never overwrite a failed log. No `command | tee` without preserving the real command status. Raw logs may stay outside the repository with a bounded, lossless Base64 copy for committed evidence; decoded bytes and SHA-256 must match. Do not paste a whitespace diagnostic as literal Markdown trailing whitespace and then claim the new receipt is clean.

Record relevant environment/service identity in a separate bounded JSON, without secrets. For a command that intentionally changes Git state, use its own explicit before/after receipt rather than this immutable acceptance recorder. Use manual structured receipts for read-only Git/gh commands; preserve raw bytes and status.

### 13.2 Exact inventory commands and set arithmetic

Capture these at BASE_B and TESTED. Parse only lines ending `: test` for test names; retain the raw listing too. Sort names bytewise and compare sets. An empty filter is not a passing inventory or execution. Preserve any such prior receipt as `NOT_EXECUTED / VACUOUS_FILTER`. `--list` shows registrations; ignore execution status comes from the real commands and source attributes.

```sh
cargo +1.98.1 test -p quervant-core --lib -- --list
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list
cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list
```

From the complete lib set also extract exact namespace/prefix subsets: `segment::tests::` (exactly Appendix D's 83 unchanged names), old reader tests, `perf07a_`, `c2_tests::c2_u`, `c2_physical_tests::c2_p`, the broad substring `c2_`, old `c3_`, and new `perf07b_`. The new perf07b_ subset is correctly empty at BASE_B; that expected absence is an inventory fact, not an executed acceptance run. The nonzero-selection requirement applies to commands that are required to execute tests, including the corrected codec commands. Preserve the distinction between exact prefixes and substring collisions. Do not rename a test to repair a count.

Required set relationships:

- `TESTED lib − BASE_B lib` equals exactly the 20 fully qualified R01–R15/Q01–Q04/P01 names in this plan; `BASE_B lib − TESTED lib` is empty.
- The `segment::tests::` subset is exactly 83 names at BASE_B and TESTED, matching Appendix D, with no new or removed names. The module file is protected.
- The original C2-specific 24/5 inventory remains present; A's 15 unit names remain present; C3's existing names remain present. The exact whole-file/whole-suite count is derived from the admitted base, not fabricated from an older report.
- Broad lib `c2_` grows by **5**, because four Q names are nested under c2_tests and one P name under c2_physical_tests. New R names do not contain c2_. The new names themselves use perf07b_, not c3_ or c2_ naming.
- Physical integration target adds exactly I01/I02. Its observed reviewed-A count was14; admitted BASE_B plus 2 is required (16 if the admitted original count remains14).
- RustFS target adds exactly RF01. The reviewed target had two ignored bodies; final contains three, all exercised by §11.1. No old ignore attribute is removed and no new unit/Fs test is ignored.

Record the full sorted added/removed sets, not counts alone. Any extra, missing, ignored or renamed registration is D22.

### 13.3 Final focused acceptance

Run on TESTED and keep `--nocapture` for actual row witnesses. Every row counter increments only **after** its assertions pass; print the actual completed IDs and counts. A hardcoded final “completed=N” is not evidence.

```sh
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=1
cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --nocapture --test-threads=8
cargo +1.85.0 test -p quervant-core --all-features --lib perf07b_ -- --nocapture --test-threads=8
cargo +1.98.1 test -p quervant-core --lib perf07a_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib segment::tests:: -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib segment::reader:: -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib c2_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --lib c3_ -- --test-threads=8
cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1
```

The corrected `segment::tests::` command must execute 83 passed/0 failed/0 ignored; zero selected tests fail this acceptance row regardless of exit code. Apply that non-vacuity requirement to all mandatory filtered runs. The broad c2_/reader commands overlap some new tests deliberately to detect interference with retained tests. The final complete suites cover sibling operators, codecs, storage and mutation regressions. Do not add further repeat campaigns without a concrete failure or required gate. The explicit parallel runs test TLS observations and bounded cache synchronization; do not solve their failure by changing all acceptance to one thread.

Required final feature inventory: **20 lib tests, 2 FsDirectory tests, 1 real RustFS body**. Required row/call witnesses are the fixed counts in §§9–11, including R02 36 rows, R05 two real error-resume histories, R13 24 corruption rows, R14 eight rows, R15 192 cases, Q01 16 rows/48 searches, Q02 15 searches, Q03 measured-P sweep, Q04 15 primary/22 total searches, P01 24 primary/24 recoveries, I01 40 searches, I02 32 successful page calls plus stale-cursor rejection, RF01 28 searches/242 hit checks. Keep calls and per-hit checks separate from test registrations.

### 13.4 Full local QA after the final source change

Execute these **17 commands** from the repository root on TESTED. No inherited C4 waiver, filter reduction, coverage exclusion or retry-to-green is authorized. Normal workspace benchmark test targets may run their existing test mode; this is not permission for a timing acquisition. `bench --no-run` compiles only.

| ID | Exact command | Required observation |
| --- | --- | --- |
| QA01 | `cargo +1.98.1 fmt --all -- --check` | Exit0; no format delta. |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | Same. |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | Exit0; no warning suppressed. |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | Same. |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | Same on MSRV. |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | Same on MSRV. |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | Actual pass/fail/ignored totals and target inventory. |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | Same; ignored real services are not counted as executed acceptance. |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | Same on MSRV. |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | Same on MSRV. |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | Exit0 and actual production line coverage >=85%. |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | Same, separately measured. |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | Exit0. |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | Exit0. |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | Compile success; no timing invocation. |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | Existing adapter contract, synthetic index only. |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | Existing script suite, exact observed summary. |

Parse coverage by the report's **Lines / Missed Lines / Cover** columns; do not substitute regions/functions. Record total, missed, covered=total−missed and percentage for each regime, plus changed-file lines. Inspect newly changed behavior, especially each optional fallback and disarmed finish. Aggregate coverage supplements the invariant evidence. If a missing test for a prescribed branch is discovered, improve an authorized new test body/helper within its fixed registration/row contract (never the frozen R01 body or an old test), refreeze and repeat affected QA; an additional design/registration requires an amendment. Do not lower 85% or edit exclusions.

Hosted CI additionally runs unchanged Tantivy/Lucene adapter and Python framework gates plus its broad real remote suite. Their green historical runs are not current evidence; report actual matching-run results. No new benchmark/config/statistics file is edited by B.

### 13.5 Whitespace, scope and final identity

Run and preserve actual output/status for each applicable immutable range:

```sh
git diff --check "$BASE_B".."$TESTED"
git diff --check "$BASE_B".."$H"
git diff --check "$TESTED".."$H"
git diff --check
git diff --cached --check
```

The first is a source-range check; the second is the complete PR delta; the third is final documentation/evidence; the last two inspect only current worktree/staging. Empty worktree output cannot prove a committed range clean. Do not replace BASE_B by a moving main ref. If later main changed, record the additional merge-base range separately with its exact identities.

At H require:

- TESTED..H changes only §7's docs allowlist, no executable scripts outside evidence and no build/test/CI deltas.
- Complete source/test/manifest/toolchain/workflow/benchmark object maps match TESTED; protected BASE_B paths match BASE_B.
- Verbatim supplied plan SHA matches its committed copy.
- Every retained receipt's decoded bytes match its manifest SHA; any absent historic log is explicitly unavailable, never reconstructed/backdated.
- Remote branch and PR head equal H, with actual unmerged state/readiness preserved.

Fix introduced prose whitespace or use lossless Base64 for immutable raw evidence; do not edit old frozen artifacts. Any pre-existing failure needs exact baseline reproduction/classification and remains a raw failing command unless an explicit applicable exception already exists. This plan grants no blanket whitespace exception.

## 14. Documentation and review artifacts

### 14.1 Files to deliver

Within `docs/pr-artifacts/perf-07-b/`, create:

- `PERF07B_DETAILED_IMPLEMENTATION_PLAN.md`: this file, verbatim.
- `PERF07B_EXECUTION_REPORT.md`: scope/status; actual identities; worksheet/invariant map; implementation summary; test/row/resource/coverage results; failure/rule ledger; hosted CI; residual limits; delivery links.
- `evidence/source-admission.json`, `source-audit.md`, `inventories.txt`, `decision-ledger.md`, `manifest.json`: actual checks and values.
- `evidence/admit_source.py`, `evidence/record_command.py` and `evidence/check_test_isolation.py`: exact Appendix A/B/C scripts, with SHA-256 in the report; no rewrite to relax a check.
- Bounded command metadata plus essential raw logs or lossless Base64 counterparts. Keep complete RED, all new-test row witnesses, real-service body execution, source-freeze, final QA summaries and failure diagnostics. If a log is large, preserve its complete external artifact and hash plus an honest committed excerpt/locator; do not label an excerpt “complete.”

Use task-specific names, no credentials, absolute machine-private paths only when needed to reproduce a receipt. The terminal receipt outside the checkout must distinguish committed report from the later live state. Avoid self-hash/commit cycles; neither manifest nor report needs to contain its own hash/commit before it exists.

### 14.2 Contract and roadmap edits

Create `docs/architecture/PERF07B_POSTINGS_VALIDATION_CONTRACT.md` with the exact owner/key meaning, 64-entry FIFO state machine, capacity/poison/contention policy, clean-history/EOF publication boundary, three omissions, full/phrase behavior, physical-versus-logical work distinction and compatibility/non-goals. Link its invariant tests and disclose that first access/fallback still validates positions. Describe no speedup.

Append a B addendum to `VERIFIED_SEGMENT_READER_REUSE.md`. It must distinguish the mutable optional proof cache from immutable verified bytes/metadata and from existing fingerprint/key/STORED cache semantics. Do not globally change their poison, waiting or accounting policies. Explain final-owner release and why snapshot-only query state is not certified.

In ARCHITECTURE, append the B link/qualification near the existing postings detail discussion. If older A2/A3 prose says both access modes always parse all positional values, preserve the historical statement and add an explicit B qualification for same-owner certified reuse; do not leave a current unqualified contradiction. Do not rewrite format descriptions or legacy compatibility claims.

Update only B's implementation/evidence status and actual A merge status in the performance roadmap. Preserve the priority/dependency table and C–I scopes. Use `IMPLEMENTED — acceptance pending` while required gates are open, or `IMPLEMENTED — acceptance passed; independent review pending` when execution gates pass. Keep the series planned/in progress; G10/merge is maintainer-owned. No integrated performance percentage, Tantivy gap claim or DONE marker is authorized from structural counters.

### 14.3 Required PR body content

Prepare the body in a real UTF-8 file and use `--body-file`. Replace angle-bracket fields with actual values; no guessed PR/run IDs. Suggested structure:

```markdown
## Why

Repeated document/frequency traversals currently parse every positional component even when the same immutable postings have already passed complete semantic validation. This adds repeated per-occurrence work to non-positional query consumers.

## Change

Retain at most64 exact term-validation identities in the verified segment owner, under its existing optional metadata budget. Publish only after a clean ordinary traversal reaches successful EOF. A matching later DocFreq conversion skips positional payload decoding; first use, misses, legacy interleaving, refusal, contention and poison retain ordinary validation. Full/phrase reads remain positional. Formats, scoring and logical query resource charges are unchanged.

## Validation

- Immutable RED <commit/tree>: repeated position reads1290, expected0, after literal semantic checks.
- TESTED <commit/tree>: <actual R/Q/P/I/RF statuses and row counts>.
- Local QA/coverage: <actual both-toolchain, both-feature results>.
- Real FsDirectory/RustFS: <actual executed bodies/topology/results; unavailable explicitly>.
- Hosted CI: <run/head/merge-checkout/job status; pending explicitly>.
- Final source freeze: <TESTED..H docs-only; protected scope and remote verification>.

## Limits and review

First use and fallback still validate positions; the ready path still reads document/frequency pairs and retains current query intermediates. Complete remote segment materialization is unchanged. The FIFO bound is a deterministic design limit, not a measured optimum. PERF-07-I owns performance qualification. Independent review and merge remain open.

Plan: <repository link>
Execution report: <repository link>
```

Preserve these distinctions even if the body is shortened. Never call an unexecuted acceptance test “passed,” infer real-service execution from an ignored summary, or replace full cursor equality by presence-only wording.

## 15. Autonomous decision matrix

**Precedence:** apply the most restrictive applicable row. AUTO-RESOLVE means take the prescribed action and continue without asking. DEFER-CONTINUE means preserve the blocker, leave its gate open and continue only independent work. HARD-STOP means stop the named dependent scope; preserve evidence and report the smallest needed amendment. Neither a successful checkpoint nor a documented fallback needs new authorization. The coding agent never grants itself an exception.

| ID | Observable trigger / source check | Category | Exact authorized action | Prohibited action | Required evidence | Affected work/gates | Escalation owner |
| --- | --- | --- | --- | --- | --- | --- | --- |
| D01 | #135 is merged into main; actual ancestry and Appendix A check pass; branch may have been deleted | AUTO-RESOLVE | Resolve actual merge/head/BASE_B; use PR head ref if needed; record allowed A-F1 body/doc differences and the exact A1-01 separator receipt when applicable, then proceed. | Inventing merge IDs; requiring deleted branch resurrection; changing A. | PR JSON, fetched refs/trees, checker JSON. | G0 and subsequent execution. | None. |
| D02 | Main advances after BASE_B; exact executable/build/CI trees remain equal and only noncritical docs changed | AUTO-RESOLVE | Keep immutable BASE_B and branch; record the later main SHA/diff; let normal CI test its merge ref. | Silent rebase/reset or claiming old BASE_B is current main. | Both source maps and changed-path list. | G7–G9 provenance. | None. |
| D03 | A is unmerged, merge is not in main, Appendix A fails, critical contract/anchor changed, or source contradicts a prescribed assumption | HARD-STOP dependent implementation | Preserve actual facts; finish independent read-only analysis/evidence; identify exact differing bytes/symbol and smallest amendment. | Cherry-picking/merging A, broadening masks, substituting an earlier base, guessing equivalent code. | PR state, exact diff/blob/checker output. | G0; all code-dependent gates. | Maintainer / plan author. |
| D04 | B branch/PR already exists | AUTO-RESOLVE only under exact recognition; otherwise HARD-STOP | Continue if branch is BASE_B with no edits, or a prior task attempt has the same verbatim plan hash, admitted BASE_B, its recorded last remote head and complete receipt ledger, and no unexplained commits/dirty files. Resume at first unfulfilled stage, retaining failed/superseded attempts. | Reset, force push, branch reuse for another plan, treating an unrecorded partial run as known good. | Branch log, plan hash, source identities, receipts/PR state. | G0 and delivery. | Maintainer for unrecognized attempt. |
| D05 | Disjoint foreign untracked/dirty user work exists | AUTO-RESOLVE | Preserve it; use a clean task-owned worktree from admitted BASE_B. Stage explicit authorized paths only. | `git add .`, stash/reset/clean of user work, deleting prior evidence. | Original status and new worktree identity. | G0; scope audit. | None unless isolation cannot be established. |
| D06 | Layout is legacy positional, doc-only, raw unbound, or owner has no access account | AUTO-RESOLVE | Use the unchanged ordinary reader/no proof binding as §3.2 specifies. | Inventing offsets, caller-set ready flags, unmetered cache retention. | R02/R07/R08 row outcome. | G2/G3. | None. |
| D07 | Key miss/eviction, try-lock contention or poisoned optional cache | AUTO-RESOLVE | Ordinary traversal; skip publication on contention/poison; keep captured valid proofs usable; no wait or new error. | Blocking lock in production, clear_poison/into_inner, query retry to obtain a hit, changing FIFO. | R10–R12 and relevant actual state/budget. | G2/G3. | None. |
| D08 | Optional table cap, allocation or finalization refuses; includes actual allocated capacity greater than64 | AUTO-RESOLVE fallback; DEFER-CONTINUE certified acceptance if it cannot be exercised | Release temporary charge, sticky Unavailable, ordinary same-owner reads. For actual overcapacity, R08 checks the prescribed refusal branch and records actual capacity; other zero-position/admission gates remain unpassed until their real admitted runs occur on the prescribed environment. | Raising C/caps, retrying allocation until admitted, faking Ready, treating fallback as proof of zero-position reuse. | Exact cap/reserved/actual/state/charge; synthetic faults labelled. | G2/G3; downstream hit-dependent gates if unavailable. | Maintainer only if environment cannot exercise the fixed contract. |
| D09 | Real decoder error, cancellation or unwind occurs before successful clean finish | AUTO-RESOLVE prescribed semantics | Propagate original error/unwind; permanently disarm learning for that cursor; retain old cursor behavior and independently valid proofs. | Suppressing error, eager prevalidation, clearing clean=false on resume, publishing after later apparent EOF. | R04/R05/R13/R14/Q03/Q04 exact boundary. | G2–G4. | None; mismatch is D12. |
| D10 | Full/phrase access or sequential advance is requested | AUTO-RESOLVE | Full path, original occurrences/counters/checks; conversion only at explicit into_doc_freq. | Replacing phrase with term intersection, skipping Full positions, implementing seek. | R02/R06/Q01/I01/RF01. | G2–G5. | None. |
| D11 | Compiler/rustfmt/Clippy issue confined to new authorized code and one of these mechanical forms | AUTO-RESOLVE bounded syntax only | Apply rustfmt; explicit borrow/type/usize↔u64 checked conversion; path-qualified import; lifetime elision or explicit borrowed lifetime; nested match/if in place of an MSRV-incompatible let-chain; `.ok_or` for an existing constant error; iterator/enumerate form preserving operation/order; `contains` for exact equality; line wrapping. Preserve all state, limits, failure ordering, allocations, row values and public APIs. | New architecture/dependency, changed algorithm, added allow lint attributes, unsafe code, changed protected helper/expected result. | Before/after diff, lint/error text, rule application and relevant rerun. | G2–G6. | None for listed forms; otherwise plan author via D30. |
| D12 | A test/fixture/layout/error/counter outcome differs from its fixed contract | HARD-STOP affected acceptance unless a literal implementation violation is identified | Compare to exact source/recipe and diagnose one concrete error. If code visibly violates an explicit S2–S4 instruction, correct that violation, retain failure evidence and refreeze/rerun. If source/fixture contradicts the prescribed oracle or cause remains unknown, stop that row/dependent claim and request amendment. Independent unaffected work may continue. | Rewriting an expected byte/error/count, reducing matrices, changing caps or choosing a new fixture to get green. | Actual versus prescribed result, minimal source path, first failing assertion. | Affected G2–G6. | Plan author for design/fixture mismatch. |
| D13 | Immutable R01 yields exactly exit 101/one failure/1290 vs0 after literal assertions | AUTO-RESOLVE | Classify expected RED, retain its commit/tree/raw log/body hash, proceed to S2. | Calling it a passing test, rerunning RED to manufacture evidence, using a later commit as its source. | RED receipt and required assertion ordering. | G1. | None; any other outcome uses D12. |
| D14 | Any source/test/build change occurs after recorded TESTED | AUTO-RESOLVE revalidation | Commit new immutable TESTED; mark prior receipts superseded; repeat affected mandatory acceptance and full §13.4 for source/test changes. | Retaining old complete status or presenting mixed revisions as one final run. | New commit/tree, changed files and full linkage. | G2–G8. | None. |
| D15 | Unexpected nondeterministic-looking test failure | DEFER-CONTINUE diagnosis | Preserve first failure. Permit exactly one identical command repeat as diagnosis, with no source/filter/environment/thread change. A pass proves nondeterminism, not a clean gate; a second failure ends repeats. Inspect bounded logs and classify. | Retry-to-green loops, filtering/ignoring test, resetting global counters or serializing all tests to hide interference. | Both complete outputs, identities and unchanged settings. | Failed gate remains blocked; independent checks continue. | Maintainer/plan author for unresolved cause. |
| D16 | Suspected deterministic pre-existing failure | DEFER-CONTINUE diagnosis | Reproduce the exact failing command once in a separate clean BASE_B worktree with the same toolchain/features/environment. If reproduced, classify pre-existing and retain raw FAIL; if not, keep classification unresolved/introduced as evidence supports. | Claiming “unrelated” without baseline evidence or granting a waiver. | Both revisions/outputs and controlled environment. | Failed gate remains blocked. | Maintainer for disposition. |
| D17 | RustFS runtime/image/health/tool unavailable, or19007 is occupied by an unrelated service | DEFER-CONTINUE | Attempt normal task-owned setup once under §11.1; preserve failure; continue units/Fs/QA/docs. Leave real-service gate open and body unexecuted. | Fake service, shared-service cleanup, alternate unprescribed port/image, skipped-body pass claim. | Setup/health/body logs and exact blocker. | G5 and G8 real-body evidence. | Maintainer/environment owner only if still blocked. |
| D18 | Matching CI jobs/logs remain pending/unavailable after 20×30s observation | DEFER-CONTINUE | Deliver with CI_PENDING/NOT_VERIFIED, exact run/head/job states and current source freeze. Keep PR state; no duplicate dispatch. | Infinite polling, treating pending as success/failure, claiming real body from a green job alone. | Poll bound, run metadata and available logs. | G8 open; G7/G9 may finish. | Maintainer can observe eventual result. |
| D19 | Matching CI fails or is cancelled | DEFER-CONTINUE affected closure | Preserve logs/status. An introduced defect covered by exact recipe may be corrected under D12/D14; otherwise stop dependent closure. Cancellation is not pass. | Workflow/trigger change, duplicate run, suppressing required check, adopting another revision's green run. | Exact event/head/checkout/job/error. | G8; dependent complete disposition. | Maintainer/plan author if unprescribed fix. |
| D20 | Remote B head or PR body changes independently since the last recorded read; main changes production after freeze | HARD-STOP affected external write/base closure | Preserve local tested artifacts; read and report competing changes; continue independent evidence. Do not overwrite. | Force push, unreviewed merge/rebase, stale PR-body replacement. | Previous/current refs/body hashes and diff. | G8/G9 provenance or delivery. | Maintainer. |
| D21 | A normal push/read/create operation fails from a transient transport/access error | DEFER-CONTINUE with one safe retry | Re-read remote state first. If no conflicting write occurred, retry the identical normal operation once. For PR create, search exact branch/base before retry to prevent duplication. Save local reviewable artifacts if still unavailable. | Credentials workaround, access-control bypass, repeated writes, guessed success or duplicate PR. | Error, state re-read and retry result. | G9 only unless source unavailable. | Account/environment owner. |
| D22 | Test registration sets differ from prescribed additions/preserved baseline, or a required filtered command selects zero tests | HARD-STOP affected acceptance | Locate accidental new/removal/ignore/name change; restore only an unauthorized edit to the exact baseline, then rerun affected checks. Unknown cause stops. | Renaming tests to evade substring collision, dropping rows or counting listings as execution. | Exact sorted added/removed/ignored sets and actual selected/executed counts. | G3–G6. | Plan author if legitimate new test seems necessary. |
| D23 | Parallel observation/counter mismatch | HARD-STOP affected test unless prescribed TLS implementation is violated | Check counters inside owning thread, reset only counters, use real owner state/budget. Correct only a direct deviation from TLS/RAII/barrier instructions, then D14. | Process-global counters, whole-suite lock, accepting one-thread pass instead of required8-thread pass. | Per-thread results, state/charge and first failure. | G3/G4/G6. | Plan author for unprescribed race fix. |
| D24 | Whitespace failure appears in new prose or raw receipt | AUTO-RESOLVE only task-authored representation | Correct new prose whitespace; preserve raw evidence bytes via Base64+hash; rerun all five checks. Historical failures remain recorded and blocked without an existing explicit exception. | Editing old frozen logs, pretending worktree cleanliness proves committed ranges, waiving raw failure. | Before/after diagnostics, decoded hash and exact range identities. | G7. | Maintainer for historic exception. |
| D25 | Protected-source audit finds any extra file/region delta | HARD-STOP affected completion | Restore only accidental task-owned unauthorized edits to their recorded BASE_B bytes, inspect and revalidate. If the implementation needs the change, stop for amendment. | Widening allowlist, rewriting old tests or treating a small production change as test-only. | Exact path/blob/region diff and restored proof. | G2/G7. | Plan author. |
| D26 | Disk approaches the repository cleanup threshold, or task-owned outputs impede required checks | AUTO-RESOLVE bounded cleanup; otherwise DEFER-CONTINUE | Inspect current disk usage; remove only reproducible task-owned build/cache/container artifacts after preserving needed receipts. Rebuild when necessary. If broader cleanup is required, leave the dependent check blocked. | Deleting foreign work/evidence, resetting all Podman/Docker storage, destructive global cleanup or dropping failed logs. | Before/after disk use and exact owned paths removed. | Environment-dependent gates. | Environment owner for broader action. |
| D27 | Pinned toolchain/component or mandatory QA dependency is missing; unexplained compilation override exists | DEFER-CONTINUE | Use normal rustup/component installation for exactly 1.98.1/1.85.0 and existing QA tools when accessible. Remove only task-introduced overrides; record inherited ones and stop affected certification if unexplained. Continue independent source/evidence work. | Changing repository pins, replacing commands/floors, unsafe host reconfiguration or claiming unrun QA. | Tool versions, setup result, relevant variable names. | G6. | Environment owner/maintainer. |
| D28 | Timing, performance claim, C–I work, merge or baseline promotion is suggested | HARD-STOP that expansion | Keep it outside this PR; record I ownership for qualification and C next in priority. Continue authorized B work. | Running a benchmark/profiler, adding query-demand/format/seek features, merging or marking independent review complete. | Scope statement. | G10 and deferred stages. | Maintainer / future stage plan. |
| D29 | Local gates are satisfied or honestly deferred; final changes are authorized docs-only; remote is unchanged | AUTO-RESOLVE delivery | Finalize report, manifest, normal push, draft PR creation/update and external terminal receipt; preserve readiness on existing PR; state exact gate-derived disposition. | Requiring routine permission again; merge; describing blocked gates as complete. | H/source freeze, remote/PR read-back and terminal. | G7–G9. | None for authorized delivery. |
| D30 | Any case is not covered by a rule, or two applicable instructions cannot both be satisfied | HARD-STOP affected work | Preserve evidence/state; name conflict, smallest unresolved decision and dependent gates; complete only clearly independent authorized tasks. Request a plan amendment in the terminal report. | “Equivalent” redesign, best-guess fixture/API/policy, new exception or silent scope expansion. | Concrete source/output and attempted applicable rules. | Only dependent scope, explicitly listed. | Plan author / maintainer. |

For a hard stop, do not ask a vague “may I continue?” State the concrete incompatible observation, exact planned expectation, action withheld and amendment needed. No amendment is needed for an already specified fallback or an AUTO-RESOLVE branch.

## 16. Acceptance gates and derived dispositions

| Gate | Required evidence | PASS condition | Non-pass handling |
| --- | --- | --- | --- |
| G0 — Source admission | Actual merged A metadata/ancestry, Appendix A, BASE_B/tree, clean isolated branch, baseline inventory | All explicit predicates pass; no unexplained source drift. | D03; no dependent implementation. |
| G1 — Correctness preparation and RED | Twelve worksheet answers, invariant/counterexample map, immutable RED/expected failure/R01 body hash | Exact source-grounded answers and one 1290→required0 failing witness. | No invented answers or substitute RED. |
| G2 — Implementation and scope | §7 audit, real diffs/blobs, private ownership/state/accounting, test seam isolation | Every fixed design invariant implemented; only authorized production/test regions changed. | D12/D25. |
| G3 — Reader/codec acceptance | R01–R15, format/corruption/resume/refusal/parallel witnesses | All prescribed tests/rows pass, with actual admitted zero-position reads and ordinary fallbacks. | Fallback-only environment cannot close certified-path claims. |
| G4 — Query and logical resources | Q01–Q04/P01, exact typed payloads, full responses/cursors/score bits, cancellation sweep | All prescribed semantics/counters/caps/recoveries and error precedence pass. | No predicate weakening or hidden partial response. |
| G5 — Real storage boundaries | I01/I02 and actual RF01 plus retained RustFS bodies/topology | Real filesystem lifecycle and real service bodies execute successfully. | Service unavailable remains blocked; unit substitute forbidden. |
| G6 — Regression, inventory and local QA | Baseline→final sets, serial/parallel focused runs, 17 QA commands, both coverage reports | No removed/extra registrations; all required commands pass on TESTED with nonzero prescribed selections, including 83 codec-module tests; coverage >=85% both regimes. | Any unresolved failure/unrun command remains open. |
| G7 — Documentation/evidence/source freeze | Verbatim plan, report/contract/roadmap, final adversarial self-review, rule ledger, manifest, protected-source and five whitespace checks | Honest complete artifacts; TESTED..H authorized docs-only; immutable raw evidence verified. | No automatic historical exception. |
| G8 — Hosted regression | Matching workflow event/head, actual merge checkout, five jobs and real RF01 body log | All five required jobs pass with retrievable real-body evidence for this source. | Pending/unavailable/failed recorded separately. |
| G9 — Delivery | Normal push, remote==H==PR head, actual PR/body read-back, external terminal receipt | Reviewable PR and evidence delivered, state/readiness preserved. | Delivery error does not erase local work. |
| G10 — Independent review / merge | Maintainer's review and actual merge disposition | Maintainer-owned only. | Agent always leaves OPEN; never self-certifies. |

Use exactly one applicable disposition:

- `PERF07_B_ACCEPTANCE_PASS_REVIEW_PENDING`: G0–G8 PASS; G10 OPEN. Report G9 separately as DELIVERY_STATUS. This is implementation acceptance, not a speedup or merge claim.
- `PERF07_B_LOCAL_ACCEPTANCE_PASS_CI_PENDING`: G0–G7 PASS; G8 pending/unverified; G10 OPEN. Report G9 separately as DELIVERY_STATUS.
- `PERF07_B_IMPLEMENTED_ACCEPTANCE_BLOCKED`: code is implemented but a required local/hosted acceptance gate is failed or unexecuted. List the gates and causes; do not call it ready or DONE.
- `PERF07_B_STOPPED_PLAN_AMENDMENT_REQUIRED`: an unlisted source/design/fixture conflict prevents completion. Preserve any independently completed work and exact scope of the stop.
- `PERF07_B_ADMISSION_BLOCKED`: the actual merged-A/source predicate fails before B code execution.

Delivery may be DELIVERED or BLOCKED independently of those implementation dispositions. Do not collapse all statuses to a generic “complete.”

## 17. Required terminal handoff

Provide this structure with actual values and links. Angle brackets are report placeholders, not permission to omit an observation. If a field is unavailable, state why and its gate consequence.

```text
REPO / BRANCH / ACTUAL_PR / URL / STATE / READINESS / MERGED
  yduchesne/quervant / dev/perf-07-b / <number> / <url> /
  <actual state> / <actual isDraft> / <actual merged>

AUTHORING / PREDECESSOR / BASE
  A_REVIEWED       f7437954c87e070ffc5df15bbc4d80c826ace3e7
  A_MERGED_HEAD    <actual>
  A_MERGE          <actual>
  BASE_B / TREE    <actual full commit / actual tree>
  ADMISSION       <A1 checker result; allowed predecessor changes; A1-01 receipt>

EXECUTION / DELIVERY IDENTITIES
  RED / RED_TREE   <actual immutable witness>
  R01_BODY_SHA256  <actual, unchanged RED→TESTED>
  TESTED / TREE    <actual final source>
  DOCS_FINAL / H   <actual>
  REMOTE_H        <actual observed>
  NORMAL_SOURCE_AND_TESTS_EQUAL_TESTED_TO_H <true/false + evidence>

HASHES
  original/A1 supplied/committed plan; original/A1 admission checker; recorder; test-isolation checker;
  BASE_B..TESTED source diff; source audit; manifest
  (terminal artifact own SHA is computed afterward and reported in chat/sidecar)

IMPLEMENTATION
  owner/key/64-entry FIFO; C and measured retained capacity;
  first-use publication; clean/error/unwind handling;
  eligible family matrix and three omissions;
  exact changed files/protected-source result

ACCEPTANCE
  R01 RED1290→GREEN0 after literal semantic checks
  R02..R15 <actual completed rows/cases, including failure-resume and corruption>
  Q01..Q04/P01 <actual rows/calls/caps/polls/recoveries>
  I01/I02 <actual real FsDirectory lifecycle/cursor/score checks>
  RF01 <actual service/body/28 calls/242 hit checks/provider request outcome>
  inventory <actual sorted base/final/add/remove sets; 83 codec names retained>
  prior VACUOUS_FILTER receipt retained; corrected codec baseline/final actually executed

LOCAL QA / COVERAGE
  exact TESTED; toolchains/features; actual commands and exits;
  target/test counts with ignored/skipped distinguished;
  lines total/missed/covered/percent for each coverage regime;
  every failing attempt and diagnostic repeat

CI
  run/attempt/event; PR head; actual merge checkout;
  five job outcomes; retrieved RF01 real-body evidence or explicit unverified;
  bounded observation outcome; no duplicate dispatch/workflow edit

G0..G10
  <each status with evidence; G10 OPEN>

RULE LEDGER / FAILURES / RESIDUAL LIMITS
  <applied rule IDs and observed predicates, no invented approvals>
  <classified failures, unexecuted checks and unknowns>
  cold/fallback still validate; fixed64 FIFO; doc/freq work remains;
  whole-segment materialization unchanged; timing belongs to I

DISPOSITION / DELIVERY_STATUS
  <one §16 disposition> / <DELIVERED or BLOCKED>

LINKS
  actual PR, committed plan/report/evidence, external terminal file

NEXT
  independent review/merge remains maintainer-owned;
  no C–I implementation, timing claim or baseline promotion
```

Write the external terminal file first, then compute its own SHA-256 and report that value in the final chat or a separate sidecar. Never embed a file's own hash in the bytes being hashed.

The report must distinguish proof publication from query success, local positional payload reads from provider I/O, and structural acceptance from performance. Keep both cold/forced and reused values so a zero alone cannot hide an unexecuted path. State no implementation/test execution by the plan author; only the coding agent's actual receipts populate these future fields.

## 18. Residual risks, reviewer priorities and stage handoff

The fixed cache may miss because a workload touches more than64 eligible extents per segment, an owner is short-lived, capacity is unavailable, or another thread holds the optional lock. That affects reuse opportunity, not correctness; the explicit ordinary path remains required. This plan does not claim64 is optimal. I must measure the combined A–H implementation before any tuning proposal.

The first complete validating traversal remains proportional to the positional content and all document/frequency traversals still perform their existing M-sized work. Full/phrase queries still consume occurrences. Snapshot live-state reconstruction, query demand, per-field formats, whole-match arrays and seek/pruning remain owned by C–H. Complete remote immutable files are still loaded and verified; B proves no reduction in cold network bytes.

Optional proof memory competes with other optional reader metadata. The existing bounded fallback model is retained; no overall RSS claim follows from a retained-payload counter. Concurrent first use may duplicate validation, and try-lock/poison can indefinitely prevent reuse until another owner is created. No benchmark or fairness guarantee is asserted. R11/R12 prove the selected nonblocking semantics and cleanup, not throughput under every workload.

Review in this order:

1. **Trust boundary:** checked extent/count/owner attachment, complete limits/features identity, inaccessible fabricated proof, no cross-owner reuse.
2. **Publication:** terminal validation and clean history; real R05 error→successful EOF must never publish; cancellation/unwind and repeated EOF must not re-arm/retry.
3. **Semantics:** exactly three positional omissions; ordinary first-use error ordering; Full/phrase unchanged; logical charges and cancellation checks identical.
4. **Retention:** reserve before allocation, actual capacity before publication, 64-entry FIFO, contention/poison fallback, final-owner release, no per-posting lock/allocation.
5. **Acceptance and evidence:** independent literal oracles, real corruption and error competition, complete cursor/score comparisons, real storage bodies, immutable RED/TESTED/H and honest pending gates.

A reviewer finding outside the finite rules requires an amendment, not an undocumented “equivalent” fix. Once accepted and merged, C is the next roadmap priority; any B-specific runtime tuning belongs to an explicitly scoped later plan backed by I evidence.

### Source references used by the plan author

All repository links below refer to the inspected revision, not a claim about a future merged A or completed B:

- [Detailed PR plan authoring guide](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
- [PERF-07 roadmap and dependency order](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/docs/PERF_OPTIMIZATION_ROADMAP.md).
- [Postings constructors, shared decoder and consuming access API](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/src/segment/postings.rs).
- [Verified owner, optional metadata and checked postings attachment](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/src/segment/reader.rs).
- [Retained metadata meter and reservation lifetime](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/src/segment/metadata.rs).
- [Execution consumers and logical resource accounting](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/src/search/execute.rs).
- [Unified executor and C2/C3/A acceptance fixtures](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/src/search/unified.rs).
- [Real filesystem integration target](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/tests/perf06_c2_physical.rs) and [real RustFS target](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/crates/quervant-core/tests/pr15g_b_rustfs.rs).
- [CI topology, pinned toolchain/image and required jobs](https://github.com/yduchesne/quervant/blob/f7437954c87e070ffc5df15bbc4d80c826ace3e7/.github/workflows/ci.yml).
- Rust standard library contracts: [Mutex::try_lock](https://doc.rust-lang.org/std/sync/struct.Mutex.html#method.try_lock) for nonblocking acquisition/poison results; [Vec::try_reserve_exact](https://doc.rust-lang.org/std/vec/struct.Vec.html#method.try_reserve_exact) for fallible allocation and the need to inspect actual capacity. Production uses the repository's existing wrapper, not a new allocator abstraction.


## Appendix A — Exact predecessor admission checker

Copy the following Python block verbatim to task-owned scratch as `admit_source.py`. It is a deliberately bounded lexical delimiter checker, not a general Rust parser or semantic review. It skips quoted/raw strings, character literals and nested comments while finding the five exact known function bodies. Unknown headers/syntax, ambiguous matches, outside changes other than exact A1-01, protected docs or changed B roadmap scope fail closed. It does not authorize changes in those masked bodies; it admits the already-prescribed predecessor variation and the single reviewed separator difference in A1-01. The PR merge/ancestry checks in §2 remain separate and mandatory.

Obtain A_REVIEWED through the ordinary PR history/ref; if the object is absent after fetching main/PR head, `git fetch origin f7437954c87e070ffc5df15bbc4d80c826ace3e7` is the only additional source fetch prescribed. An unavailable object is D03. The merged head ref can be deleted without invalidating its recorded commit.

Run with the recorded full BASE_B SHA:

```sh
python3 "$PERF07B_EVIDENCE/admit_source.py" "$PERF07B_ROOT" "$BASE_B" > "$PERF07B_EVIDENCE/source-admission.json"
```

Require exit 0 and JSON status PASS. Preserve exit 3/STOP exactly. Do not relax this checker or mark a parse failure passed by choosing another extractor. All existing `docs/architecture/` files are protected at predecessor admission; the B section and B dependency row of the roadmap are frozen while A-status/evidence docs may change.

**Exact script SHA-256:** `3c1a60577176562436ef9517044cf6a5a147348310071876fcd8cc0883cbe3a5`. Hash the extracted file including its final newline.

```python
#!/usr/bin/env python3
"""PERF07B predecessor admission; read-only, standard library only."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path

A_REVIEWED = "f7437954c87e070ffc5df15bbc4d80c826ace3e7"
ANCHORS = {'.github/workflows/ci.yml': 'e8aeae6a892c76a295c27541397c1a504c77c4e3',
 'AGENTS.md': '08fcd3dea6e4cd62bde52d597e0a6be7ddf4f39c',
 'Cargo.lock': 'a230eb28d692c543fd541e7a9eaa0980e678e40e',
 'Cargo.toml': '40bd37bd5314009eeb7b81f201f5ae0180be26f7',
 'crates/quervant-core/src/index/snapshot.rs': '65fef3bc9b66467580ee3f2e9c367a1bdaf8543e',
 'crates/quervant-core/src/search/execute.rs': 'dbc863219716475db21cbb9739bf52557c2e61c3',
 'crates/quervant-core/src/search/memory.rs': '001b69b98d94cb806b5993ccc0645d46df43b844',
 'crates/quervant-core/src/search/score.rs': '7c181a556dca5f69614c739a466478a7bee0b7da',
 'crates/quervant-core/src/search/unified.rs': '4fd2f2aef8aa606db6571a14f3238a02f28a931e',
 'crates/quervant-core/src/search/work.rs': 'e1f3b2ff06ad44ec27256dbc1d15939ce41e2532',
 'crates/quervant-core/src/segment/dictionary.rs': '0e04d73b7b18c3f356b1c472790710e0d153ab81',
 'crates/quervant-core/src/segment/format.rs': '296b7c5ca7d8211890667745956116ace8f4c6fe',
 'crates/quervant-core/src/segment/limits.rs': 'bf222b67e0675aadf6137642748d6b7f4c781328',
 'crates/quervant-core/src/segment/metadata.rs': '4e471b87bc79d7c91f45039775a11ad366a6e7f1',
 'crates/quervant-core/src/segment/postings.rs': '4a3abeeb921cb5ca8ecbbd93a2b71c49c4f3f538',
 'crates/quervant-core/src/segment/reader.rs': 'a4c16170ebf2402707a1e75598899698f948c140',
 'crates/quervant-core/tests/perf06_c2_physical.rs': '1b51044349e0457cdd55b68c3f15172c2ea1bada',
 'crates/quervant-core/tests/pr15g_b_rustfs.rs': 'a364e2a129a8bec3718f2e1fbcf2ed4f77510d72',
 'docs/ARCHITECTURE.md': '061844b4bec843f705b4bdfbbb34318b9703f9d1',
 'docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md': 'c871d370dc050fad9457bfa81a8421dbb846fbf2',
 'docs/TESTING.md': '91c8643eaa041b0cb475949bcefa7c074ae27fe3',
 'docs/architecture/VERIFIED_SEGMENT_READER_REUSE.md': '795d49671ce2e312c313f4dcbaf03a3a266f0d8b',
 'rust-toolchain.toml': '73cb934de4706a914c15e8db2a3c037ce75699d9'}
ALLOWED_BODIES = {
    "crates/quervant-core/src/segment/reader.rs": [
        "perf07a_r05_post_scan_finalize_refusal_no_rescan",
        "perf07a_r07_selection_order_and_singleton_boundary",
    ],
    "crates/quervant-core/src/search/unified.rs": [
        "perf07a_u02_projection_first_use_and_zero_metadata",
        "perf07a_u03_projection_selected_order_and_parity",
    ],
    "crates/quervant-core/tests/pr15g_b_rustfs.rs": [
        "perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection",
    ],
}
PROTECTED_DOCS = {
    "docs/ARCHITECTURE.md",
    "docs/TESTING.md",
    "docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md",
}
RAW = re.compile(r'(?:br|cr|r)(#{0,255})"')
CHAR = re.compile(r"'(?:[^'\\\r\n]|\\(?:[nrt\\'\"0]|x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\}))'")


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def tree(root, rev):
    result = {}
    for entry in git(root, "ls-tree", "-rz", rev).split(b"\0"):
        if not entry:
            continue
        meta, path = entry.split(b"\t", 1)
        mode, kind, oid = meta.decode("ascii").split()
        result[path.decode("utf-8")] = (mode, kind, oid)
    return result


def matching_brace(text, start):
    if text[start] != "{":
        raise ValueError("opening brace expected")
    i, depth = start, 0
    while i < len(text):
        if text.startswith("//", i):
            end = text.find("\n", i + 2)
            i = len(text) if end < 0 else end + 1
            continue
        if text.startswith("/*", i):
            i += 2
            nested = 1
            while nested and i < len(text):
                if text.startswith("/*", i):
                    nested += 1
                    i += 2
                elif text.startswith("*/", i):
                    nested -= 1
                    i += 2
                else:
                    i += 1
            if nested:
                raise ValueError("unclosed block comment")
            continue
        raw = RAW.match(text, i)
        if raw:
            end_marker = '"' + raw.group(1)
            end = text.find(end_marker, raw.end())
            if end < 0:
                raise ValueError("unclosed raw string")
            i = end + len(end_marker)
            continue
        if text[i] == '"':
            i += 1
            while i < len(text):
                if text[i] == "\\":
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
            else:
                raise ValueError("unclosed string")
            continue
        if text[i] == "'":
            char = CHAR.match(text, i)
            if char:
                i = char.end()
                continue
            # Otherwise this is a lifetime/label; braces still count normally.
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    raise ValueError("unclosed Rust body")


def function_span(text, name):
    pattern = re.compile(r"(?m)^[ \t]*fn " + re.escape(name) + r"\(\) \{")
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        raise ValueError(f"expected one exact header for {name}, found {len(matches)}")
    start = matches[0].end() - 1
    return start, matching_brace(text, start)


def masked(data, names):
    text = data.decode("utf-8")
    spans, hashes = [], {}
    for name in names:
        start, end = function_span(text, name)
        body = text[start + 1:end].encode("utf-8")
        hashes[name] = hashlib.sha256(body).hexdigest()
        spans.append((start, end, name))
    spans.sort()
    if any(left[1] >= right[0] for left, right in zip(spans, spans[1:])):
        raise ValueError("overlapping allowed bodies")
    for start, end, name in reversed(spans):
        text = text[:start + 1] + f"/*MASKED:{name}*/" + text[end:]
    return text.encode("utf-8"), hashes


def roadmap_basis(data):
    text = data.decode("utf-8")
    begin = "### B — Change the lifetime of positional validation\n"
    end = "### C — Complete the remaining reader-state work\n"
    if text.count(begin) != 1 or text.count(end) != 1:
        raise ValueError("roadmap B/C headings changed")
    start, stop = text.index(begin), text.index(end)
    if stop <= start:
        raise ValueError("roadmap B/C order changed")
    rows = [line for line in text.splitlines() if line.startswith("| **PERF-07-B** |")]
    if len(rows) != 1:
        raise ValueError("roadmap B dependency row changed/ambiguous")
    return text[start:stop], rows[0]



def admitted_a1_separator(path, source, source_blob, old_mask, new_mask):
    """A1-01: one reviewed LF deletion in a comparison copy, never source."""
    if path != "crates/quervant-core/src/search/unified.rs":
        return None
    expected_blob = "b60322503baa099ef333c9221a9577cd779f6322"
    expected_source = "1183590dd8bd6951c611ae4b48d89babc2237d1f099f30a84b562f35032d1b25"
    expected_old_mask = "d17778aeb6168527c123e94061b16355d44d2fb560a53295092ef2a0975ded2d"
    expected_new_mask = "b88e26fcbd6d52c3241f3fcdecafb917a6b3140982dadf104c884d3c376f1894"
    source_sha = hashlib.sha256(source).hexdigest()
    old_sha = hashlib.sha256(old_mask).hexdigest()
    new_sha = hashlib.sha256(new_mask).hexdigest()
    if (source_blob != expected_blob or len(source) != 768086 or
            source_sha != expected_source or old_sha != expected_old_mask or
            new_sha != expected_new_mask or len(old_mask) - len(new_mask) != 1):
        return None
    before = (
        "/*MASKED:perf07a_u03_projection_selected_order_and_parity*/}\n\n"
        "    // U04 — lazy corruption through the real projector precedes STORED.\n"
    ).encode("utf-8")
    after = before.replace(b"}\n\n", b"}\n", 1)
    if old_mask.count(before) != 1 or new_mask.count(after) != 1:
        return None
    if old_mask.replace(before, after, 1) != new_mask:
        return None
    return {
        "rule": "A1-01",
        "path": path,
        "source_blob": source_blob,
        "source_sha256": source_sha,
        "reviewed_masked_sha256": old_sha,
        "base_masked_sha256": new_sha,
        "removed_bytes": 1,
        "change": "one LF after masked U03 before the exact U04 comment",
        "source_modified": False,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("base", help="full admitted main commit ID")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    if not re.fullmatch(r"[0-9a-f]{40}", args.base):
        raise SystemExit("BASE must be the recorded full commit SHA")
    base = git(root, "rev-parse", "--verify", args.base + "^{commit}").decode().strip()
    before, after = tree(root, A_REVIEWED), tree(root, base)
    failures, bodies, amendments = [], {}, []
    for path, oid in ANCHORS.items():
        if before.get(path, (None, None, None))[2] != oid:
            failures.append(f"authoring anchor mismatch: {path}")
    changed = sorted(path for path in before.keys() | after.keys()
                     if before.get(path) != after.get(path))
    for path in changed:
        old, new = before.get(path), after.get(path)
        if path in ALLOWED_BODIES:
            if old is None or new is None or old[:2] != new[:2]:
                failures.append(f"source type/mode/add/delete: {path}")
                continue
            old_source = git(root, "show", f"{A_REVIEWED}:{path}")
            new_source = git(root, "show", f"{base}:{path}")
            old_mask, old_hash = masked(old_source, ALLOWED_BODIES[path])
            new_mask, new_hash = masked(new_source, ALLOWED_BODIES[path])
            bodies[path] = {"reviewed": old_hash, "base": new_hash}
            if old_mask != new_mask:
                amendment = admitted_a1_separator(path, new_source, new[2], old_mask, new_mask)
                if amendment is None:
                    failures.append(f"source changed outside allowed bodies: {path}")
                else:
                    amendments.append(amendment)
        elif path in PROTECTED_DOCS or path.startswith("docs/architecture/"):
            failures.append(f"critical documentation changed: {path}")
        elif path.startswith("docs/"):
            if new is not None and new[0] not in {"100644", "100755"}:
                failures.append(f"unsupported documentation type: {path}")
        else:
            failures.append(f"unapproved path delta: {path}")
    roadmap = "docs/PERF_OPTIMIZATION_ROADMAP.md"
    if roadmap_basis(git(root, "show", f"{A_REVIEWED}:{roadmap}")) != roadmap_basis(git(root, "show", f"{base}:{roadmap}")):
        failures.append("roadmap B scope/dependency changed")
    result = {
        "status": "PASS" if not failures else "STOP",
        "reviewed": A_REVIEWED,
        "base": base,
        "reviewed_tree": git(root, "rev-parse", A_REVIEWED + "^{tree}").decode().strip(),
        "base_tree": git(root, "rev-parse", base + "^{tree}").decode().strip(),
        "changed_paths": changed,
        "allowed_body_hashes": bodies,
        "admission_amendments_applied": amendments,
        "failures": failures,
    }
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0 if not failures else 3


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(json.dumps({"status": "STOP", "checker_error": str(exc)}, sort_keys=True))
        raise SystemExit(3)
```

## Appendix B — Exact immutable command recorder

Copy verbatim as `record_command.py` beside Appendix A. Place the helpers and command output under the task-owned ignored `target/perf07-b-evidence-a1-<pid>` directory for this resume; leave the reviewed worktree's tracked source clean. Set `PERF07B_ROOT` to the actual `git rev-parse --show-toplevel`, and `PERF07B_EVIDENCE` to that absolute task directory. These are task-specific variables; do not repurpose HOME or CODEX_HOME.

Example for the fixed RED command (the expected return is101, not0):

```sh
python3 "$PERF07B_EVIDENCE/record_command.py" --root "$PERF07B_ROOT" --out "$PERF07B_EVIDENCE/commands" --label red-01 -- cargo +1.98.1 test -p quervant-core --lib segment::reader::perf07b_tests::perf07b_r01_reuse_reads_no_positions -- --exact --nocapture --test-threads=1
```

Use the same argv pattern for each listed command. A wrapper exit 125 indicates a source/environment/recorder integrity problem even if the underlying command happened to return0; it is never acceptance. Raw command return codes are retained separately. Labels cannot be reused. Untracked docs are recorded but allowed; any other unexpected untracked input blocks an acceptance launch. Preserve disjoint user work by the clean-worktree rule, not by weakening this condition. Routine Cargo outputs live in ignored directories.

This recorder does not set a test timeout or serialize production code. Run long commands through the execution environment's ordinary yielding/polling facility and provide progress updates; do not use a single blocking tool wait longer than60 seconds. The only short terminate/kill timeout below is cleanup after an actual interrupted child, not a performance measurement.

**Exact script SHA-256:** `987e0330a3840c4567176668d4d96c805409ac8b21a762669115870429ff80a7`. Hash the extracted file including its final newline.

```python
#!/usr/bin/env python3
"""Record a command against a clean immutable Git revision; no shell."""
import argparse
import datetime as dt
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path


def utc():
    return dt.datetime.now(dt.timezone.utc).isoformat()


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def snapshot(root):
    tracked = git(root, "status", "--porcelain=v1", "--untracked-files=no").decode()
    untracked = [p.decode("utf-8") for p in git(root, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0") if p]
    return {
        "head": git(root, "rev-parse", "HEAD").decode().strip(),
        "tree": git(root, "rev-parse", "HEAD^{tree}").decode().strip(),
        "tracked_status": tracked,
        "untracked_paths": sorted(untracked),
        "unexpected_untracked": sorted(p for p in untracked if not p.startswith("docs/")),
    }


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("argv", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
    if not command or not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,79}", args.label):
        raise SystemExit("command and a safe unique label are required")
    root, out = Path(args.root).resolve(), Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    raw, meta = out / (args.label + ".raw"), out / (args.label + ".json")
    if raw.exists() or meta.exists():
        raise SystemExit("refusing to overwrite an existing receipt")
    before = snapshot(root)
    record = {
        "label": args.label, "argv": command, "cwd": str(root),
        "started_utc": utc(), "before": before,
        "recorder_sha256": digest(Path(__file__).resolve()),
        "command_executed": False, "command_returncode": None,
        "wrapper_exit": 125,
    }
    blocked = bool(before["tracked_status"] or before["unexpected_untracked"])
    error = None
    with raw.open("xb") as output:
        if blocked:
            error = "source is dirty or unexpected untracked input exists"
            output.write((error + "\n").encode())
        else:
            process = None
            try:
                env = dict(os.environ)
                env["CARGO_TERM_COLOR"] = "never"
                process = subprocess.Popen(command, cwd=root, env=env,
                                           stdout=output, stderr=subprocess.STDOUT)
                record["command_executed"] = True
                record["command_returncode"] = process.wait()
            except KeyboardInterrupt:
                error = "recorder interrupted; command is not accepted"
                if process is not None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                    record["command_returncode"] = process.returncode
            except OSError as exc:
                error = f"launch failed: {exc}"
                output.write((error + "\n").encode())
    try:
        after = snapshot(root)
        identity_ok = (before["head"] == after["head"] and
                       before["tree"] == after["tree"] and
                       not after["tracked_status"] and
                       not after["unexpected_untracked"])
    except (OSError, subprocess.CalledProcessError) as exc:
        after, identity_ok = {"snapshot_error": str(exc)}, False
    code = record["command_returncode"]
    if error is None and identity_ok and code is not None:
        record["wrapper_exit"] = code if code >= 0 else 128 - code
    record.update({
        "finished_utc": utc(), "after": after,
        "immutable_source_verified": identity_ok and not blocked,
        "error": error,
        "raw_file": raw.name, "raw_bytes": raw.stat().st_size,
        "raw_sha256": digest(raw),
    })
    with meta.open("x", encoding="utf-8") as f:
        json.dump(record, f, indent=2, sort_keys=True)
        f.write("\n")
    print(json.dumps({"receipt": str(meta), "raw": str(raw),
                      "command_returncode": code,
                      "wrapper_exit": record["wrapper_exit"],
                      "immutable_source_verified": record["immutable_source_verified"]}))
    return record["wrapper_exit"]


if __name__ == "__main__":
    sys.exit(main())
```

## Appendix C — Exact additive-test and frozen-RED check

Copy verbatim as `check_test_isolation.py` in the same directory as `admit_source.py`. It imports Appendix A's exact delimiter routine. In each of the four test-only changed files, enclose **all** newly added tests/helpers/imports in exactly one new marker block:

```rust
// PERF07B_TESTS_BEGIN
// New B tests/helpers/imports only; use the enclosing module's indentation.
// PERF07B_TESTS_END
```

For execute/unified, insert the block immediately before the existing named C2 test module's closing brace. For the integration targets, append it after the original final newline. Keep any added blank lines inside the marker block. Do not move existing imports/tests/comments into the block. All four complete original files must be byte-identical after removing only that block. The reader's new `#[cfg(test)] mod perf07b_tests` and postings' new `#[cfg(test)] pub(crate) mod perf07b_observation` are separately checked; all inherited cfg(test) modules in those files must remain byte-identical.

Run after immutable TESTED exists:

```sh
python3 "$PERF07B_EVIDENCE/check_test_isolation.py" "$PERF07B_ROOT" "$BASE_B" "$RED" "$TESTED" > "$PERF07B_EVIDENCE/test-isolation.json"
```

Require exit 0/PASS and equal R01 body hashes. This is one part of §7's audit: it does not replace review of the two authorized production files, unchanged public signatures, all protected paths or the final TESTED..H freeze. An unsupported/ambiguous extraction is STOP, not permission to widen the accepted region. No implementation agent needs to design an extraction algorithm.

**Exact script SHA-256:** `f8b20485417c66a3389d66b2c92f1f6f61593562021464efd10728e0b6c6a4cf`. Hash the extracted file including its final newline.

```python
#!/usr/bin/env python3
"""Check B-only test additions and inherited cfg(test) modules exactly."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path
from admit_source import function_span, matching_brace

TEST_ONLY_FILES = [
    "crates/quervant-core/src/search/execute.rs",
    "crates/quervant-core/src/search/unified.rs",
    "crates/quervant-core/tests/perf06_c2_physical.rs",
    "crates/quervant-core/tests/pr15g_b_rustfs.rs",
]
MODULE_FILES = [
    "crates/quervant-core/src/segment/reader.rs",
    "crates/quervant-core/src/segment/postings.rs",
]
BEGIN, END = "// PERF07B_TESTS_BEGIN", "// PERF07B_TESTS_END"


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def strip_one_block(text):
    starts = list(re.finditer(r"(?m)^[ \t]*" + re.escape(BEGIN) + r"\n", text))
    ends = list(re.finditer(r"(?m)^[ \t]*" + re.escape(END) + r"\n", text))
    if len(starts) != 1 or len(ends) != 1 or starts[0].end() > ends[0].start():
        raise ValueError("expected exactly one ordered B test marker block")
    return text[:starts[0].start()] + text[ends[0].end():]


def test_modules(text):
    pattern = re.compile(r"(?m)^#\[cfg\(test\)\]\n(?:pub\(crate\) )?mod ([A-Za-z_]\w*) \{")
    found = {}
    for match in pattern.finditer(text):
        name = match.group(1)
        if name in found:
            raise ValueError("duplicate cfg(test) module " + name)
        end = matching_brace(text, match.end() - 1)
        found[name] = text[match.start():end + 1]
    return found


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root")
    parser.add_argument("base")
    parser.add_argument("red")
    parser.add_argument("tested")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    for rev in [args.base, args.red, args.tested]:
        if not re.fullmatch(r"[0-9a-f]{40}", rev):
            raise ValueError("full commit IDs required")
    def read(rev, path):
        return git(root, "show", f"{rev}:{path}").decode("utf-8")
    failures, checked = [], []
    for path in TEST_ONLY_FILES:
        old, new = read(args.base, path), read(args.tested, path)
        if BEGIN in old or END in old:
            raise ValueError("B markers already present at baseline")
        if strip_one_block(new) != old:
            failures.append("non-additive test delta: " + path)
        checked.append(path)
    for path in MODULE_FILES:
        old = test_modules(read(args.base, path))
        new = test_modules(read(args.tested, path))
        if not old:
            raise ValueError("no inherited cfg(test) modules: " + path)
        for name, content in old.items():
            if new.get(name) != content:
                failures.append("inherited test/observation module changed: " + path + "::" + name)
        expected_new = {"perf07b_tests"} if path.endswith("reader.rs") else {"perf07b_observation"}
        if new.keys() - old.keys() != expected_new:
            failures.append("unexpected new cfg(test) modules: " + path)
        checked.append(path)
    reader = MODULE_FILES[0]
    body_hashes = {}
    for rev in [args.red, args.tested]:
        text = read(rev, reader)
        start, end = function_span(text, "perf07b_r01_reuse_reads_no_positions")
        body_hashes[rev] = hashlib.sha256(text[start + 1:end].encode()).hexdigest()
    if len(set(body_hashes.values())) != 1:
        failures.append("R01 body changed after RED")
    print(json.dumps({"status": "PASS" if not failures else "STOP",
                      "base": args.base, "red": args.red, "tested": args.tested,
                      "checked_files": checked, "r01_body_sha256": body_hashes,
                      "failures": failures}, indent=2, sort_keys=True))
    return 0 if not failures else 3


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(json.dumps({"status": "STOP", "checker_error": str(exc)}))
        raise SystemExit(3)
```

## Appendix D — Exact retained codec-test inventory (A1)

At the verified merged baseline, this is the complete default-feature `segment::tests::` subset: **83 registered tests, no ignored registrations**. It includes 67 top-level tests, six phase3 tests and ten phase5 tests. Extract the same prefix from the actual complete lib listing at BASE_B and TESTED, sort bytewise and require exact set equality with this block. Both corrected execution commands must then report 83 passed/0 failed/0 ignored. The names below are source/historical-list evidence; they do not replace the coding agent's actual execution.

Source: [merged segment test module](https://github.com/yduchesne/quervant/blob/8a89fc6d1bca88941967ddc9b29d686b64a0a97a/crates/quervant-core/src/segment/tests.rs), blob `0d50dc3d07034e4c23f73b0a294002520b3d7792`; corroborated by the [committed A-F1 complete lib listing](https://github.com/yduchesne/quervant/blob/8a89fc6d1bca88941967ddc9b29d686b64a0a97a/docs/pr-artifacts/perf-07-a/evidence/f1/f1-lib-list.log). These files remain protected in B.

```text
segment::tests::a2_u01_docfreq_positional_parity_and_zero_materialization
segment::tests::a2_u02_doc_only_and_empty_lookup
segment::tests::a2_u03_doc_id_and_frequency_errors_match_full
segment::tests::a2_u04_all_positional_corruptions_match_full
segment::tests::a2_u05_positional_hypothetical_budget
segment::tests::a2_u06_full_reader_advance_and_phrase_unmodified
segment::tests::a2_u07_lean_mixed_conversion_and_no_clones
segment::tests::a2_u08_cancel_and_corrupt_unselected
segment::tests::a2_u09_trailing_and_repeated_eof
segment::tests::a2_u10_frequency_transport_for_work_charges
segment::tests::a3_u01_feature_and_empty_segment_contract
segment::tests::a3_u02_exact_split_header_one_posting_bytes
segment::tests::a3_u03_block_boundaries_and_monotone_docs
segment::tests::a3_u04_full_lean_and_advance_parity
segment::tests::a3_u05_split_directory_geometry_errors
segment::tests::a3_u06_split_header_and_positional_corruption
segment::tests::a3_u07_directory_offset_and_first_doc_must_match_streams
segment::tests::a3_u08_cancellation_eof_and_unselected_corruption
segment::tests::a3_u09_frequency_and_resource_limits
segment::tests::a3_u10_legacy_encoder_and_reader_unchanged
segment::tests::a3_u11_feature_section_pair_and_dictionary_extents
segment::tests::a3_u12_determinism_and_structural_size_report
segment::tests::a5_u01_feature_and_empty_segment_contract
segment::tests::a5_u02_literal_wire_fixtures_and_absolute_ids
segment::tests::a5_u03_short_forms_and_stream_length_boundaries
segment::tests::a5_u04_long_delegation_and_old_parser_compatibility
segment::tests::a5_u05_source_validation_order_is_preserved
segment::tests::a5_u06_compact_framing_is_canonical_and_bounded
segment::tests::a5_u07_lazy_full_and_lean_parity
segment::tests::a5_u08_cancellation_advance_and_conversion
segment::tests::a5_u09_resource_limits_and_incremental_charging
segment::tests::a5_u10_decode_and_conversion_witnesses
segment::tests::a5_u11_frequency_totals_and_stream_tails
segment::tests::a5_u12_required_feature_matrix_and_extent_errors
segment::tests::a5_u13_structural_size_table_and_determinism
segment::tests::a5_u14_generated_differential_across_all_families
segment::tests::a5_u15_encoder_cost_witnesses
segment::tests::a5_u16_varint_width_and_checked_arithmetic
segment::tests::bounds_pruning_branch_coverage
segment::tests::bounds_round_trip_and_errors
segment::tests::build_error_paths
segment::tests::byte_writer_length_prefix_and_sha
segment::tests::column_encode_and_value_errors
segment::tests::column_multi_value_round_trip
segment::tests::container_builder_and_parse_errors
segment::tests::decoder_rejects_nonmonotone_doc_id_deltas
segment::tests::dictionary_round_trip_and_errors
segment::tests::error_display_and_source_cover_variants
segment::tests::format_footer_and_feature_errors
segment::tests::json_error_paths
segment::tests::limits_getters_and_errors
segment::tests::manifest_error_paths
segment::tests::manifest_feature_order_and_schema_length_errors
segment::tests::manifest_payload_validation_errors
segment::tests::manifest_round_trip_full
segment::tests::model_builders
segment::tests::phase3::phase3_u01_u02_selection_boundaries
segment::tests::phase3::phase3_u04_u05_u06_u14_unselected_corruption_is_rejected
segment::tests::phase3::phase3_u07_u10_budget_parity_exact_and_one_below
segment::tests::phase3::phase3_u08_invalid_keys_are_rejected
segment::tests::phase3::phase3_u11_u12_reader_selected_accessor_and_cache_order
segment::tests::phase3::phase3_u13_generated_fixtures_match_full_decode
segment::tests::phase5::phase5_u01_sizes_and_boundaries
segment::tests::phase5::phase5_u02_seeded_fixtures_match_full_decode
segment::tests::phase5::phase5_u03_u04_unselected_corruption_is_rejected
segment::tests::phase5::phase5_u05_out_of_range
segment::tests::phase5::phase5_u06_version_and_count_mismatch
segment::tests::phase5::phase5_u07_truncation_and_trailing
segment::tests::phase5::phase5_u08_u09_key_validity_parity
segment::tests::phase5::phase5_u10_trailing_bytes_after_selected
segment::tests::phase5::phase5_u11_u12_u16_cache_ownership
segment::tests::phase5::phase5_u17_duplicate_logical_keys_keep_physical_identity
segment::tests::postings_round_trip_and_errors
segment::tests::reader_accessor_errors
segment::tests::reader_error_paths
segment::tests::remap_error_paths
segment::tests::schema_build_and_round_trip
segment::tests::schema_decode_error_paths
segment::tests::schema_tag_mapping_and_errors
segment::tests::stored_decode_error_paths
segment::tests::value_additional_errors
segment::tests::value_states_and_json
segment::tests::writer_reader_primitives
```

## Plan-author validation statement

This document was derived from the pinned repository source and authoring guide and received separate source-based reviews of codec/error fixtures, ownership/accounting and acceptance/evidence requirements. The three supplied Python helpers were syntax-checked. The delimiter helper was exercised against all five actual A-F1 function bodies and positive/negative outside-body controls; the recorder was exercised in an isolated scratch Git fixture for exit 0, expected exit 101, source mutation, dirty preflight and overwrite refusal. Those checks validate the supplied planning utilities only. For A1, the author additionally verified the actual merged tree/files, reproduced the original sole comparison failure from those snapshots, verified the amended comparison and six rejecting controls, and checked the exact 83-name codec inventory. No proposed PERF-07-B Rust implementation, unit/integration suite, real service or performance benchmark was executed by the plan author. The future coding agent must produce all required implementation acceptance evidence itself.
