# PERF-07-E execution report

**Current status: `PERF07_E_F1_REVIEW_PASS_CI_PENDING`.**
The review corrections were qualified unchanged at
`TESTED_F1 = ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree
`7251fed9f48ee8792318458adad335065bd3f877`). All local T01–T07 and QA01–QA19 gates
passed, and independent source/evidence review is complete. Actual workspace
Lines coverage is **94.19% default / 93.84% all-features**. The remaining changes
correct reporting prose; CI for that final delivery is tracked separately.
PR #140 is unmerged. See §5i and the F1 verification report for current evidence.

## 0. Review amendment and qualification (2026-12-01)

The production feature and the 27 library / three real-boundary test inventory
exist. The review amendment strengthens their assertions and reconciles the
status records. It does not change production engine behavior. The only
visibility change is to the existing `#[cfg(test)]` writer-state snapshot and
its test-only return type, for complete mutation atomicity comparisons.

Review findings cover full query/error/projection oracles, real scoring work,
candidate and batch memory cleanup, cold validation and same-owner recovery,
mutation revisions/replay, compaction and flushed reconstruction, persisted
immutable objects, complete held-PIT responses/tokens, and truly empty remote
bootstrap. The source inventory and current verification state are maintained
in [acceptance-inventory.md](acceptance-inventory.md).

The previous `TESTED_E = 6773eb583d1a8d74ef7a58d50775520f301a27d6`
(tree `b92f903cb090dc6245bacacb68f0686118d000bc`) and its green runs are
historical. Their tests omitted required observations, and their results must
not be relabelled as qualification of the strengthened source. The coding agent
subsequently executed full local T01–T07, QA01–QA19 and both coverage regimes on
`TESTED_F1`; those new receipts, rather than the historical runs, support the
current qualification. Run `46797733790` passed for the prior documentation
head `e17941a0…`; final reporting-delivery CI is recorded separately.

Sections 1–5h below are the chronological record of earlier checkpoints. Their
checkpoint-local status statements and reported measurements are preserved for
provenance; they are not reinterpreted as current F1 measurements. This section,
§5i and the current inventory govern the qualified review amendment. PR #140
remains unmerged. No performance measurement is claimed.

## 1. Identities

