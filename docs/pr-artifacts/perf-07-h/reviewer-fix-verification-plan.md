# PERF-07-H reviewer fixes — local verification and closeout

**Assignment.** Qualify the reviewer fixes already on `dev/perf-07-h`, repair only the narrow issues authorized in §7, publish the evidence and fast-forward push the branch. Assume unlimited engineering effort, compute budget and elapsed time for this assignment. Actual machine limits and the query budgets under test still apply. A successful checkpoint always means **record and continue immediately**. Continue independent work when another gate is externally blocked. An effort estimate, long test, large matrix or context transition is never a stop condition.

## 1. Identities and authority

| Name | Commit | Tree |
| --- | --- | --- |
| BASE_H, post-G main at review | `5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47` | `53c78600b4304105b551e956e41176d22c9683b3` |
| HISTORICAL_H, original tested H | `9009563ca8ed86cd3347820b88ba1337832c4e57` | `7ec2c3274b9c286ba59e9846c344f88a7389e7a3` |
| REVIEWED_H, original documentation/evidence head | `ea0bd812d46335e2ff76a8e0de06d368aa5a36eb` | `a37bae989ccf33d9e5baf20469f0e719b7df9f15` |
| FIX_SOURCE, direct child of REVIEWED_H | `6c8faaab660b9a7bf7e5d5ff94749ea9e10f3c70` | `b149639041dbd9f3f7784175014a6e360f04b76e` |
| START / CANDIDATE / TESTED / FINAL | Resolve the published plan head, each clean candidate, the locally qualified source, and the final evidence head at execution. Record full SHAs and trees. | Inspect source and ancestry at each transition. |

Repository is `yduchesne/quervant`. Read this plan alongside `docs/pr-artifacts/perf-07-h/plan.md`, especially §§3, 6–10 and 12–14. Its literal fixture tables and original invariants remain acceptance criteria. This amendment controls verification order, authorized repairs, corrected writer geometry and attribution. Apply `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md` §§3A–3G, 27 and 37. The 22-path reviewer delta includes nine Rust files. Checkout and verify the exact source before diagnosing a discrepancy.

**Starting evidence.** On clean FIX_SOURCE the reviewer ran pinned 1.98.1 formatting, core library/test Clippy with warnings denied, all 11 H library bodies together with eight threads in the default regime, and real FsDirectory I01. All passed. Q08 observed 128 pruned rows and 377 vs 505 ordinary preparations. I01 observed the compacted G3 probe and 40/360/36/1 with root removal. These are focused reviewer results. The coding agent owns the source-qualified acceptance campaign in §§4–6. Hosted CI remains unobserved.

## 2. Design, scope and files

The approved H implementation attaches optional, metered Single-only physical-block bounds to the exact verified column owner. The existing F strict positional Keyword Top-K path translates the appropriate local endpoint into shared ordinal space. It may skip detailed sort preparation only when a full K+1 heap strictly dominates the block. It must traverse postings to EOF, count all live matches, check duplicate keys and hash/ordinal obligations, and preserve work, logical memory limits, errors, binder and held-tail order. Equal endpoints, unsupported states, missing proofs and excluded request shapes take their prescribed ordinary path. H-off leaves F active. Forced materialization exercises the independent existing fallback.

A fresh public writer commit uses the default block width. Compaction honors the configured width of 128. Keep the writer, compactor, manifest, durability, codec, object store and public API contracts frozen. Exercise public compaction with the descending K1 probe in §3. The tested benefit is fewer sort-row preparations. PERF-07-I owns timing, QPS and memory-performance qualification.

| Owner | Changed acceptance components relative to REVIEWED_H |
| --- | --- |
| Verified geometry / reader | `crates/quervant-core/src/segment/column.rs` (test-only limits adapter and test-module visibility), `src/segment/column/perf07h_tests.rs` and `src/segment/reader/perf07h_tests.rs` under the same crate. |
| Query | `src/search/unified.rs` (test-only duplicate observer and typed/geo control), `src/search/unified/perf07h_tests.rs` and `src/search/unified/perf07h_tests/review_cases.rs`. Scope is the amended test portions. |
| Public local / remote | `tests/common/perf07h.rs`, `tests/perf06_c2_physical.rs` (I01), `tests/pr15g_b_rustfs.rs` (RF01). The new public helper checks the two compacted pages after the existing provider-pair measurement. |
| Evidence and docs | `docs/pr-artifacts/perf-07-h/` and only the H passages of README, architecture, testing and PERF roadmap. Use the tracked H local and RustFS runners. Preserve historical archives, manifests and executed plans. |

