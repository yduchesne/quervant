# PERF-07-I — warm cross-engine benchmark: Quervant, Tantivy and Lucene

## 1. Outcome and execution conditions

**Native study status: `COMPLETE`. Report disposition: `PERF07_I_CROSS_ENGINE_MEASURED`.** This is the merged-main warm cross-engine acquisition assigned to PERF-07-I: one contemporaneous warm measurement of the Quervant default query path against Tantivy 0.25.0 and Lucene 9.12.3 on the same corpus, exact answer oracle, ordering contract, query shape and schedule.

- Measured base: `65e941e44dcb41e6be0f3e62162fd8c927a7e92a` (merged `origin/main`, the post-PERF-07-H merge commit). The measurement ran in a detached worktree at exactly that commit with a clean source tree; `context.build.source_revision` and `context.source_revision` both equal `BASE_I`.
- Tree measured: the frozen detached worktree `perf07i-run.uDFrOikA/source` at `65e941e44dcb41e6be0f3e62162fd8c927a7e92a`; artifacts (configuration, native result, this report) are delivered on the local results branch created from that commit.
- Executed (UTC): `2026-12-04T06:25:39Z`; native result published `192.153` s after launch. Configuration UUID `821f3f96-f799-41a0-a989-ce77504b0fcd`; run UUID `8349244d-1302-4e13-9d54-d75b839ae92a`; sequence `1`; result file [quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json](../../../benchmarks/studies/cross-engine/warm/results/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json); configuration [quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04.json](../../../benchmarks/studies/cross-engine/warm/configurations/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04.json).
- Build identity: three real adapters compiled before any timing — Quervant and Tantivy with `cargo build --release --locked` from the checked-in PR15D manifests, Lucene with the checked-in Gradle 8.14.3 wrapper (`installDist`) on JDK 21. `quervant_strategy_feature_enabled = false`; sort contract `doc_id:keyword:utf8-lex-asc:v1`; Tantivy `0.25.0`; Lucene 9.12.3. Preparation provenance `cache_status = BUILT`, `verified_oracles = true`.
- Data collected: 16 warm lanes, `768` A/A control slots / `15,360` timed observations, `1152` treatment slots / `23,040` timed observations, three serial throughput windows and six prepared indexes. Native `errors`: `[]`.
- Host mode: **the operator assumed a valid host.** The real runtime was called once with `check_host=False`, so host acceptance and readiness sampling were skipped and controller/adapter affinity was left unset (`context.controller_cpu` and `context.adapter_cpu` are both `null`; `controls` has no `readiness_*` key). The run was **unpinned**. Passive host metadata was still recorded: `Linux` kernel `6.18.33.2-microsoft-standard-WSL2`, `x86_64`, `ext4` filesystem, WSL2 = `true`, toolchains `cargo 1.98.1 (797e8a9bc 2026-08-05)` / `rustc 1.98.1 (48a229cea 2026-09-01)` / `openjdk 21.0.13.1 2026-11-17`.
- Workload contract: `pr15d-exact-keyword-v1` exact term, exact total, keyword `doc_id:keyword:utf8-lex-asc:v1` ascending order, first page, IDs projected; 10,000 and 100,000 documents × absent/rare/medium/common × K=10/100; schedule seed 20261122, 12 blocks, two native slots per arm per block, five warmups and 20 timed samples per slot, all blocks retained, zero exclusions.
- **Failed A/A lanes: none** (16/16 control comparisons PASS; native gate `PASS`, `continued_after_failure = false`). Even under the predeclared advisory policy no control failure occurred, so all 32 treatment comparisons carry their native verdicts rather than an exploratory downgrade.
- Outside this owner-scoped assignment and **not run**: unit suites, integration suites, QA gates, coverage, lint, adapter self-test, RustFS sessions, hosted CI, host qualification and load sampling. Their absence is not a PASS claim for any of them.

The native `report` renderer was executed offline on the saved JSON (`benchmarks/quervant_bench report --result`); its tables matched the values below. No exception-matrix row was triggered: no build, protocol, oracle or receipt failure occurred, and no attempt other than `attempt-1` exists.