| Fact | Value |
| --- | --- |
| Admitted `BASE_E` commit | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` |
| `BASE_E` tree | `804de447759adac0350ac763564e8564104cbe96` |
| Accepted PERF-07-D executable source | `5624c039df0181f748652f3f6acf9ecd6064f4ee` (identical non-documentation content) |
| D documentation head compared | `540f24f37c74900bb3341ed169a179a27090bda4` |
| Branch | `dev/perf-07-e` |
| Task worktree | `/home/yduchesne/Dev/Github/yduchesne/quervant-e` (D04 isolation; the user checkout is untouched) |
| Toolchains used | `cargo 1.98.1 (797e8a9bc 2026-08-05)`, `cargo 1.85.0 (d73d2caf9 2024-12-31)` |
| `cargo-llvm-cov` | 0.9.1 (present, not exercised for this candidate) |

At the original checkpoint summarized by this identity table, `TESTED_E` was
not frozen because mandatory bodies were missing. Later historical identities
and execution are recorded in §5g/§5h; the review amendment is governed by §0.

## 2. What is implemented

The production feature is implemented across the whole prescribed surface:
public `PostingsDetail` with the default `Positions` and `with_postings_detail`;
`SchemaError::InvalidPostingsDetail`; canonical descriptor v2 with stable wire
tags and v1 decode defaults; required feature `0x0011/1` exclusive with the older
postings families; the true document-only wire format (markers 8/9/10, singleton,
short and blocked framing with a 128-document directory) with a borrowed,
latching decoder; `TermPostingsBuffer`; mode-directed builder accumulation with
real norms; metadata admission covering schema/feature/marker/norms/field
agreement; `DocIdPosting`/`DocIdPostingsReader` with `SegmentReader::doc_ids` and
`doc_ids_for_entry`; capability rejection from `postings()` before term lookup;
mode-directed compaction (including the persisted-norms guard and zero-count term
omission); manifest schema/feature/reference correspondence on both feature
copies; committed admission ordering (segment feature vs reference, then schema);
the reconstruction detail predicate; the shared compiled-leaf capability
validator wired into the legacy lexical API, unified execution and query-mutation
selection; `LeafData::DocsOnly` generic scoreless membership with a defensive
scoring tripwire; single-term route decline plus `select_keys` statistics
filtering; and the reduced-schema cursor fingerprint with unchanged default bytes.

Documentation: `docs/ARCHITECTURE.md` gained the full PERF-07-E contract section
and `docs/PERF_OPTIMIZATION_ROADMAP.md` a dated IN-PROGRESS status subsection.

## 3. Historical pre-amendment command results (source `cb0c8ce`)

**These rows are historical evidence for `cb0c8ce4837f6938ced87a0fd97753a59e518e69`
only.** They are not current-amendment execution and not final E qualification.

All rows below were run in `/home/yduchesne/Dev/Github/yduchesne/quervant-e` on the
`cb0c8ce` working tree, before the repair-and-completion amendment existed. They
are retained as historical observations. The current executable checkpoint is
`0aa94cd0dfba32f0e0892d60d7a5d42ddc584399` (tree
`5f72dea3ec4658779635a5f9f0a9b93c7c02926d`), followed by documentation-only
`e6541c27766ae9823138755a8e1e11f365edf89f`; see §5a and §5b for the amendment's
own results.

| Command | Result |
| --- | --- |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_capture_default_baseline -- --ignored --nocapture --test-threads=1` (acquisition, later removed) | PASS - 1 selected, 1 passed, 0 failed, 0 ignored; `segment_len=1006 schema_len=80` |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --test-threads=1` | PASS - **11 selected, 11 passed**, 0 failed, 0 ignored |
| `cargo +1.98.1 test -p quervant-core --lib` | PASS - 1294 passed, 0 failed, 1 ignored (pre-existing ignored test) |
| `cargo +1.98.1 test --workspace --all-targets` | PASS - 146 test binaries, every one `ok`; no `FAILED` line |
| `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo +1.98.1 fmt --all` (applied) | Applied on `cb0c8ce`; `fmt --all -- --check` was verified clean again on the amendment checkpoint (§5b) |
| `cargo +1.98.1 doc --workspace --no-deps` | PASS on `cb0c8ce` (historical). `doc` was re-run on `0aa94cd` and passed (§5b) |

Not executed, and therefore not claimed: `cargo test --workspace --all-targets
--all-features`, the MSRV test/doc runs, `cargo llvm-cov` coverage (both feature
regimes), `cargo bench --workspace --no-run`, the benchmark adapter/probe/script
checks, `git diff --check BASE_E..TESTED_E`, T01-T07, and QA01-QA19. The full
QA01–QA19 (nineteen-command) local QA matrix may only be started after `LOCAL_READY`, which is
false because 16 library bodies and all three real-boundary bodies are missing.

## 4. Test-oracle traceability

| Body | Oracles actually asserted |
| --- | --- |
| A01 | 12 valid (mode x type x cardinality) combinations; 8 non-indexed rejections; 18 non-lexical rejections; `InvalidPostingsDetail { field, detail }` literal values; inert `Positions` on non-lexical fields; `UselessField`/`ColumnarTypeUnsupported` precedence; detail-sensitive schema equality; unchanged `FieldOptions::new` |
| A02 | real compilation for all three demand shapes; positive / odd-negative / even-double-negative; duplicated mixed-polarity leaf; `Or(MatchAll, absent)`; impossible `And` sibling; first-failing compiled-leaf order in both AST orders; zero-analyzed-token Term and Phrase under `english`; literal empty phrase rejected earlier by `Query::validate` |
| A03 | frozen D default fingerprint hex unchanged; independently assembled extension digest per detail; extension domain separation; demand wrapper separation; canonical field order |
| F01 | pre-E frozen schema bytes and segment bytes byte-identical; explicit == implicit `Positions`; v2 tags at the prescribed offset; decode/re-encode determinism; declaration-order independence; all-`Positions` v2 rejected; unknown tag rejected |
| F02 (historical, superseded by §5b) | hand-written `[8,1,1,0]`, `[9,1,2,2,0,2]`, `[6,1,2,4,2,2,0,0,2,3,1]`; the pre-amendment body decoded encoder output first and read the DF literal only through the lean view |
| F03 | exact marker and byte length for n in {1,2,127,128,129,255,256,257}; directory entries `(256,128,128)`, `(0,0,0)`, `(512,256,257)`; stream lengths 130/259; full decode plus terminal EOF; empty/duplicate/decreasing/out-of-range/count>N encoder rejections; non-canonical short and blocked counts |
| F04 (historical, superseded by §5b) | the pre-amendment body stopped the advance-triggered schedule, used weaker PF04/PF06/PF07 inputs, and routed eight traversal fixtures through the private decoder. Its 254/254 directory mutation was **not** the prescribed 256/256 stream control |
| F05 | `doc_ids` exact ids and `None` for absent; capability rejection for present and absent terms and for a no-term segment; real frequencies/occurrences for the other modes; cursor reuse/exhaustion/forward-only advance; cancellation-before-consumption and resume; latched error ordering; forged marker inside an adaptive family keeping the adaptive error |
| F06 | E admitted for each reduced detail; E+`POSITIONAL` for an actual Positions extent; no-term E segment; mixed detail in one segment; missing E; v1-with-E; E+adaptive conflict; E without norms (`reduced-detail segment requires field norms`); unchanged default family |
| F07 | default and reduced manifest roundtrip; encode rejection for schema/feature and reference disagreements; decode outer-copy and embedded-copy disagreements independently; E only in optional features; unknown required version |
| W01 | identical memberships and real norms `[3,2,3]` across all three modes; real frequencies for DF/Positions; empty occurrence vectors for DF; all occurrence counts for Positions; Docs marker family and absence of frequency/position streams |

## 5. Evidence that is deliberately absent

- **No coverage number.** Coverage was not measured for this candidate, and no
  floor is claimed.
- **No real-boundary evidence.** No filesystem lifecycle, legacy-fixture
  compaction or RustFS session was run: the prescribed bodies do not exist, and
  running the pinned service without them would produce a false gate.
- **No hosted CI observation (historical note).** At `cb0c8ce` the PR had just
  been opened, so CI was pending by construction. That statement is historical;
  current hosted observations are reported separately in §5b and are not
  evidence of completed E acceptance.
- **No timing, throughput or speedup claim.** PERF-07-I owns performance.

## 5a. Repair-and-completion amendment progress (2026-12-01)

The amendment `PERF07E_REPAIR_AND_COMPLETION_PLAN.md` was executed from
`START_E = cb0c8ce4837f6938ced87a0fd97753a59e518e69` (remote E head and local
branch agreed, clean tree; `main` still `BASE_E`). The work period ended before
all mandatory bodies were finished, so this is an **interrupted continuation, not
an architectural blocker and not waived acceptance work** (C15).

### Production repairs

| Finding | Change | Distinguishing proof | Result |
| --- | --- | --- | --- |
| R1 | `index::merge::compact` now builds one temporary buffer per source term and merges it into the destination only after terminal `Ok(None)`; a zero-count temporary is skipped after the full traversal; empty dictionary fields are not emitted; the DF branch uses exactly one `into_doc_freq()`; Positions moves its occurrences | M06-PD (NOT STARTED) | implemented, not yet acceptance-proven |
| R2 | `encode_doc_id_postings_block` enforces global strict ordering before choosing the encoding width, so a block restart cannot encode a non-increasing id | F03 ordinals 128/256 equal+lower | PASS |
| R3 | `DocIdPostingsDecoder::new` reads blocked header fields in wire order and validates in the fixed semantic order; the minimum-stream check now follows exact extent admission | F04 PF01–PF11, 7 truncations | PASS |

Checkpoints: `21119f8` (repairs), `0aa94cd` (F02–F05 subrows).

### Bodies completed in this amendment

| Body | Newly added assertions |
| --- | --- |
| F02 | Five independent literal payloads decoded **before** the encoder comparison (`[8,1,1,0]`, `[9,1,2,2,0,2]`, `[6,1,2,4,2,2,0,0,2,3,1]`, `[5,1,1,1,1,5,0,1,0,1,0,0,1]`, `[5,1,2,1,1,10,0,2,0,1,0,0,5,1,2,0,6,11]`), then exact encoder equality for each |
| F03 | Block-restart ordering rows at ordinals 128/256 (equal and lower), bounded checked-size-overflow raw header, marker-9 count 1 and 129 canonicality, `[9,1,1,0]` at N=0, overlong-count varint |
| F04 | Bounded paired-fault precedence (PF01–PF11), seven truncation contexts, original `C-block-order` 256/256 stream mutation, `C-block-first`, `C-block-offset` (N=512), and a public `DocIdPostingsReader` prefix/first-error/latch/current/Cancelled schedule for `next` and `advance` entries |
| F05 | Three-document access fixture for all modes, forged extent/count/Docs-capability rows, real forged-adaptive byte-8 feature-first control, cancellation at all four phases on `next` and `advance`, cached-current advance with zero cancellation polls, and a real-segment late-corruption failed-current control |

The former F04 healthy-facade/private-decoder sequence was removed; the required
latch evidence now comes from the failing public facade itself.

### Commands actually executed on the checkpoint source

| Command | Result |
| --- | --- |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f02 -- --nocapture` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f03 -- --nocapture` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f04 -- --nocapture` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f05 -- --nocapture` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --test-threads=1` | 11 selected / 11 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --test-threads=8` | 11 selected / 11 passed |
| `cargo +1.98.1 test -p quervant-core --lib` | 1294 passed / 0 failed / 1 ignored |
| `cargo +1.98.1 clippy -p quervant-core --all-targets -- -D warnings` | PASS |
| `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo +1.98.1 fmt --all` | applied |

Not re-run in this amendment: the full `--workspace --all-targets` suite, the
all-features regimes, coverage, docs, benchmarks, T01–T07 and QA01–QA19.
`LOCAL_READY` is false, so the terminal matrix was correctly not started.

### S1 checkpoint-review corrections (RV1–RV5)

The checkpoint review reopened F02, F04 and F05 as PARTIAL. All four assertion
gaps are now closed on the current source and executed:

| Finding | Correction | Focused result |
| --- | --- | --- |
| RV1 | Literal paired-fault inputs restored: PF04 `raw_blocked(129,0,0,&[],&[],1,64,1)`, PF06 `…(0,64,0)`, PF07 `…(1,u64::MAX,…)`, PF09 `…(2,u64::MAX,…)` at N129; the earlier single-fault controls are retained | `perf07e_f04_…` 1 selected / 1 passed |
| RV2 | Post-error assertions factored into `assert_post_error_schedule` and executed on **both** the `next`-triggered and `advance`-triggered cursors; all eight retained traversal fixtures now run through the public facade with literal prefixes/targets; `Expect::InvalidVarint` added; the private `traversal_err` helper was removed | `perf07e_f04_…` 1 selected / 1 passed |
| RV3 | F02 decodes the DF literal through the full `PostingsReader` as complete `Posting` values with empty occurrence vectors and EOF, keeping the lean view as a sibling; the two non-substantiating trivia assertions were dropped | `perf07e_f02_…` 1 selected / 1 passed |
| RV4 | F05 asserts both entry accessors for each forged extent in all three modes (`usize::MAX as u64` restored), full adaptive recovery (doc 8 / freq 1 / `(0,1,0,0,5)`), both complete four-phase cancellation sequences on the original two cursors including after-EOF, the pinned pristine `[9,1,2,2,0,2]`, and the complete real-entry post-error schedule | `perf07e_f05_…` 1 selected / 1 passed |
| RV5 | Record corrections: historical vs current provenance separated, `D29` closed, superseded 254/254 and weaker-body claims labelled historical, the QA command count corrected, and implemented vs locally-accepted headings distinguished | this report, `acceptance-inventory.md` §7, `decision-register.md` |

Zero-prefix note: no required traversal row fails before its first valid id, so no
zero-prefix failure was executed; the helper's `unwrap_or(0)` fallback is
unreachable for the required rows.

### Remaining delta (exact, in amendment phase order)

1. **Phase 2 remainder:** F06 S01–S21 real-container mutations plus the 12
   marker-family pairs and legal no-term controls; F08 quantitative
   owner/cache/limit rows. (F02/F04/F05 corrections are closed by §5b-S1 and are
   no longer part of the remaining delta.)
2. **Phase 3:** complete W01 (U six-document corpus, Keyword counterpart,
   five-state boundary, full occurrence tables, no-document and absent-only
   controls) and the three M06-PD partial-deletion fixtures that prove R1.
3. **Phase 4:** Q01–Q08, M01–M06, P01.
4. **Phase 5:** `tests/common/perf07e.rs`, I01, I02, RF01.
5. **Phases 6–8:** `TESTED_E` freeze, T01–T07, QA01–QA19, records, delivery.

## 5c. S1–S3 continuation results (2026-12-01)

Resumed from `CHECKPOINT_E` = `e6541c27766ae9823138755a8e1e11f365edf89f`
(tree `6f92b585c971e632db9226cfdda1855409bf93a9`), which was documentation-only
after the executable checkpoint `0aa94cd0dfba32f0e0892d60d7a5d42ddc584399`
(tree `5f72dea3ec4658779635a5f9f0a9b93c7c02926d`). `main` remained `BASE_E`.
The frozen fixtures were re-verified byte-identical and were not reacquired.

| Stage | Work | Commit |
| --- | --- | --- |
| S1 | RV1–RV5 corrections (literal paired faults, public-facade schedule on both trigger paths, full DF values, all F05 siblings, record provenance) | `2d382a9` |
| S2 | F06 full real-container mutation table S01–S21 + 12 marker pairs + no-term controls; F08 quantitative rows with scoped observations at the real decode sites | `dba317a` |
| S3 | W01 complete corpora and controls; M06 original schedule plus the three M06-PD partial-deletion fixtures with the producer differential | `eb06dd8`, `88d5dd0` |

**R1 is now acceptance-proven** by
`perf07e_m06_empty_deleted_and_noop_generations`: for each of `Positions`,
`Docs` and `DocsAndFreqs`, one physical segment holds two documents, the only
term-bearing document is deleted, compaction produces one segment holding solely
the absent-`title` document, and the output is asserted to have no dictionary or
postings object, the exact required-feature list, descriptor version 1/2, real
`[0]` norms, the exact section-kind list, an empty optional list, the expected
capability behaviour with no dictionary left, a byte-for-byte match against an
ordinary-builder rebuild, an unchanged held g1 PIT, an unchanged `CURRENT`
across a repeated no-op compaction, and an equal fresh-reopen output.

### Commands executed on the reported source

| Command | Result |
| --- | --- |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f02_literal_docs_and_frequency_bytes -- --nocapture --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f04_docs_corruption_and_terminal_validation -- --nocapture --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f05_reader_capabilities_and_cursor_states -- --nocapture --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f06 -- --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_f08 -- --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_w01 -- --test-threads=1` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_m06 -- --test-threads=1` | 2 selected / 2 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --test-threads=1` | **14 selected / 14 passed** |
| `cargo +1.98.1 test -p quervant-core --lib` | 1297 passed / 0 failed / 1 ignored |
| `cargo +1.98.1 clippy -p quervant-core --all-targets -- -D warnings` | PASS |
| `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo +1.98.1 fmt --all` | applied (`--check` clean at the reported state) |