Use existing private H/F controls, owner constructors, budget/phase ledgers, public search, projection, PIT, batch and aggregation APIs. A test hook belongs in the existing scoped test module. New production probes, global flags, allocation/cache designs, formats, dependencies, API surfaces, writer changes, CI modifications and benchmark claims require a different task. There is no pending architecture decision for this coding agent.

## 3. Fixed acceptance map

Track each ID below in addition to the original implementation checklist. For each group record its implementation location, actual focused and terminal receipts or explicitly justified carryover, candidate and topology. Inspect the assertions and then execute the containing body. A passing outer name alone does not establish every promised subcase.

| ID | Run and inspect | Required observations |
| --- | --- | --- |
| A01 B01/B02 | Geometry, parser ceilings, allocator, owner and corruption controls | Keep B01's 27 geometry cells. At the real B02.5 optional allocation/entry ceilings and overflow, genuine base-owner admission and refusal are distinguished. Exact-capacity results depend on measured capacity. For B02.6 use freshly framed corrupt input, including UTF-8, row/state/ordinal/offset and later STORED validation. Compare exact typed error/detail across ordinary, metered and one-shot-refused paths; check the armed fault was consumed, charge released and the clean owner immediately recovers. Verify retained backing, final owner release, nested and worker isolation. |
| A02 B03 and Q02.6 | Long-value proof and ordinary candidate errors | Test 80/79 at the actual logical boundary. A long Single on a losing matched row yields the same 79/80 error on both arms. A long MultiOne exercises its real vector-allocation limit. Use the real candidate handler, full two-entry heap and real bound owners with the query-local limit applied after owner validation. Dead physical matches and live nonmatches with the only long value still disqualify the proof; live short matches succeed. |
| A03 Q01 | Both demands × two positive field/direction combinations × K10/K100; H-on, H-off/F and forced materialized | Assert entire public response, independent ordered winners/lookahead via actual token, projections, BM25 bits or None, totals, generation/view and opaque token. On dense positive H512 expect 384 ordinary vs 512, 128 prunes, 1 rejected block. Require real decoder, metadata, duplicate-check and scoring observations. Preserve original reverse-sort zero-prune control. |
| A04 Q02.1–.5 | Thresholds, full K+1, equal endpoint/byte-key tie break, Missing/Null/Value, unsupported states and real two-segment classes | Follow the actual continuation to the second expected key. For a losing B129 class assert 129 prunes; when it can compete assert zero. Compare complete responses and preserve the frozen ordinary decision for a block entered before heap fullness. |
| A05 Q03 | Sparse fixture, real committed masks, physically dead/unmatched ineligible states; widths 31/128/1024 | Sparse H-on 192 ordinary vs 256 and 64 prunes. Committed delete cases 192 live matches/0 prunes, 254/62, and dense 511 after the best-row deletion. Verify real physical ordering, mask and persisted width after sentinel compaction. Check exact/one-under budget, work and ledger receipts. Missing/Null/MultiOne on an unmatched row or a committed dead former match makes its block ordinary. Dead-shaped cases retain 255 matches. Width 31 has 17 decisions/6 rejected/92 pruned; width 1024 one decision and zero prunes. |
| A06 Q04 | Duplicate-live segments, Linear/prefilter/raw-key controls, forced collision, exact strategy, local-rank translation | Require actual losing duplicate errors with H-off/materialized reference, correct saved-error order, exact complete winner fields and next retained key for both K sizes. In the shared-rank counterexample Asc returns a-000001 then a-000002 and B prunes 129; Desc returns b-000000 then b-000001 and B prunes zero. |
| A07 Q05 L01–L10 | Same prepared owner set per demand, fresh private meter per arm, both bounded arms and real materialized control | Use §4's literal table. Check type, requested/limit, actual work/scanned, EOF, callbacks and all release snapshots. Reserve incoming 300 first, keep 300 across the primary fork Drop, release retained heap and then the harness reservation exactly once. A provisional fault at 128 gives 129 attempts/128 callbacks on **each bounded arm**, with primary refusal winning in L10. |
| A08 Q05 L11/L12 | Real 1024-byte candidate keys, K100, independent primary refusal pairs and public same-owner recoveries | At cap 32896 the 30th candidate requests 33930 after 29 retained/32799 bytes. At 1,000,000 bytes expect heap101/114231, retained IDs 27..127, page 127..28, long cursor ending doc-0028/r000099, lookahead 27. All L11/L12 long-key arms recover through K100. Short-key L01–L10 and Q06 recover through K10: page 127..118, cursor doc-0118/r000009, lookahead 117, heap 11/1265. Check the full public page, materialized comparison, demanded score bits and mechanism on the same snapshot. |
| A09 Q06 | Same prepared inputs per demand; independent healthy H-on and H-off baselines. Fault at provisional doc128: sweep all targets 1..527 on both bounded arms and both demands. Held-tail doc256 uses its specified selected binder targets. | Healthy 526 polls, Decoder257 at absolute 261, ReadyBinder at 525/526. Every prefix has its exact error, phase, work/scanned, EOF/tail/ledger and recovery assertions. Targets 1..526 cancel; at 527 the saved fault surfaces. First setup poll precedes ledger creation. Check nested unwind and actual healthy worker while parent H is disabled. |
| A10 Q07 D01–D06 | Cold then warm positive; real H budget/allocate/retain refusals at fresh owner construction, then warm B/B3 on that same owner before testing F; B3 unavailable and B cold/evicted/contended; family/eager/materialized/legacy controls | Missing optional H alone leaves F active; absence of its prerequisite declines F. Require actual observed state, not a flag standing in for the underlying cache. d/f/p counts 512 with no hits, cursor, H decisions or G jumps. Verify exact capability error and real route counters on excluded requests. |
| A11 Q07 D07–D11 | Real cursor and stale binding, Boolean/phrase/multisort/relevance, empty/singleton, invalid demands, typed and geo, aggregation and three-slot batch | Verify literal public output or typed error with zero H decisions. Unpinned batch omits cursors, projects f32 score bits, preserves valid siblings when the middle slot is invalid, and reports pre-cancellation per slot. Aggregate count and retained memory release are observed. |
| A12 Q08 | Real in-memory writer, G1 → mutation G2 → compacted G3 → no-op G3, then held G1 | Ten requests on each view; V10 follows V03's real token. Repeat on identical warm snapshot with H enabled/disabled. Compare full public result, input-derived projection, BM25 bits, binding, token fields, original bytes, owner and retained bounds backing. Apply a **Legacy V01** token to the same Legacy request on the new snapshot to isolate stale binding. Held/current batch and count aggregation totals 512/505. |
| A13 compacted positive and I01 | Warm compacted view, p:common, NoScores, rank Desc, MissingLast, K1; actual next page | N506/M505. Q08 must observe physical IDs 128..255 pruned, 377 ordinary on vs 505 ordinary off, continuation zero prunes. First doc-0382/r2116, next doc-0381/r2115. I01 observes these pages through real FsDirectory on G3, plus the original lifecycle 40 successful searches/360 hit checks/36 token checks/1 stale rejection and exact root removal. I01 supplies public semantics; only Q08 exposes the private mechanism. |
| A14 RF01 | Same K1 probe after the compacted provider-pair observations, with actual cold-bootstrap RustFS and the original mutation/tombstone/no-op/held schedule | Compacted **G4**, held G1. Original 40/360/36/1, provider pairs (1,1),(2,2),(1,1), zero provider delta on stale rejection, byte-identical original objects, four workspaces cleaned and exact container absent. |
| A15 evidence | Source, old and new coverage headers, archived members, implementation/command/decision ledgers and status | Historical default Lines 94.61%, Regions 94.84%, Functions 89.37%. All features Lines 94.29%, Regions 94.59%, Functions 89.20%. Historical QA10 has a retained passing receipt only; the prior first-failure diagnosis and cleanup remain unverified. Current-source numbers must come from new receipts. |