## 2. Control — A/A on the same Q binary and index

Both control arms run the identical Quervant binary and index, named `AA` and `AA2`. For each lane the table gives the AA2 gain (paired, median block ratio), its 95% gain interval and the native PASS/FAIL verdict. The aggregate gate is `PASS` with failed lanes `[]` and continuation flag `False`. Control slots: `768` (16 lanes × 12 blocks × 2 arms × 2 slots); timed control observations: `15,360`. Verdict counts: 16 PASS.

### A/A control

| Lane | AA2 gain % | 95% gain CI (%) | Verdict |
| --- | --- | --- | --- |
| 10000/absent/k10/warm | -1.5116 | [-8.2920, 1.2728] | PASS |
| 10000/absent/k100/warm | 1.1139 | [-2.2873, 4.4323] | PASS |
| 10000/rare/k10/warm | 0.1449 | [-1.3744, 0.9045] | PASS |
| 10000/rare/k100/warm | 0.3837 | [-0.8218, 1.1521] | PASS |
| 10000/medium/k10/warm | -0.6779 | [-3.4245, 1.2726] | PASS |
| 10000/medium/k100/warm | -0.9361 | [-2.8404, 1.6311] | PASS |
| 10000/common/k10/warm | -0.9668 | [-3.9112, 0.1667] | PASS |
| 10000/common/k100/warm | -0.6644 | [-1.2921, 1.6260] | PASS |
| 100000/absent/k10/warm | 0.5021 | [-3.9279, 7.4996] | PASS |
| 100000/absent/k100/warm | 2.6688 | [-0.3745, 7.2749] | PASS |
| 100000/rare/k10/warm | 0.2785 | [-8.3609, 4.4275] | PASS |
| 100000/rare/k100/warm | -0.1420 | [-0.4252, 1.3591] | PASS |
| 100000/medium/k10/warm | -0.7779 | [-2.3363, 0.1230] | PASS |
| 100000/medium/k100/warm | 0.9431 | [-1.5551, 1.6688] | PASS |
| 100000/common/k10/warm | -0.5074 | [-1.5494, 1.1843] | PASS |
| 100000/common/k100/warm | -0.2194 | [-1.0694, 2.7618] | PASS |

## 3. Warm latency

The latency metric is **median block latency (µs)**: the estimator takes the median of the 20 timed samples in each slot, the arithmetic mean of the two slot medians per block, and the median of the 12 block values. Values are native `arm_absolute[arm].median_block_value` ns divided by 1,000. Treatment slots: `1152` (16 lanes × 12 blocks × 3 arms × 2 slots); timed treatment observations: `23,040`.

### Warm median block latency

| Lane | Q (µs) | T (µs) | J (µs) |
| --- | --- | --- | --- |
| 10000/absent/k10/warm | 14.613 | 10.825 | 298.967 |
| 10000/absent/k100/warm | 14.200 | 10.963 | 236.116 |
| 10000/rare/k10/warm | 26.375 | 16.625 | 473.045 |
| 10000/rare/k100/warm | 26.050 | 18.925 | 398.356 |
| 10000/medium/k10/warm | 217.216 | 44.588 | 1075.316 |
| 10000/medium/k100/warm | 337.692 | 121.139 | 3784.755 |
| 10000/common/k10/warm | 768.936 | 79.401 | 441.644 |
| 10000/common/k100/warm | 838.840 | 147.365 | 2218.983 |
| 100000/absent/k10/warm | 16.925 | 30.000 | 311.317 |
| 100000/absent/k100/warm | 16.413 | 30.838 | 245.591 |
| 100000/rare/k10/warm | 26.388 | 37.850 | 516.483 |
| 100000/rare/k100/warm | 26.338 | 38.588 | 413.306 |
| 100000/medium/k10/warm | 1730.952 | 181.665 | 1056.016 |
| 100000/medium/k100/warm | 1765.990 | 314.955 | 3854.346 |
| 100000/common/k10/warm | 6872.081 | 557.383 | 462.294 |
| 100000/common/k100/warm | 6615.414 | 684.936 | 2301.047 |