`LOCAL_READY` is still false, so the terminal matrix, coverage, benchmarks and
the service group were correctly not started.

### Remaining delta (exact)

1. Q01–Q08 in `src/search/perf07e_tests.rs` and the private `execute`/`batch`
   E submodules.
2. M01–M05 and P01 in `src/index/perf07e_tests.rs`.
3. `tests/common/perf07e.rs` and the I01/I02/RF01 bodies with their fixed
   schedules and counters.
4. `TESTED_E` freeze, T01–T07, QA01–QA19 (both `Lines` regimes ≥ 85%), records,
   delivery.

## 5d. S3 review corrections (2026-12-01)

Applied the bounded corrections from `PERF07E_S3_REVIEW_AND_COMPLETION_INSTRUCTIONS.md`
on top of `S3_HEAD` = `578c53ac65c02376ae42f25122b18afeb717d448` (tree
`a9a3d4fa4210ed9484734e0dc811707e5a4f695f`), whose last executable checkpoint was
`88d5dd089d0415244bb983671f875f2003f8bc11`. Main stayed `BASE_E`; the frozen
fixtures were re-verified (1006 B / `d448d8b2…`, 80 B / `47393ac1…`) and not
recaptured.

| Section | Correction | Evidence |
| --- | --- | --- |
| 3 (E-S3-06) | F06: per-iteration descriptor/count checks for both no-term controls, full literal dictionary projection, checked `ByteReader` schema walk with the exact ID/name/detail triples, outer-integrity pre-parse that does **not** negotiate features | `perf07e_f06_…` 1 passed |
| 4 (E-S3-01) | F08 rewritten to the prescribed vocabulary: independent resets before each facade construction; Docs/DF/Positions views; partial-drop, all-postings-no-EOF and cancel-resume histories with their literal E/B tuples and cold recovery; the real 31-byte Positions payload corrupted at byte 10 (`ZeroFrequency(1)` then the truncated doc delta); same-owner retry; sibling Docs/DF/Positions fields; identical-bytes independent owner; two-reader last-owner release; refusal/sticky; decoded-entry and allocation boundaries; facade-wrapped DF/P preflights | `perf07e_f08_…` 1 passed |
| 5 (E-S3-02) | W01: literal `n` table, shared canonical ids d0/f1/n2/p3, every stored record and whole field map, complete Fields/Source projections, DF empty occurrences, P `(doc_id,freq)` pairs, complete Docs payload literals, five-state Source vectors, absent-only stored/Fields/Source | `perf07e_w01_…` 1 passed |
| 6 (E-S3-03/04) | M06 folded into the single canonical body (original schedule as a private helper first, then the three PD fixtures); complete CountOnly response assertions, exact capability errors, raw feature list with the existing baseline multiplicity, persisted manifest decode through CURRENT, physical/effective visibility, identity and CURRENT stability | `perf07e_m06_…` 1 passed |
| 8 (partial) | M04: six ordered detail transitions plus default-legacy→reduced with exact `SchemaMismatch`, untouched CURRENT and original-schema recovery | `perf07e_m04_…` 1 passed |