## 4. Frozen limits and fault triage

Private U257 fresh-meter literals are below. Initial global is zero unless specified. Before Drop segment and outstanding counters agree; after Drop both reach zero. Preserve all original §8.8/§8.9 assertions, including denominators, typed errors and recovery.

| Refusal | Limit → requested | Work / scanned | Pre-Drop entries / bytes | Bounded next / EOF |
| --- | --- | --- | --- | --- |
| L01 leaf entries | 256 → 257 | 514 / 257 | 256 / 4096 | 257 / 0 |
| L02 matched entries | 513 → 514 | 771 / 257 | 257 / 4112 | 258 / 1 |
| L03 scored entries | 770 → 771 | 771 / 257 | 514 / 16448 | 258 / 1 |
| L04 leaf bytes | 4111 → 4112 | 514 / 257 | 256 / 4096 | 257 / 0 |
| L05 matched bytes | 16447 → 16448 | 771 / 257 | 257 / 4112 | 258 / 1 |
| L06 scored bytes | 32895 → 32896 | 771 / 257 | 514 / 16448 | 258 / 1 |
| L07 scanned | 256 → 257 | 512 / 256 | 256 / 4096 | 257 / 0 |
| L08 work | 770 → 771 | 514 / 257 | 257 / 4112 | 258 / 1 |

Exact whole-query successes separately use 771 entries, 32896 bytes, 257 scanned or 771 work with other caps generous. Incoming global 300 shifts the three byte pairs to 4411/4412, 16747/16748 and 33195/33196; exact overall byte success is 33196. A materialized primary failure can precede candidate replay. Do not impose synthetic bounded-callback counts on it.