Distribution detail below pools the 480 timed values per arm and lane (16 lanes × 12 blocks × 2 slots × 20 samples). p50 is the arithmetic mean of sorted ranks 240 and 241; p95 is sorted rank 456 (nearest rank, ranks start at 1). These are **descriptive sample percentiles**, not the paired block estimator and not a confidence interval.

### Timed sample distribution

| Lane | Arm | Samples | p50 (µs) | p95 (µs) |
| --- | --- | --- | --- | --- |
| 10000/absent/k10/warm | Q | 480 | 12.650 | 49.701 |
| 10000/absent/k10/warm | T | 480 | 10.900 | 35.601 |
| 10000/absent/k10/warm | J | 480 | 299.905 | 569.908 |
| 10000/absent/k100/warm | Q | 480 | 16.400 | 36.900 |
| 10000/absent/k100/warm | T | 480 | 11.000 | 18.400 |
| 10000/absent/k100/warm | J | 480 | 237.404 | 595.109 |
| 10000/rare/k10/warm | Q | 480 | 26.300 | 45.001 |
| 10000/rare/k10/warm | T | 480 | 18.500 | 38.701 |
| 10000/rare/k10/warm | J | 480 | 473.507 | 944.813 |
| 10000/rare/k100/warm | Q | 480 | 26.050 | 46.101 |
| 10000/rare/k100/warm | T | 480 | 19.100 | 20.801 |
| 10000/rare/k100/warm | J | 480 | 399.755 | 715.010 |
| 10000/medium/k10/warm | Q | 480 | 217.353 | 311.505 |
| 10000/medium/k10/warm | T | 480 | 44.401 | 77.701 |
| 10000/medium/k10/warm | J | 480 | 1073.066 | 1596.023 |
| 10000/medium/k100/warm | Q | 480 | 336.905 | 432.208 |
| 10000/medium/k100/warm | T | 480 | 121.302 | 171.902 |
| 10000/medium/k100/warm | J | 480 | 3777.606 | 5407.879 |
| 10000/common/k10/warm | Q | 480 | 772.862 | 892.016 |
| 10000/common/k10/warm | T | 480 | 79.301 | 117.301 |
| 10000/common/k10/warm | J | 480 | 445.007 | 729.810 |
| 10000/common/k100/warm | Q | 480 | 835.813 | 960.514 |
| 10000/common/k100/warm | T | 480 | 147.202 | 223.404 |
| 10000/common/k100/warm | J | 480 | 2228.633 | 2799.138 |
| 100000/absent/k10/warm | Q | 480 | 16.800 | 50.701 |
| 100000/absent/k10/warm | T | 480 | 30.301 | 58.501 |
| 100000/absent/k10/warm | J | 480 | 311.955 | 536.208 |
| 100000/absent/k100/warm | Q | 480 | 16.600 | 36.601 |
| 100000/absent/k100/warm | T | 480 | 31.100 | 54.801 |
| 100000/absent/k100/warm | J | 480 | 243.203 | 678.910 |
| 100000/rare/k10/warm | Q | 480 | 26.500 | 53.900 |
| 100000/rare/k10/warm | T | 480 | 38.001 | 74.401 |
| 100000/rare/k10/warm | J | 480 | 516.358 | 880.814 |
| 100000/rare/k100/warm | Q | 480 | 26.301 | 42.401 |
| 100000/rare/k100/warm | T | 480 | 38.501 | 63.802 |
| 100000/rare/k100/warm | J | 480 | 413.306 | 702.511 |
| 100000/medium/k10/warm | Q | 480 | 1740.375 | 2025.328 |
| 100000/medium/k10/warm | T | 480 | 182.702 | 264.404 |
| 100000/medium/k10/warm | J | 480 | 1033.466 | 1595.023 |
| 100000/medium/k100/warm | Q | 480 | 1779.275 | 2070.730 |
| 100000/medium/k100/warm | T | 480 | 312.604 | 428.706 |
| 100000/medium/k100/warm | J | 480 | 3831.856 | 5701.986 |
| 100000/common/k10/warm | Q | 480 | 6856.550 | 7822.514 |
| 100000/common/k10/warm | T | 480 | 560.508 | 689.309 |
| 100000/common/k10/warm | J | 480 | 469.807 | 723.311 |
| 100000/common/k100/warm | Q | 480 | 6617.362 | 7406.408 |
| 100000/common/k100/warm | T | 480 | 682.160 | 794.015 |
| 100000/common/k100/warm | J | 480 | 2300.182 | 2731.240 |

