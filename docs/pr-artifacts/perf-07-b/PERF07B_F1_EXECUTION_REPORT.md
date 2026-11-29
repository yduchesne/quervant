# PERF-07-B-F1 execution report

## Scope

Narrow fixup under the authoring guide's §37 closing review findings F1–F4 on
PR #136. It changes only test assertions/cleanup, one test-only helper region and
three API comment blocks. No production behaviour, public API, format, feature,
test registration, ignore attribute, query count or dependency changed, and no
performance claim is made.

| Identity | Value |
| --- | --- |
| `MAIN_BASE` | `8a89fc6d1bca88941967ddc9b29d686b64a0a97a` |
| `FIX_BASE` | `5a2b79219e441bf7eadb2362601befcc0ea3956b` (tree `c5f3cfd7ebcc1222266a6a51267b50f1ccaa8906`) |
| `FIX_TESTED` | `05d6cc78ffb0b5b03a0c1c6c2305ec3cb4c06fd5` (tree `e9f59d0e3540209e81da9549edb9f2ee1eedff0d`) |
| `H_FIX` | see the terminal receipt (documentation/evidence only after `FIX_TESTED`) |
| Plan | `PERF07B_F1_DETAILED_FIXUP_PLAN.md`, SHA-256 `120dc137fc58fb1dcaeaeb308c85807dce697c1098dd497f2782ce93667af352` |
| Canonical patch | SHA-256 `fc8ff19805c79dba2f0c848f93372673b4c03aa8d16ac7df1c026623983d5eb2` |
| Source delta | applied diff byte-identical to the canonical patch (`cmp`, evidence/f1/applied.patch) |
| Disposition | `PERF07_B_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING` |

## Worksheet (§2.4)

Eight answers with symbols are recorded verbatim in
`evidence/f1/worksheet.md`: mutex-held join deadlock; unlock→join→diagnose
ordering; `physical::callbacks()` increment site; why healthy 30 prevents a
vacuous zero; why D0 may publish after a later key error; why D0's forced repeat
has `F=1, I=0, A=0`; why the unmetered Full probe cannot prime a query owner; and
why repeated-response equality alone cannot establish literal correctness.

## F1–F4 results

| Finding | Change | Evidence |
| --- | --- | --- |
| F1 | Both R12 contention closures return `(handle, received)`; the cache lock is released before `join`, then a worker panic is resumed or the retained receive error is reported with the case-specific message. | Normal R12 passes all four cases (`f1-focused-01`); **LOCK-EMPTY** and **LOCK-READY** disposable controls each reject with exactly the prescribed diagnostic, one selected/failed test, binary exit 101, runner exit 0. |
| F2 | Q04: pristine-owner guards (doc count 32, key order, norms), exact one-byte positional mutation, full `Counts` matrix, `q04_assert_query_witness` (strict/evaluator/callback), independent unmetered Full probe, 15 primaries + 7 controls = 22 searches. | `f1-focused-01` prints the complete matrix; D0 first `150/0/1/1/1`, repeat `0/1/0/0/0`, forced `150/0/1/0/0`; healthy first/repeat callbacks=30; every primary callbacks=0; probe `V=B=147` with all other counters zero. |
| F3 | RF01 asserts the singleton's complete literal `title`/`n`/`tag` projection and both singleton and absent `generation`/`view_ordinal`/`aggregation` before retaining responses. | Real RustFS `f1-rustfs-pr15g-b`: all three bodies pass, RF01 `requests=28 pairs=14 per-hit=242 provider_before=1 provider_after=1`. |
| F4 | Three comment blocks (`DocFreqPosting`, shared `read_one_with`, `DocFreqPostingsReader::next`) now describe ordinary versus certified access. | `f1-qa-13`/`f1-qa-14` docs build; patch scope audit. |

## Bounded rejecting controls (§5.1)

| Control | Worktree | Build | Runner | Binary exit | Diagnostic | Selected/failed |
| --- | --- | --- | --- | --- | --- | --- |
| LOCK-EMPTY | detached `FIX_TESTED`, own attempt dir | 0 | 0 | 101 | `PERF07B R12 case 1: worker did not finish while the cache lock was held: Timeout` | 1 / 1 |
| LOCK-READY | detached `FIX_TESTED`, own attempt dir | 0 | 0 | 101 | `PERF07B R12 case 2: worker did not finish while the cache lock was held: Timeout` | 1 / 1 |