Q06 saved-candidate sweep checkpoints: poll 1 has no ledger; at 131 the ledger is 127/2032, at 260 it is 255/4080, Decoder257 at 261 gives 256/4096, work 512/scanned 256. For 262..524 use 257/4112. Binder 525 and 526 have zero segment balance after completed primary, no tail/completion. Target 527 returns the original saved error after all 526 polls. Every actual ledger releases its charge. Compare the complete traces at every target, not just these examples.

## 5. Checkout, focused verification and readiness

1. From a clean checkout fetch `origin/main` and `origin/dev/perf-07-h`. Resolve START to the fetched branch tip. Save both full identities and trees. Keep other people's dirty changes by creating a separate worktree. For a clean branch at an ancestor use `git merge --ff-only "$START"`. If main advanced record it and work from the pinned H base. No rebase of the source under test.
2. Run the following **in a preflight subshell**. Its required result is exit zero. Apply D01–D03 to discrepancies before any source-dependent gate. Examine every post-FIX_SOURCE path and its contents. A script under docs still counts as an executable input.

```bash
BASE_H=5241f1be92ee54d81cf8af4f75bf0fdf6a93cf47
HISTORICAL_H=9009563ca8ed86cd3347820b88ba1337832c4e57
REVIEWED_H=ea0bd812d46335e2ff76a8e0de06d368aa5a36eb
FIX_SOURCE=6c8faaab660b9a7bf7e5d5ff94749ea9e10f3c70
START=$(git rev-parse refs/remotes/origin/dev/perf-07-h)
(
  set -euo pipefail
  git merge-base --is-ancestor "$BASE_H" "$HISTORICAL_H"
  git merge-base --is-ancestor "$HISTORICAL_H" "$REVIEWED_H"
  test "$(git rev-parse "$FIX_SOURCE^")" = "$REVIEWED_H"
  test "$(git rev-parse "$FIX_SOURCE^{tree}")" = b149639041dbd9f3f7784175014a6e360f04b76e
  git merge-base --is-ancestor "$FIX_SOURCE" "$START"
  test "$(git rev-parse HEAD)" = "$START"
  test -z "$(git status --porcelain=v1 --untracked-files=all)"
  git diff --name-status "$REVIEWED_H" "$FIX_SOURCE"
  git diff --name-status "$FIX_SOURCE" "$START"
  git rev-parse origin/main "$START" "$START^{tree}"
)
```

3. Verify historical `docs/pr-artifacts/perf-07-h/evidence/perf07h-evidence.tar.gz` SHA-256 `d562af0ffe5c720a1f8f871b894d5b249fb34d36dd22c0a4e20b922adadc225a`, exact safe regular member set and all 301 checksums against `members.sha256` and `members.txt`. Compare fresh extraction with the source member names. Record original blob IDs so the final archive checks can prove preservation. The old archive has a distinct source and must never acquire new receipts.
4. Set up one unique **external** evidence root and record its path. Capture `rustc -Vv`, Cargo, fmt, Clippy for both pinned toolchains, cargo-llvm-cov/LLVM availability, Git, Bash, Python, OS, disk, clock, environment override absence and eventually service runtime/image digest. Give this campaign its own Cargo target directory if another checkout shares target outputs. The initial candidate is the clean START after the doc-only equivalence check. Commit narrow executable repairs before refreezing. Until publication, keep diagnostics/ledgers outside the checkout.
5. Use the following Bash definitions. For a new candidate or a retry choose a fresh, numbered evidence directory. The status file survives a shell exit. `gate` records the status and returns control so an independent command can run. Before readiness inspect every status row, runner source/metadata status, inventory and required marker; the wrapper's return to shell is never acceptance. If the separate status file cannot be written, stop only the affected evidence work and use D09.

```bash
ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"
CAMPAIGN=$(mktemp -d "${TMPDIR:-/tmp}/perf07h-review-XXXXXXXX")
H_ART=docs/pr-artifacts/perf-07-h
CANDIDATE=$(git rev-parse HEAD)
export PERF07H_EXPECTED_HEAD="$CANDIDATE"
export PERF07H_EVIDENCE="$CAMPAIGN/focused-001"
unset QUERVANT_PR15I_D3C_STRATEGY QUERVANT_PR15I_D3C_PREFILTER_PROFILE
gate() {
  local label="$1" rc
  shift
  if bash "$H_ART/run-local.sh" "$label" "$@"; then rc=0; else rc=$?; fi
  printf '%s\t%s\t%s\t%s\n' "$PERF07H_EXPECTED_HEAD" "$PERF07H_EVIDENCE" "$label" "$rc" >> "$CAMPAIGN/gate-status.tsv" || return 2
  return 0
}
```