Commit `0d98180` carries sections 3–6; the M04 body is in the following checkpoint.

### Commands executed

| Command | Result |
| --- | --- |
| `cargo +1.98.1 test -p quervant-core --lib segment::perf07e_tests::perf07e_f06_… -- --exact --nocapture --test-threads=1` | 1 selected / 1 passed |
| `… perf07e_f08_detail_limits_certificates_and_owners -- --exact …` | 1 selected / 1 passed |
| `… perf07e_w01_writer_omission_norms_and_values -- --exact …` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib index::perf07e_tests::perf07e_m06_… -- --exact …` | 1 selected / 1 passed |
| `… perf07e_m04_existing_index_detail_change_rejected -- --exact …` | 1 selected / 1 passed |
| `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --test-threads=1` | **14 selected / 14 passed** |
| `cargo +1.98.1 test -p quervant-core --lib` | 1296 passed / 0 failed / 1 ignored |
| `cargo +1.98.1 clippy -p quervant-core --all-targets -- -D warnings` | PASS |
| `cargo +1.98.1 fmt --all` | applied |

`cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --list` reports **13**
library names before M04 and **14** after it; the remaining names are Q01–Q08,
M01–M03, M05 and P01.

### Remaining delta

1. Q01–Q08 in `src/search/perf07e_tests.rs` plus the private `execute`/`batch`
   E submodules.
2. M01, M02, M03, M05 and P01 in `src/index/perf07e_tests.rs`.
3. `tests/common/perf07e.rs` and I01/I02/RF01.
4. `TESTED_E`, T01–T07, QA01–QA19 and both coverage regimes.

`LOCAL_READY`/`REMOTE_READY` remain false; no coverage figure, service topology
or performance claim is reported.

## 5e. Continuation: M/P bodies and Q01 (2026-12-01)

After the S3 review corrections the remaining order was continued. Commits
`24128f9` (M01/M02/M03/M05/P01) and this checkpoint (Q01) add six bodies:

| Body | Result |
| --- | --- |
| M01 | lifecycle V g1 (3 docs, one segment) → g2 (upsert/delete/insert → 2 segments, 5 physical, 3 live) → real compact (1 segment) with all three details, per-key norms `b2/c2/d3`, remapped `alpha` occurrences `(0,1,0,0,5),(2,1,0,11,16)`, complete projection and an unchanged held g1 PIT |
| M02 | two committed indexed-only (not stored) segments → compact; frequencies `a2/b1`, `1/1`, norms `a3/b2`, numeric order b/a, phrase matches b only; STORED is never consulted |
| M03 | `DuringPostings`/`BeforeEncode`/`BeforePublish` cancellation at occurrence 1 with a Drop-reset hook: exact `Cancelled`, unchanged CURRENT/generation/visibility/PIT, one retry to the correct output. E bodies now compact through a per-call flag because the public helper's process-wide static is permanently set by the test hook |
| M05 | E Docs manifest/reference → valid E DF segment reaches the schema comparison (`SchemaMismatch`, exact detail); E DF reference claiming E → non-E default segment fails the feature comparison first (`CorruptCommittedState`, exact detail); both recover after republishing the original manifest |
| P01 | stored and indexed-only patch semantics for both reduced modes, `UnrecoverableField` with atomic preservation, and `SourceMismatch`/`field=None` precedence in `reconstruct_from_segment` |
| Q01 | the 45-case operator × field × demand matrix (Term/Prefix/Glob/Regex/Fuzzy), absent terms, four populated phrases with independent per-key BM25 contributions, the empty snapshot, zero-analyzed-token rows on an english schema, and the all-alpha-deleted subrow |

`cargo +1.98.1 test -p quervant-core --lib perf07e_ --list` now reports **20**
names; the library inventory target is 27, so Q02–Q08 remain absent.

### Remaining delta

1. Q02–Q08: Boolean/typed siblings, validation precedence (index module),
   executor limits/cancellation (private `execute` submodule), query-mutation
   selection, batch (private `batch` submodule), pagination/binding, and legacy
   API/route preservation.
2. `tests/common/perf07e.rs` and I01/I02/RF01.
3. `TESTED_E`, T01–T07, QA01–QA19 and both coverage regimes.

## 5f. Continuation: Q01–Q03, Q05, Q07, Q08 (2026-12-01)

Bodies added after `5e`: Q02 (`716632c`), Q05 and Q07 (same commit), Q08
(`d747fcb`) and Q03 (`c4725b7`). The library inventory is now **25 of 27**
named bodies; the two absent ones are Q04 (executor limits/cancellation/ledger)
and Q06 (batch retained-amount accounting), and all three integration bodies
remain absent.

Findings handled strictly inside the fixed contract:

- The legacy `LexicalSearcher` returns relevance order (`a, d, b`), not numeric
  order, for the scored frequency/positional rows; the independent oracle now
  matches that documented ordering.
- The 24-document route fixture needs its own BM25 statistics (N=24, df=24,
  total=24); a parameterised oracle was added and the six-document rows keep the
  original helper.
- The execute-module scorer/handoff counters are thread-local and accumulate, so
  every route row resets them before its request.
- A capability error from query-mutation selection surfaces as
  `IndexError::Contract(QueryError::InvalidQuery(UnsupportedPostingsDetail))`,
  not as a `MutationRejected` variant.
- Q03's recovery row must clear the injected panic before its supported request;
  the other rows keep it armed to prove no reader I/O happened.

### Remaining delta

1. Q04 and Q06 (private `execute`/`batch` E submodules with the exact ledger
   constants and cancellation schedule).
2. `tests/common/perf07e.rs` and I01/I02/RF01.
3. `TESTED_E`, T01–T07, QA01–QA19 and both coverage regimes.

## 5g. Completion: all 27 library bodies and the three real boundaries (2026-12-01)

`TESTED_E` = `6773eb583d1a8d74ef7a58d50775520f301a27d6`, tree
`b92f903cb090dc6245bacacb68f0686118d000bc`. The library inventory is the full
**27** prescribed bodies and the three integration bodies exist at file scope
with their exact prescribed names.

### Bodies added in this stage

| Body | Scope |
| --- | --- |
| Q04 | real unscored generic evaluator + count visitor on a Docs fixture; exact work (12/12 all-live, 11/11 masked), exact candidate peaks via typed one-under cap pairs (9/384, 3/48, 6/256, 2/32), scanned-limit rejection before any callback, three real corruption variants with zero callbacks and healthy recovery, and the measured cancellation schedule 1..=P (0<P<=256) |
| Q06 | one public six-slot batch with ordered outcomes, local capability failures, the slot-4 group `[0]`/`Sum(Signed(50))`, plus six real `execute_slot` retained-amount checks (`1103+12F`, `137`, `3446+36F`) each released to zero |
| I01 | real `FsDirectory` lifecycle with fresh reopens, held g1 PIT, real compaction and the explicit no-op commit, byte-identical original objects — **30/26/3/12/1** |
| I02 | genuine pre-norms fixture unchanged, mixed g2 generation, three oracle views, real compaction to one current-default segment — **21/87/0**, immutable originals verified |
| RF01 | real pinned RustFS with four absent workspaces, cold bootstraps, compact→absent-key-tombstone publication to g4, cold g4 reopen — **30/26/3/12/1** and provider pairs **1→1, 2→2, 1→1** |

Findings handled inside the fixed contract: the public batch needs an explicit
`BudgetPolicy` with batch aggregate ceilings; a Docs field must be excluded from
the statistics field list (masked statistics would otherwise read postings); the
evaluator releases its reservations before returning, so the exact peak is pinned
through the one-under cap pair's `requested` value; and RF01 must reuse one remote
key prefix across all four workspace suffixes.

### Terminal gates on `TESTED_E` (all PASS)

| Gate | Command | Result |
| --- | --- | --- |
| T01 | `cargo +1.98.1 test -p quervant-core --lib perf07e_ -- --nocapture --test-threads=1` | 27 selected / 27 passed / 0 failed / 0 ignored |
| T02 | same with `--test-threads=8` | 27 selected / 27 passed |
| T03 | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical perf07e_i01_real_fs_postings_detail_lifecycle -- --exact --nocapture --test-threads=1` | 1 passed; 30/26/3/12/1 |
| T04 | `cargo +1.98.1 test -p quervant-core --test pr07_compatibility perf07e_i02_legacy_mixed_default_capabilities_compact -- --exact --nocapture --test-threads=1` | 1 passed; 21/87/0 |
| T05 | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1` | **6 passed** including RF01 with its exact counters and provider pairs |
| T06 | `cargo +1.98.1 test -p quervant-core --all-features --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1` | 1 passed |
| T07 | `cargo +1.98.1 test -p quervant-core --all-features --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1` | 7 passed |

Service topology: runtime `podman`, image
`rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c`,
container `ffd15ae384f74da36badeb0ed957a6ca1748193ac98194201f43e17fbc036c46`,
endpoint `http://127.0.0.1:19007`, region `us-east-1`, task-unique bucket, health
probe 1. The session trap removed the exact captured container and confirmed its
absence.