Both finished inside the five-second receive bound (no outer-timeout
termination), the injected diff is exactly two added lines per case, and both
injections were removed from the disposable worktrees and are absent from
delivered source.

## Acceptance (all on `FIX_TESTED`)

| Item | Result |
| --- | --- |
| Baseline at `FIX_BASE` | `f1-base-unit` 20 passed; `f1-base-phys` 2 passed |
| Inventories before/after | lib 1254 (20 `perf07b_`), physical 16, RustFS 3, `segment::tests::` prefix 83 — **identical name sets**, empty added/removed sets |
| Focused §10.2 (9 commands) | `f1-focused-01`…`09` all exit 0: 20/20/20 B units, 15 `perf07a_`, 85 codec (83 prefix + 2 named collisions), 72 reader, 63 `c2_`, 26 `c3_`, 16 physical |
| Real FsDirectory / RustFS | `f1-rustfs-pr15g-b` 3 bodies passed (RF01 28/14/242, provider 1→1); `f1-rustfs-perf06-b1` 1 body passed; pinned image `rustfs/rustfs@sha256:1803faef…`, Podman, `127.0.0.1:19007`, healthy on probe 1; container removed |
| QA01/02 | fmt clean on 1.98.1 and 1.85.0 |
| QA03–06 | clippy `-D warnings` clean on both toolchains × default/all-features |
| QA07–10 | workspace tests green in all four combinations, zero failed |
| QA11 | **93.85 %** lines (83 025 total, 5 104 missed) |
| QA12 | **93.47 %** lines (84 535 total, 5 520 missed) |
| QA13/14 | docs build |
| QA15 | `bench --no-run` ok |
| QA16 | adapter contract 6 passed |
| QA17 | script suite 108 passed / 0 failed |

## Final adversarial self-review

| Counterexample | Rejecting/positive evidence |
| --- | --- |
| Worker blocked on the parent-held mutex, hanging the suite | The two disposable controls fail with the intended Timeout diagnostic and exit 101 inside the bound; the repaired parent unlocks before joining. F1-I1. |
| Zero callback count caused by an unused/never-incremented witness | The healthy first and repeat searches on the same fixture report exactly 30 completed callbacks with one strict route and one evaluator. F1-I2. |
| A repeated D0 query wrongly suppressing the key error | D0 repeat asserts `H=1` and still returns `InvalidUtf8{doc key}`; forced asserts `F=1, I=0, A=0`. F1-I3. |
| A failed or incomplete positional traversal publishing a fact | P29, P29+D0 and Early-cap rows assert `F=0, I=0, A=0` on all three attempts. F1-I3. |
| The Full probe accidentally sharing a query owner and priming it | The probe opens an unmetered `SegmentReader::open` over a separately rebuilt container, never enters a snapshot and asserts all cache counters zero. F1-I4. |
| Two equally wrong singleton/absent responses passing repeat equality | Literal input-derived singleton key/projection/score and absent metadata are asserted before retention. F1-I5. |

Residual risks: the controls prove cleanup for a worker waiting on this mutex,
not termination of an arbitrarily defective worker (bounded by the runner); the
fixed fixtures cannot prove every possible corruption; timing and cache
effectiveness remain PERF-07-I's scope. No production behavior changed, so no new
correctness risk was accepted.

## Rule ledger

| Rule | Observation |
| --- | --- |
| D01 | fresh `FIX_BASE`/`MAIN_BASE`/PR #136 identities matched §1; all seven source blobs matched |
| — | canonical patch extraction returned exactly the §1 SHA-256; `git apply --unidiff-zero` applied cleanly; `cmp` confirmed identity |
| D11 | both controls produced the exact exit-101/one-failure/case Timeout diagnostic; runner exit 0 |
| D15 | broad codec filter reports 85; exact prefix stays 83; both recorded, no rename |
| D09 | not triggered: port 19007 free, Podman available, healthy on the first probe |
| D22 | raw logs preserved losslessly as Base64 with decoded hashes |
| D14 | no source change after `FIX_TESTED`; all 17 QA and both real-service targets run on it |

No rule required a hard stop; no oracle, expectation or fixture was changed to
obtain green. Historical B/A evidence is byte-preserved.

## Delivery

Normal push to the existing branch and update of PR #136 (draft/readiness
preserved). Hosted CI status and the terminal receipt are recorded after
`H_FIX`; independent re-review and merge remain maintainer-owned.