## 4. Paired treatment comparisons

Every row is copied from `analysis.lanes[id].comparisons[T|J]` with Q as baseline. Lower latency is better, so a competitor/Q ratio **above 1** favors Quervant and **below 1** favors that competitor; positive native gain and `IMPROVED` refer to the competitor. Paired effects are never reconstructed from the rounded absolute medians in §3. Native verdict counts over the 32 comparisons: 16 IMPROVED, 16 REGRESSED, 0 INCONCLUSIVE.

**Headline absent/rare outcomes.** At 10,000 documents Tantivy is faster on all four absent/rare lanes (T/Q 0.6282–0.7528, i.e. 25–37% lower latency for Tantivy); at 100,000 documents that relation inverts, with Quervant faster on the same four lanes (T/Q 1.4413–1.9513, i.e. 30.6–48.8% lower latency for Quervant). Lucene is slower on all eight absent/rare lanes at both sizes (J/Q 15.2423–21.7452 at 10,000 and 15.4052–19.6244 at 100,000). These are descriptive outcomes of this unpinned session at the measured workload; they are not historical regression tests.

**Headline populated-term outcomes.** On medium/common lanes Tantivy is faster in all eight cells at both sizes (T/Q 0.0816–0.3569). Lucene is mixed there (J/Q 0.0671–11.3274). The unfavorable Quervant results on populated terms — worst on `100000/common` where Q takes ~6.6–6.9 ms against ~0.56–0.68 ms for Tantivy and ~0.47–2.30 ms for Lucene — are reported as recorded, with no optimization, outlier removal or repetition applied.

### Paired competitor latency relative to Q