### Focused gate batch

```bash
gate RUNNER-LOCAL bash -n "$H_ART/run-local.sh"
gate RUNNER-SERVICE bash -n "$H_ART/run-rustfs.sh"
gate H-LIST cargo +1.98.1 test -p quervant-core --lib perf07h_ -- --list
gate H-SERIAL cargo +1.98.1 test -p quervant-core --lib perf07h_ -- --test-threads=1 --nocapture
gate H-PARALLEL cargo +1.98.1 test -p quervant-core --all-features --lib perf07h_ -- --test-threads=8 --nocapture
gate REG-F cargo +1.98.1 test -p quervant-core --lib perf07f_ -- --test-threads=1
gate REG-G cargo +1.98.1 test -p quervant-core --lib perf07g_ -- --test-threads=1
gate REG-B cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --test-threads=1
gate H-FS cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07h_i01_real_fs_sort_bound_lifecycle -- --exact --test-threads=1 --nocapture
gate F-LINT-S cargo +1.98.1 clippy -p quervant-core --all-targets --all-features -- -D warnings
gate F-LINT-M cargo +1.85.0 clippy -p quervant-core --all-targets --all-features -- -D warnings
gate RF-COMPILE cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs --no-run
gate RF-LIST cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs perf07h_rf01_real_rustfs_sort_bound_lifecycle -- --ignored --exact --list
```

H-LIST is exactly the 11 named B01/B02/B03 and Q01..Q08 in the table at the start of original §8. H-SERIAL/H-PARALLEL require 11 passed in each regime and `PERF07H_Q08_COMPACTED_PASS pruned=128 ordinary_on=377 ordinary_off=505 total=505`. REG-F/G/B require 12/10/20. H-FS requires exactly one real test, `PERF07H_COMPACTED_PROBE_PASS generation=3 total=505 first=doc-0382:r2116 next=doc-0381:r2115` and `PERF07H_I01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 root_removed=true`. RF-LIST is one ignored registration. Compile/list have no real-service success implication. Caught deliberate panics require a passing body, expected detail and verified restoration.

**READY_LOCAL** requires every mandatory source row A01–A14 present, A15 historical proof completed, source scope verified, all applicable focused local receipts passing on the final clean source, correct H and regression counts, successful actual I01 with both markers, clean candidate and all local terminal tools ready. If the sole external problem is a service-only prerequisite, split the independent local group from the service group, document the boundary and finish available local work. Missing implementation or assertions keep dependent readiness false. Apply D07 or D13. On green, record the readiness receipt outside the checkout, set `TESTED="$CANDIDATE"`, and continue immediately.

**READY_REMOTE** additionally requires the real RF01 body compiled/listed, a responsive authorized runtime, the runner's pinned image present or obtainable and a runner-owned loopback port, workspaces and namespace. Use one terminal RustFS session. The historical session and focused reviewer results are sufficient construction history; repeating a service construction campaign adds no requirement here.

## 6. Terminal verification and invalidation

On READY_LOCAL set `export PERF07H_EVIDENCE="$CAMPAIGN/terminal-001"` with `PERF07H_EXPECTED_HEAD="$TESTED"`. Run this applicable batch once after readiness. Inspect each actual test target and report aggregate counts. Neither test counts nor coverage percentages are frozen to historical values.

```bash
gate QA01 cargo +1.98.1 fmt --all -- --check
gate QA02 cargo +1.85.0 fmt --all -- --check
gate QA03 cargo +1.98.1 clippy --workspace --all-targets -- -D warnings
gate QA04 cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings
gate QA05 cargo +1.85.0 clippy --workspace --all-targets -- -D warnings
gate QA06 cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings
gate QA07 cargo +1.98.1 test --workspace --all-targets
gate QA08 cargo +1.98.1 test --workspace --all-targets --all-features
gate QA09 cargo +1.85.0 test --workspace --all-targets
gate QA10 cargo +1.85.0 test --workspace --all-targets --all-features
gate QA11 cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85
gate QA12 cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85
```

Require zero exits and zero failed tests. QA11/12 require actual workspace TOTAL **Lines ≥85%**. Capture the header and TOTAL row, Lines, Regions and Functions under their correct labels. Do not add exclusions or lower the floor. Keep default and all-features results separate. QA13/14 (docs), QA15 (bench compilation) and QA17 (script fixture suite) may carry over under original §10.5 only if you record an explicit per-gate equivalence audit: relevant source delta from HISTORICAL_H including cfg(test) regions in mixed files, doc includes/build inputs, benchmark/script inputs, dependency manifest, toolchain and feature/topology contract. Cite the actual old archive member as `CARRIED_FROM_9009563c`. When equivalence is unavailable run that gate:

