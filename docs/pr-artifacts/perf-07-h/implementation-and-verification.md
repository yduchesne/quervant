# PERF-07-H implementation and verification

Disposition: **`PERF07_H_VERIFICATION_INCOMPLETE`**. The production change and
eleven library bodies plus the real-filesystem lifecycle are implemented and
passing; the real-RustFS RF01 body is implemented, compiled and listed but has not
been executed because no service session was started. Q07.D10/D11 and Q02.6
remain documented gaps (see `implementation-checklist.tsv`).

## Source delta

- `segment/column.rs`: optional `KeywordSortBlockBound` vector retained by
  `ColumnGeometry`, built once by the authoritative metered v2 parser without a
  second row traversal, metered via `MetadataMeter::extend`/`charge`/`finalize`,
  measured from real capacity, plus the copied borrowed `KeywordSortBlockView`,
  `block_index`/`admitted_bound`, and the test-only one-shot allocate/retain
  seams.
- `search/unified.rs`: `KeywordBlockPruner` (one cached decision per physical
  block), a shared compact obligation helper, the `const PRUNE` parameter on
  `consider_compact_ordinal_candidate`, the four call-site selections, the scoped
  H-disable control, and the test-only observation counters.
- `segment/reader.rs`: only a test-module declaration.
- New library test files `segment/column/perf07h_tests.rs`,
  `segment/reader/perf07h_tests.rs`, `search/unified/perf07h_tests.rs`; new
  public-boundary fixture `tests/common/perf07h.rs`; I01 in
  `tests/perf06_c2_physical.rs`; RF01 in `tests/pr15g_b_rustfs.rs`.
- No production change to `search/execute.rs`, postings, writer/compaction,
  manifests, S3 adapter, Cargo files, workflows or public API.

## Observed mechanism witnesses

| Fixture | H-on | H-off |
| --- | --- | --- |
| H512 positive K10/K100 | 384 ordinary preparations, 128 prunes, 1 rejected block | 512 preparations, 0 decisions |
| Sparse H512 | 192 preparations, 64 prunes | 256 preparations |
| U257 K10 | 128 preparations, 129 prunes, 2 rejected blocks | 257 preparations |

Whole-response, score-bit, cursor and held-PIT equality hold for H-on/H-off on the
same request, including the real-filesystem lifecycle.

## Gate results

See `commands.tsv` for the exact commands and observed counts. All QA01–QA17 local
gates passed on the working tree; I01 printed
`PERF07H_I01_PASS successes=40 hit_checks=360 token_checks=36 stale_errors=1 root_removed=true`.
Coverage: Lines 94.84% (default) and 94.60% (all features).

## Known limits

- `index/support::build_segment` does not currently apply
  `IndexLimits::segment_limits` to a fresh commit, so a first-generation public
  index uses the builder default `block_docs`; compacted generations honour the
  configured value. Library fixtures use the prescribed 128-row blocks directly.
- The real RustFS cold lifecycle is not executed here.
- Q07.D10 (aggregation/batch) and Q07.D11 (typed/geo siblings) are not separately
  asserted in the H body; the full workspace suites still exercise those routes.
- B02.6 covers digest/truncation corruption equivalence and the optional-refusal
  path, not every named dictionary/state/offset variant.