| Lane | Competitor | Ratio | 95% ratio CI | Gain % | 95% gain CI (%) | Native verdict |
| --- | --- | --- | --- | --- | --- | --- |
| 10000/absent/k10/warm | T | 0.7528 | [0.7064, 0.9515] | 24.7222 | [4.8541, 29.3616] | IMPROVED |
| 10000/absent/k10/warm | J | 21.7452 | [19.6916, 23.3436] | -2074.5229 | [-2234.3577, -1869.1586] | REGRESSED |
| 10000/absent/k100/warm | T | 0.7510 | [0.6793, 0.9790] | 24.8992 | [2.1045, 32.0706] | IMPROVED |
| 10000/absent/k100/warm | J | 16.1729 | [15.1119, 18.2372] | -1517.2917 | [-1723.7217, -1411.1922] | REGRESSED |
| 10000/rare/k10/warm | T | 0.6282 | [0.5872, 0.7185] | 37.1769 | [28.1490, 41.2776] | IMPROVED |
| 10000/rare/k10/warm | J | 18.0759 | [17.8501, 18.3067] | -1707.5930 | [-1730.6658, -1685.0106] | REGRESSED |
| 10000/rare/k100/warm | T | 0.7266 | [0.6869, 0.7414] | 27.3373 | [25.8562, 31.3063] | IMPROVED |
| 10000/rare/k100/warm | J | 15.2423 | [14.6648, 15.6856] | -1424.2255 | [-1468.5564, -1366.4804] | REGRESSED |
| 10000/medium/k10/warm | T | 0.2055 | [0.2001, 0.2088] | 79.4508 | [79.1222, 79.9898] | IMPROVED |
| 10000/medium/k10/warm | J | 4.8625 | [4.7813, 5.0840] | -386.2512 | [-408.4028, -378.1343] | REGRESSED |
| 10000/medium/k100/warm | T | 0.3569 | [0.3442, 0.3653] | 64.3096 | [63.4738, 65.5767] | IMPROVED |
| 10000/medium/k100/warm | J | 11.3274 | [10.6199, 11.7401] | -1032.7374 | [-1074.0072, -961.9916] | REGRESSED |
| 10000/common/k10/warm | T | 0.1036 | [0.1006, 0.1060] | 89.6444 | [89.4039, 89.9441] | IMPROVED |
| 10000/common/k10/warm | J | 0.5713 | [0.5502, 0.6567] | 42.8719 | [34.3302, 44.9817] | IMPROVED |
| 10000/common/k100/warm | T | 0.1742 | [0.1719, 0.1787] | 82.5767 | [82.1324, 82.8079] | IMPROVED |
| 10000/common/k100/warm | J | 2.6729 | [2.6009, 2.7310] | -167.2896 | [-173.0973, -160.0912] | REGRESSED |
| 100000/absent/k10/warm | T | 1.8042 | [1.7090, 1.9824] | -80.4235 | [-98.2393, -70.9022] | REGRESSED |
| 100000/absent/k10/warm | J | 18.6796 | [17.8227, 20.0107] | -1767.9561 | [-1901.0664, -1682.2672] | REGRESSED |
| 100000/absent/k100/warm | T | 1.9513 | [1.8463, 2.1065] | -95.1293 | [-110.6540, -84.6273] | REGRESSED |
| 100000/absent/k100/warm | J | 15.4052 | [14.6100, 16.0868] | -1440.5231 | [-1508.6820, -1361.0030] | REGRESSED |
| 100000/rare/k10/warm | T | 1.4413 | [1.4038, 1.5022] | -44.1321 | [-50.2238, -40.3779] | REGRESSED |
| 100000/rare/k10/warm | J | 19.6244 | [19.2277, 20.0861] | -1862.4436 | [-1908.6060, -1822.7749] | REGRESSED |
| 100000/rare/k100/warm | T | 1.4629 | [1.4369, 1.5018] | -46.2877 | [-50.1822, -43.6871] | REGRESSED |
| 100000/rare/k100/warm | J | 15.7333 | [15.0788, 16.2258] | -1473.3251 | [-1522.5831, -1407.8787] | REGRESSED |
| 100000/medium/k10/warm | T | 0.1044 | [0.1025, 0.1069] | 89.5626 | [89.3084, 89.7451] | IMPROVED |
| 100000/medium/k10/warm | J | 0.6077 | [0.5762, 0.6176] | 39.2291 | [38.2375, 42.3799] | IMPROVED |
| 100000/medium/k100/warm | T | 0.1764 | [0.1745, 0.1787] | 82.3634 | [82.1280, 82.5539] | IMPROVED |
| 100000/medium/k100/warm | J | 2.1534 | [2.1184, 2.2120] | -115.3374 | [-121.1994, -111.8441] | REGRESSED |
| 100000/common/k10/warm | T | 0.0816 | [0.0799, 0.0824] | 91.8361 | [91.7555, 92.0099] | IMPROVED |
| 100000/common/k10/warm | J | 0.0671 | [0.0654, 0.0704] | 93.2852 | [92.9553, 93.4592] | IMPROVED |
| 100000/common/k100/warm | T | 0.1023 | [0.1013, 0.1036] | 89.7708 | [89.6388, 89.8675] | IMPROVED |
| 100000/common/k100/warm | J | 0.3455 | [0.3405, 0.3490] | 65.4497 | [65.1040, 65.9481] | IMPROVED |

## 5. Serial throughput and preparation-stage indexing

Only lane `10000/medium/k10/warm` was measured, one session and one 100-request timed serial window per engine after five warmups. Wall time includes JSONL transport and excludes process startup. This is a **single serial window**, distinct from concurrent throughput; no confidence interval applies and none is reported.