| QA | Command | Result |
| --- | --- | --- |
| QA01/QA02 | `fmt --all -- --check` on 1.98.1 / 1.85.0 | PASS |
| QA03/QA04 | `clippy --workspace --all-targets [--all-features] -D warnings` on 1.98.1 | PASS |
| QA05/QA06 | same on 1.85.0 | PASS |
| QA07–QA10 | `test --workspace --all-targets [--all-features]` on 1.98.1 / 1.85.0 | PASS, no failed binaries |
| QA11 | `llvm-cov --workspace --all-targets --fail-under-lines 85` | PASS, **Lines 94.50%** (branches 88.77%) |
| QA12 | same with `--all-features` | PASS, **Lines 94.23%** (branches 88.60%) |
| QA13/QA14 | `doc --workspace [--all-features] --no-deps` | PASS |
| QA15 | `bench --workspace --no-run` | PASS (compilation only) |
| QA16 | `test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | PASS |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` | PASS |
| QA18/QA19 | `check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` on 1.98.1 / 1.85.0 | PASS |

Branch coverage is reported as measured (llvm-cov reported a branch column).
No timing, throughput or speedup claim is made.

## 5h. Hosted observation and final disposition (2026-12-01)

The delivered head `bd1d50a88ff184f73e04da48dfcb336739488fb8` adds only
`README.md` and `docs/**`; `git diff --name-only 6773eb5..bd1d50a` lists exactly
those six paths and `git diff --name-only 6773eb5..bd1d50a -- . ':!docs/**'
':!README.md'` is empty, so the qualified `TESTED_E` source and every
verification input are unchanged.