```bash
gate QA13 cargo +1.98.1 doc --workspace --no-deps
gate QA14 cargo +1.98.1 doc --workspace --all-features --no-deps
gate QA15 cargo +1.98.1 bench --workspace --no-run
gate QA17 env RUSTUP_TOOLCHAIN=1.98.1 bash benchmarks/scripts/test-scripts.sh
```

QA17 expects 108/0 and five fixture classifications CAPTURED, BUILD_REFUSED, RECORD_REFUSED, REPORT_REFUSED, EMPTY_REPORT, with actual environment-dependent branches noted. There are no H QA16/18/19 gates. No profiler run or blanket ignored-workspace suite.

**Real-service terminal.** Run from the same clean immutable TESTED checkout after READY_REMOTE. The shared integration fixture changed, so RF01 and session cleanup require fresh execution. Retain the existing runner's complete T04/T05/T06 batch.

```bash
PERF07H_SERVICE_MODE=terminal PERF07H_EXPECTED_HEAD="$TESTED" \
PERF07H_EVIDENCE="$CAMPAIGN/remote-001" bash "$H_ART/run-rustfs.sh"
```

Use responsive Podman, else Docker, loopback port 19007/19017/19027 and `rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`. T04 runs 8 pr15g_b_rustfs bodies; T05 one perf06_b1_rustfs; T06 seven pr13_remote_proxy. Each runs pinned stable, all features, serial ignored bodies. Require T04 generation-4 compacted marker and RF01 `successes=40 hit_checks=360 token_checks=36 stale_errors=1`, pairs (1,1),(2,2),(1,1). Require T05 B1 pass marker and T06 h06–h12. Check every source-before/after, command/tee status, runtime-responsive full ID absence, `session_exit=0` and `cleanup_failed=0`. Never count registration or a failed container inspect as service success.

| Change after a receipt | Required rerun |
| --- | --- |
| Only an H library test or test-only helper/control | Affected body and H serial/parallel, both fmt and affected lints, four workspace test regimes and two coverage regimes. Carry an unchanged service gate only with an explicit non-test production, fixture, runner and tool/topology equivalence record. |
| Shared integration fixture or RF01 | Affected I01/RF01, local Rust test/coverage/lint gates and the real terminal service session. I01-only changes invalidate I01 and its local Rust gates. |
| Docs/evidence only | Compare exact paths/contents, source identity, links, checksums, fresh extraction, diff hygiene. |
| Environment only, source unchanged | Retain failed receipt, correct diagnosed prerequisite, rerun only affected gates with fresh labels. |
| New executable change still needed after terminal started | Accumulate authorized repairs. Refreeze once and apply this table. No full repeat for every intermediate edit. Production change invokes D13. |

## 7. Decision matrix and narrow-fix authority

For every exception preserve the original command, output, variant/details, source and topology first. Record decision ID, observed trigger, classification, proof/receipt, action taken, changed files, invalidated gates, owner, disposition and next step. The last row catches anything the other rows do not cover.