### Steady serial throughput

| Lane | Arm | Requests | Wall ms | Ops/s |
| --- | --- | --- | --- | --- |
| 10000/medium/k10/warm | Q | 100 | 33.210 | 3011.161 |
| 10000/medium/k10/warm | T | 100 | 12.499 | 8000.653 |
| 10000/medium/k10/warm | J | 100 | 143.435 | 697.181 |

Indexing is preparation-stage provenance (native `index_metrics_provenance` = "preparation stage (not the current query window)"), collected while the six real indexes were built and reopened before any scheduled timing. It is not part of the query-latency window. Six indexes, one per engine and size (prepared 2026-12-04T06:27:07Z).

### Preparation-stage index metrics

| Documents | Arm | Index ms | Commit ms | Reopen ms | Bytes | Segments |
| --- | --- | --- | --- | --- | --- | --- |
| 10000 | Q | 20.365 | 364.964 | 19.680 | 1406726 | 1 |
| 10000 | T | 0.801 | 2164.668 | 0.936 | 225243 | 4 |
| 10000 | J | 135.513 | 117.814 | 30.888 | 186052 | 1 |
| 100000 | Q | 205.623 | 1322.888 | 206.615 | 14312375 | 1 |
| 100000 | T | 1368.411 | 1613.153 | 0.878 | 2228571 | 7 |
| 100000 | J | 467.041 | 438.090 | 25.361 | 1858642 | 1 |

## 6. Limits and completion

- Receipt map: configuration UUID/name/file and embedded configuration match the saved configuration ([config](../../../benchmarks/studies/cross-engine/warm/configurations/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04.json)); result status `COMPLETE`; no errors. Control coverage `768` slots / `15,360` observations with 16 AA2 comparisons; treatment coverage `1152` slots / `23,040` observations with 16 lanes × (`raw_blocks = retained_blocks = 12`, `excluded_blocks = []`), three arm summaries and two comparisons per lane; three `MEASURED` throughput windows; six `index_metrics` rows. Every slot carries `oracle_ok = true`, five warmups and 20 positive integer nanosecond samples, and each block occupies positions 1–4 (control) or 1–6 (treatment) with each arm twice.
- Phase durations: host preflight 98.796 ms, preparation 87534.314 ms (build 75058.504 ms, corpora 82.591 ms, indexes 10811.737 ms, oracles 1316.141 ms), A/A 44485.356 ms, treatment 57106.977 ms, serial throughput 641.879 ms.
- Disposition: **`PERF07_I_CROSS_ENGINE_MEASURED`** — native `COMPLETE`, all 16 A/A comparisons PASS, 32 valid treatment comparisons, full receipt map. Individual regressions (16 of 32 native comparisons) are reported as recorded; a measured study does not require a winner.
- Limits on interpretation: the host was assumed valid and the run was **unpinned**, so this result cannot establish pinned historical parity, cannot be compared to pinned baselines as a like-for-like series, and cannot support claims about the unmeasured Quervant-versus-C4 cold experiment, internal PERF-07-A–H stage activation or per-stage causality. It says nothing about concurrent/multi-client throughput (only one serial window), distributed behavior, vector or hybrid retrieval, or universal engine ranking. A single session cannot establish flakiness, and no runner-internal failure occurred that could be used to rank engines.
- Scope note: the wider PERF-07-I roadmap marker is left as it stands; this report covers only the cross-engine experiment. Cold, Quervant-versus-C4, profiling and low-hit regression campaigns remain separate owner-scoped work.
- Preserved evidence outside the repository: native console and table renderings under `/home/yduchesne/Dev/Github/yduchesne/perf07i-run.uDFrOikA/attempt-1` (`console.log`, `exit-codes`, `native-report.md`, `tables.md`, `started`, `result.path`) and the build/corpus/index scratch tree under `attempt-1/bm10`. Temporary worktrees, corpora and build products are not tracked. The configuration and native result JSON are immutable after native publication and are committed unchanged.