Hosted observation on that head: run `46769799353` (`pull_request`, Rust CI),
conclusion `success`, all five jobs green — `rust` 18m18s,
`msrv` 7m37s, `rustfs` 2m25s, `benchmark-adapter-contract` 1m42s,
`python-benchmark-framework` 4m21s.

### Disposition

`PERF07_E_LOCAL_ACCEPTANCE_PASS_CI_PASS`

- Every required local gate and every real-service gate passed on `TESTED_E`.
- All required hosted checks are green for the delivered merge-integration run.
- Independent review is still pending; the agent does not self-approve and the PR
  stays draft and unmerged.

### Teardown

The service-session trap removed the exact captured task container and confirmed
its absence; no task-owned workspace directories remain; the implementation
worktree is retained and the foreign untracked PERF-06-B artifact is untouched.

## 6. Current open work

The corrected source and all local verification evidence have passed independent
review. F1-R1/F1-R2 repair coverage-column labels and stale current-status prose
only. No source/test/configuration change or rerun of the qualified local gates
is required. The remaining delivery gate is the actual CI result for the final
reporting-only head, recorded with its source relationship. PR #140 is unmerged.

## 7. Current teardown record

The coding agent completed separate pinned RustFS construction and terminal
sessions. Both recorded `session_exit=0`, `cleanup_failed=0` and successful
full-ID absence proof for their captured container; the RF01 tests explicitly
removed their four owned workspaces. Independent review checked those current
receipts in the F1 archive. The teardown in §5h remains historical and is not
substituted for these sessions. No new service was started for the reporting
review; the existing checkout and unrelated artifacts remain preserved.