| ID / class | Observed condition | Preauthorized decision and limit | Receipt, owner and continuation |
| --- | --- | --- | --- |
| D01 AUTO | Local checkout behind or contains unrelated edits | Fast-forward a clean checkout or use a separate clean worktree at START. Retain other changes. | Record old/new SHAs. Continue S0. |
| D02 AUTO | FIX_SOURCE is an ancestor and intervening changes, including any new remote tip during work, are proved reporting-only | Integrate by fast-forward or apply only your evidence onto the clean newer docs head, then recheck TESTED→FINAL equivalence. | Record path/content classification, ancestry and remote SHA. Repeat docs checks only. |
| D03 HARD STOP | Ancestry/parent/tree mismatch after a fresh fetch, concurrent executable changes, rewritten history, or a docs conflict with ambiguous correct content | Leave history intact and preserve the work. No force push, rebase, overwriting concurrent code or picking another source. | Send exact SHAs and conflicting paths to owner. Finish independent historical/evidence work. |
| D04 AUTO | Missing prescribed tool/component, renamed receipt label or zero/unexpected test filter | Install the specified pinned component using normal authorized setup. List real target names and correct the command to the original registered exact body. | Capture tool version, original/corrected argv and inventory. No zero-match pass or substitute suite/toolchain. |
| D05 AUTO | Rustfmt reports whitespace/import ordering inside amended code | Run pinned formatting, inspect the full delta, keep mechanical changes restricted to authorized files. | Commit, refreeze, apply §6 invalidation. No production formatting churn. |
| D06 AUTO | Compile/lint diagnostic names only an amended test/helper and the fix follows an existing type/API unambiguously | Permit import, explicit type, equivalent test-only alias, borrow/clone at the same observation site or expression split. Preserve inputs, guards, ownership duration, ordering, values and comparisons. | Save diagnostic and minimal diff, run affected body and both focused lints, commit and refreeze. No suppressions, new deps or semantics changes. |
| D07 AUTO | A failing assertion and the fixture source prove one wiring/observation error with one prewritten correct value or behavior in this plan/original §8–9 | Repair only that row: e.g., use the frozen demand paired with the actual token, warm the named owner, scope guard around the measured call, reset observer at the prescribed boundary or read the specified slot. Preserve all cases and the independent oracle. | Record failing control, source proof, correction, real route and paired passing result. Refreeze. Choosing another expectation or weakening a literal goes to D13. |
| D08 AUTO | Actual allocator capacity selects documented B02.3 alternative, cache/optional bound refuses as designed, unwind test emits an expected panic, or documented script branch depends on installed programs | Assert measured alternative and mandatory generous/fault controls, ordinary fallback semantics, restoration and final pass. | Record actual branch and observation. Continue. Never fabricate execution of the other branch. |
| D09 AUTO | Tee/metadata/source capture failed, evidence label reused, evidence volume full or target contaminated | Preserve partial attempt, correct external directory or isolated target, use new attempt number. At project 60% disk threshold inspect `df -P .` and reclaim only identified task-owned expendable build outputs after dependent processes finish. | Record cause, failed and replacement receipts. Never delete unrelated data, archives, workspace history or other containers. If externally blocked, D10. |
| D10 DEFER AND CONTINUE | Pinned component/image unreachable, no responsive authorized runtime, all three ports occupied, or confirmed external service/setup failure | Try permitted standard setup and responsive alternate local runtime. Finish independently ready local groups. Retry affected work when prerequisite changes. | State exact missing dependency/probe and environmental owner. Do not kill another process, use a mock/provider substitute or mark pending service green. |
| D11 DIAGNOSE | A gate fails outside the amended lines, or outcomes differ on repeated unchanged runs | Keep first failure. Reproduce the exact failing test on isolated REVIEWED_H with matching tools/feature/topology; compare candidate. Classify introduced regression, feature defect, deterministic pre-existing failure, demonstrated nondeterminism, environment/harness or unresolved. A single successful retry waives nothing. | Use D05–D07/D09 only for their explicit triggers. Otherwise D13 for source repair. Carry on with independent groups. |
| D12 AUTO | Reporting claim, link, count, percentage heading, source or disposition disagrees with the retained raw evidence | Correct from actual member names/output. Mark unavailable proof unverified. Preserve historical bytes and failed attempts. | Record correction and verify paths/hashes/source equivalence. Docs-only repair follows §6. |
| D14 AUTO | Green checkpoint, long-running test, large remaining matrix, context boundary or repeated unchanged progress status | Save ledger and next uncompleted gate. Monitor the authorized process or resume from its recorded state; continue through publication. | No user escalation. Effort, duration, or completing only the local half is never itself a blocker. |
| D13 HARD STOP — default | Any unforeseen/unmapped case, an ambiguous oracle, unexplained public/order/error/resource/prune/provider difference, or need to change production, format, writer, limits, dependencies, service contract, earlier F/G/B behavior or expected literal | Stop the affected work. Preserve the exact reproducer, competing facts, source/owner/demand, original expectation and smallest design decision. Do not improvise, waive, remove cases, introduce retries/ignores, loosen thresholds or replace a real path with a synthetic success. | Project owner/reviewer decides. Finish independently authorized work. Report incomplete if it remains unresolved. |

Narrow repair sequence: preserve failing attempt → isolate the smallest case → establish matrix trigger → make the minimal authorized edit → rerun focused diagnostic → commit and refreeze → apply §6 to eligible receipts. Formal acceptance requires clean-source execution. A failed feature assertion that exposes an actual production defect is a hard stop for implementation even when the defect looks small.

## 8. Evidence, publication and acceptance

**Ledger.** Retain all successful and failed attempts in the external root, including diagnostic repeats. For every gate record actual argv, cwd, SHA/tree, toolchain, features, topology, test-thread setting, inventory, exact counts, result and member path. Local source-before, command, tee, source-after and metadata statuses must all be 0. Inspect the service runner's own corresponding status files and session cleanup. For each A01–A15 row, capture the source/assertion, focused evidence, terminal evidence, any applicable carryover and disposition separately. Never relabel an old receipt as executed on a newer candidate. Historical workspace passes were 2895/2940/2895/2940.

**Packaging.** Create one new archive `evidence/review-fix-<TESTED first 12>.tar.gz` with an adjacent `review-fix-<TESTED first 12>-members.sha256`. Include full new receipts, failed attempts, readiness decision, provenance, command and artifact index, markers and cleanup proof. Use an independently created staging directory outside the repo and a separate empty extraction directory. Preserve the historical archive and its two member lists byte-for-byte. Add new checksum entries to the outer SHA256SUMS. Never package credentials, toolchains, build trees, live workspaces or unrelated files.