## 5i. F1 verification (2026-12-01)

`FIX_E_F1` `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree
`7251fed9f48ee8792318458adad335065bd3f877`) was pulled fast-forward, audited and
qualified unchanged as `TESTED_F1`; no source fix was required. T01–T07 and
QA01–QA19 all pass on that candidate (27/27 and 27/27 library bodies, I01
30/26/3/12/1, I02 21/87/0, RF01 30/26/3/12/1 with provider pairs
`(1,1),(2,2),(1,1)`, T06 1, T07 7), workspace Lines coverage is **94.19% default
and 93.84% all-features**, and both RustFS sessions ended with `session_exit=0`,
`cleanup_failed=0` and the exact container proved absent. Full detail, including
the V01–V13 closure rows and the evidence SHA-256, is in
[PERF07E_F1_VERIFICATION_REPORT.md](PERF07E_F1_VERIFICATION_REPORT.md).

Independent review confirmed the source and archived receipts. The initial F1
summary mislabeled the llvm-cov columns: 94.50% / 94.23% are Regions and
88.80% / 88.63% are Functions; branches were not measured. F1-R1 corrects the
current Lines figures from the unchanged QA11/QA12 logs. F1-R2 reconciles the
current inventory, report and roadmap while preserving historical checkpoints.

Status: `PERF07_E_F1_REVIEW_PASS_CI_PENDING`. The correction is reporting-only;
final reporting-delivery CI remains a separate gate, and the PR is unmerged.