One reproducible Linux packaging sequence follows. Set PACK to the staged new receipts, verify it is task-owned, set TESTED, ROOT and CAMPAIGN from this run, and keep the output archive and exterior manifests outside PACK. Require successful exit for every step.

```bash
(
  set -euo pipefail
  EVID="$ROOT/docs/pr-artifacts/perf-07-h/evidence"
  TAG="review-fix-${TESTED:0:12}"
  CHECK=$(mktemp -d "${TMPDIR:-/tmp}/perf07h-unpack-XXXXXXXX")
  test -d "$PACK"
  test -z "$(find "$PACK" ! -type f ! -type d -print -quit)"
  (cd "$PACK" && find . -type f -printf '%P\0' | LC_ALL=C sort -z) > "$CAMPAIGN/member-names.nul"
  test -s "$CAMPAIGN/member-names.nul"
  (cd "$PACK" && xargs -0 -a "$CAMPAIGN/member-names.nul" sha256sum --) > "$EVID/$TAG-members.sha256"
  tar -czf "$EVID/$TAG.tar.gz" -C "$PACK" --null -T "$CAMPAIGN/member-names.nul"
  python3 - "$EVID/$TAG.tar.gz" "$CAMPAIGN/member-names.nul" <<'PY'
from pathlib import Path, PurePosixPath
import sys, tarfile
expected = Path(sys.argv[2]).read_bytes().decode().split('\0')[:-1]
with tarfile.open(sys.argv[1]) as archive:
    members = archive.getmembers()
    assert len(members) == len(expected) == len(set(expected))
    assert all(m.isfile() and not PurePosixPath(m.name).is_absolute()
               and '..' not in PurePosixPath(m.name).parts for m in members)
    assert [m.name for m in members] == expected
PY
  tar -xzf "$EVID/$TAG.tar.gz" -C "$CHECK"
  (cd "$CHECK" && sha256sum -c "$EVID/$TAG-members.sha256")
)
```

Refresh the new outer checksum entries once per filename, retaining the historical archive entry. Verify `(cd "$ROOT/docs/pr-artifacts/perf-07-h/evidence" && sha256sum -c SHA256SUMS)`. Check that every cited receipt is a real tar-relative path. Record regular file count, archive and member-manifest SHA-256s. A rerun on a new candidate must retain the earlier failed attempt with its real SHA.

**Documentation.** Update only the H status sections and the H evidence records. Reconcile source-identities, commands and implementation checklists, decisions, correctness/readiness, archive README, implementation-and-verification, roadmap and local PR-body text. Preserve both executed plans. Keep the historical and amended campaigns distinguishable. Do not rewrite the unretained historical QA10 failure as proven. No timing/throughput/RSS or hosted-CI claim. State which conditional branches actually ran.

| Condition | Disposition |
| --- | --- |
| Any mandatory source row absent, gate failed/skipped/blocked, missing service proof, unattributed result or missing required evidence | `PERF07_H_REVIEW_FIX_VERIFICATION_INCOMPLETE`. Name each affected group, its cause and smallest unresolved dependency. Continue all remaining independent work. |
| A01–A15 complete, required current-source gates pass, carryovers have explicit equivalence, real session/markers and cleanup verified, archive and final source checks pass | `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`. Record both TESTED and FINAL. |
| CI is outside this assignment | `CI_UNOBSERVED`. No polling, merging or release completion claim. |

**Publish.** Commit docs/evidence separately. Verify `git merge-base --is-ancestor "$TESTED" HEAD`, `git diff --name-status "$TESTED" HEAD`, `git diff --check "$TESTED" HEAD`, `git diff --check "$BASE_H" HEAD`, exact doc/evidence-only contents and a clean worktree. A runner or embedded input under docs counts as executable. Verify remote head again, use `git push origin HEAD:refs/heads/dev/perf-07-h` and confirm `git ls-remote origin refs/heads/dev/perf-07-h` equals the final full SHA. If the remote moved apply D02/D03. Keep the local PR-body artifact ready; do not open a new PR, merge or post messages as part of this assignment.

**Final coding-agent report.** Lead with disposition. Give all commit/tree identities, every narrow repair and decision ID, command results keyed to actual archive paths, exact test counts, both compacted probes and mechanism vs public evidence, held-view totals, provider pairs/cleanup, coverage under the proper headers, archive hashes/member counts, any carryover or unexecuted conditional, every unresolved failure, source equivalence and remote push verification. The reviewer should be able to check each claim from the artifacts alone.
