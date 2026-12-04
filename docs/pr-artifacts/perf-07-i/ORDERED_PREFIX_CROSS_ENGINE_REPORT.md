# PERF-07-I — ordered-prefix warm cross-engine benchmark (PR #144)

## 1. Outcome and identities

**Native study status: `INCONCLUSIVE`. Report disposition: `ORDERED_PREFIX_CROSS_ENGINE_MEASURED_EXPLORATORY`.** This is one warm, contemporaneous Q/T/J acquisition of the PR #144 candidate that reuses query schema/analyzer resolution and bounds decoding and ranking of certified ordered posting tails. The native `INCONCLUSIVE` status comes from the predeclared A/A gate (§2), not from missing or malformed evidence: every control and treatment cell, all three serial windows and all six indexes were acquired.

- Candidate measured: `f3b831b887f92172b155ded8c192a0b69f630a71` (tree `52f8135a2209b7f085d09bd8b45103e79e14558f`). The quantity in the result itself is `context.source_revision` = `f3b831b887f92172b155ded8c192a0b69f630a71` and `context.build.source_revision` = `f3b831b887f92172b155ded8c192a0b69f630a71`; both equal the candidate.
- Executed (UTC): `2026-12-04T13:05:04Z`; configuration UUID `648e2a6d-dab9-4d2d-b78c-63794228abcc`; run UUID `8bf26311-b964-462f-be1f-3b32792bb649`; sequence `1`; native result [quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04-001.json](../../../benchmarks/studies/cross-engine/warm/results/quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04-001.json); configuration [quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04.json](../../../benchmarks/studies/cross-engine/warm/configurations/quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04.json).
- Previous measured source/run, retained unchanged as the historical reference: `65e941e44dcb41e6be0f3e62162fd8c927a7e92a` and run `8349244d-1302-4e13-9d54-d75b839ae92a` (configuration `821f3f96-f799-41a0-a989-ce77504b0fcd`), native result [quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json](../../../benchmarks/studies/cross-engine/warm/results/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json); its report is [PERF07I_CROSS_ENGINE_REPORT.md](PERF07I_CROSS_ENGINE_REPORT.md). The earlier and later sessions are independent, not a paired experiment.
- Build identity: three real adapters built from the merged sources with `cargo build --release --locked` (Q and T) and the checked-in Gradle 8.14.3 wrapper (`--no-daemon installDist`) on JDK 21 (J). `quervant_strategy_feature_enabled = false`; sort contract `doc_id:keyword:utf8-lex-asc:v1`; Tantivy `0.25.0`; Lucene 9.12.3. Preparation `cache_status = BUILT` with `verified_oracles = true` (prepared `2026-12-04T13:06:34Z`).
- Native `errors`: `[]`; no block excluded; the configuration was already committed on the PR branch and no `prepare` command was run.

## 2. Execution conditions, control outcome and receipt counts

**Operator-assumed host; host validation and readiness sampling disabled; controller and adapters unpinned.** The production `run_benchmark(...)` was called once with `check_host=False`, so `context.controller_cpu` and `context.adapter_cpu` are both `null`, `controls` contains no `readiness_*` key, and `context.host_readiness_mode` / `context.aa_control_mode` are both `advisory` / `advisory`. Passive metadata: `Linux` kernel `6.18.33.2-microsoft-standard-WSL2`, `x86_64`, `ext4`, WSL2 = `true`, `cargo 1.98.1 (797e8a9bc 2026-08-05)` / `rustc 1.98.1 (48a229cea 2026-09-01)` / `openjdk 21.0.13.1 2026-11-17`.

Native A/A gate: **`FAIL`** with `continued_after_failure = true`. Four of 16 control lanes returned a genuine statistical FAIL, all on the absent lane family: `10000/absent/k10/warm`, `10000/absent/k100/warm`, `100000/absent/k10/warm`, `100000/absent/k100/warm`. In every failed lane the point gain is inside ±15% while at least one 95% gain interval endpoint lies outside the inclusive band, so the lanes are native FAILs and were not re-run, filtered or re-thresholded (decision D07):

| Failed lane | AA2 gain % | 95% gain CI (%) |
| --- | --- | --- |
| 10000/absent/k10/warm | 0.0077 | [-15.8743, 9.0577] |
| 10000/absent/k100/warm | -2.1030 | [-24.1760, 2.4739] |
| 100000/absent/k10/warm | 5.7961 | [-0.2314, 18.7597] |
| 100000/absent/k100/warm | -1.5561 | [-18.7620, 7.8185] |

**Consequence:** all 32 T/Q and J/Q comparisons below are **exploratory**. Their native verdicts are shown, but they cannot support a non-exploratory performance conclusion because the control arm did not demonstrate the required reproducibility on this host in this session. The advisory policy let the already-scheduled acquisition finish; nothing was added, repeated or selectively published.

- Control receipts: 768 slots / 15,360 timed observations (16 lanes × 12 blocks × 2 arms × 2 slots), 16 AA2 comparisons (12 PASS, 4 FAIL).
- Treatment receipts: 1,152 slots / 23,040 timed observations, 48 arm/lane summaries (16 lanes × 3 arms), 32 paired comparisons (9 IMPROVED, 19 REGRESSED, 4 INCONCLUSIVE), `raw_blocks = retained_blocks = 12` and `excluded_blocks = []` in every lane.
- Throughput: three `MEASURED` serial windows on `10000/medium/k10/warm`. Index metrics: six preparation-stage rows (Q/T/J × 10K/100K). Every slot carries `oracle_ok = true`, five warmups and 20 positive integer nanosecond samples.
- Phase durations: host preflight 269.209 ms, preparation 90061.773 ms (build 82699.112 ms, corpora 84.971 ms, indexes 5762.827 ms, oracles 1298.448 ms), A/A 27373.728 ms, treatment 48363.236 ms, serial throughput 633.852 ms.

## 3. Measured tables

Units are stated in each heading; µs = microseconds, ms = milliseconds. The latency estimator is the native median paired block estimator (median of 20 per slot, two slot medians averaged per block, median of 12 blocks). Pooled p50/p95 rows are descriptive sample percentiles over the 480 timed values per arm and lane, not the paired estimator. The last table is an explicitly unpaired, descriptive comparison against the previous session.
Run 8bf26311-b964-462f-be1f-3b32792bb649 on f3b831b887f92172b155ded8c192a0b69f630a71; INCONCLUSIVE. Failed A/A lanes: 10000/absent/k10/warm, 10000/absent/k100/warm, 100000/absent/k10/warm, 100000/absent/k100/warm.
All 32 treatment comparisons are exploratory.
A/A: 768 slots / 15,360 samples. Treatment: 1,152 slots / 23,040 samples. Host assumed valid; CPU affinity unset.

### A/A control

| Lane | Gain % | 95% gain interval (%) | Verdict |
| --- | --- | --- | --- |
| 10000/absent/k10/warm | 0.0077 | [-15.8743, 9.0577] | FAIL |
| 10000/absent/k100/warm | -2.1030 | [-24.1760, 2.4739] | FAIL |
| 10000/rare/k10/warm | -0.1047 | [-1.0638, 5.0385] | PASS |
| 10000/rare/k100/warm | -0.9607 | [-1.7576, 0.1057] | PASS |
| 10000/medium/k10/warm | 0.0537 | [-2.3362, 2.3199] | PASS |
| 10000/medium/k100/warm | 0.1741 | [-1.0411, 2.9318] | PASS |
| 10000/common/k10/warm | 0.7834 | [-0.6638, 2.6156] | PASS |
| 10000/common/k100/warm | -1.4152 | [-2.4329, -0.0013] | PASS |
| 100000/absent/k10/warm | 5.7961 | [-0.2314, 18.7597] | FAIL |
| 100000/absent/k100/warm | -1.5561 | [-18.7620, 7.8185] | FAIL |
| 100000/rare/k10/warm | 0.6368 | [-2.7451, 7.5297] | PASS |
| 100000/rare/k100/warm | 0.5284 | [-1.0582, 1.2954] | PASS |
| 100000/medium/k10/warm | -0.7395 | [-1.7169, 0.2794] | PASS |
| 100000/medium/k100/warm | -0.5141 | [-0.7911, 0.2223] | PASS |
| 100000/common/k10/warm | -0.2870 | [-1.2042, 0.3383] | PASS |
| 100000/common/k100/warm | -0.5609 | [-0.9543, -0.2103] | PASS |

### Warm median block latency

| Lane | Quervant (µs) | Tantivy (µs) | Lucene (µs) |
| --- | --- | --- | --- |
| 10000/absent/k10/warm | 10.813 | 11.288 | 312.155 |
| 10000/absent/k100/warm | 11.925 | 13.425 | 236.803 |
| 10000/rare/k10/warm | 23.650 | 23.450 | 474.919 |
| 10000/rare/k100/warm | 23.675 | 23.963 | 385.318 |
| 10000/medium/k10/warm | 212.203 | 47.263 | 1048.991 |
| 10000/medium/k100/warm | 331.854 | 134.227 | 3802.711 |
| 10000/common/k10/warm | 172.302 | 82.826 | 431.982 |
| 10000/common/k100/warm | 298.366 | 165.702 | 2208.417 |
| 100000/absent/k10/warm | 11.312 | 25.013 | 306.655 |
| 100000/absent/k100/warm | 12.838 | 25.063 | 233.690 |
| 100000/rare/k10/warm | 23.538 | 37.138 | 513.557 |
| 100000/rare/k100/warm | 23.725 | 37.738 | 411.231 |
| 100000/medium/k10/warm | 380.793 | 196.990 | 1013.150 |
| 100000/medium/k100/warm | 523.733 | 327.204 | 3824.738 |
| 100000/common/k10/warm | 1386.508 | 585.882 | 456.031 |
| 100000/common/k100/warm | 1514.048 | 704.797 | 2255.695 |

### Descriptive distribution of pooled timed requests

| Lane | Arm | Timed samples | p50 (µs) | Nearest-rank p95 (µs) |
| --- | --- | --- | --- | --- |
| 10000/absent/k10/warm | Q | 480 | 10.100 | 36.100 |
| 10000/absent/k10/warm | T | 480 | 11.650 | 37.801 |
| 10000/absent/k10/warm | J | 480 | 306.805 | 572.907 |
| 10000/absent/k100/warm | Q | 480 | 14.000 | 34.100 |
| 10000/absent/k100/warm | T | 480 | 11.701 | 32.001 |
| 10000/absent/k100/warm | J | 480 | 230.304 | 609.608 |
| 10000/rare/k10/warm | Q | 480 | 23.800 | 43.101 |
| 10000/rare/k10/warm | T | 480 | 23.600 | 35.501 |
| 10000/rare/k10/warm | J | 480 | 476.956 | 906.812 |
| 10000/rare/k100/warm | Q | 480 | 23.700 | 38.000 |
| 10000/rare/k100/warm | T | 480 | 24.000 | 37.001 |
| 10000/rare/k100/warm | J | 480 | 391.555 | 671.909 |
| 10000/medium/k10/warm | Q | 480 | 213.404 | 286.603 |
| 10000/medium/k10/warm | T | 480 | 47.101 | 69.500 |
| 10000/medium/k10/warm | J | 480 | 1041.113 | 1584.621 |
| 10000/medium/k100/warm | Q | 480 | 331.505 | 430.306 |
| 10000/medium/k100/warm | T | 480 | 134.502 | 181.503 |
| 10000/medium/k100/warm | J | 480 | 3750.000 | 5114.865 |
| 10000/common/k10/warm | Q | 480 | 173.602 | 235.503 |
| 10000/common/k10/warm | T | 480 | 83.201 | 105.101 |
| 10000/common/k10/warm | J | 480 | 433.955 | 636.408 |
| 10000/common/k100/warm | Q | 480 | 297.604 | 383.005 |
| 10000/common/k100/warm | T | 480 | 166.202 | 232.603 |
| 10000/common/k100/warm | J | 480 | 2221.189 | 2743.237 |
| 100000/absent/k10/warm | Q | 480 | 10.400 | 47.900 |
| 100000/absent/k10/warm | T | 480 | 25.100 | 57.300 |
| 100000/absent/k10/warm | J | 480 | 308.204 | 540.507 |
| 100000/absent/k100/warm | Q | 480 | 14.500 | 42.401 |
| 100000/absent/k100/warm | T | 480 | 25.100 | 40.100 |
| 100000/absent/k100/warm | J | 480 | 236.903 | 712.312 |
| 100000/rare/k10/warm | Q | 480 | 23.500 | 44.101 |
| 100000/rare/k10/warm | T | 480 | 37.101 | 63.801 |
| 100000/rare/k10/warm | J | 480 | 508.057 | 934.312 |
| 100000/rare/k100/warm | Q | 480 | 23.700 | 44.001 |
| 100000/rare/k100/warm | T | 480 | 37.600 | 57.800 |
| 100000/rare/k100/warm | J | 480 | 409.356 | 691.014 |
| 100000/medium/k10/warm | Q | 480 | 378.656 | 451.106 |
| 100000/medium/k10/warm | T | 480 | 198.303 | 267.405 |
| 100000/medium/k10/warm | J | 480 | 1012.865 | 1636.923 |
| 100000/medium/k100/warm | Q | 480 | 522.807 | 593.107 |
| 100000/medium/k100/warm | T | 480 | 326.954 | 419.605 |
| 100000/medium/k100/warm | J | 480 | 3798.205 | 5494.573 |
| 100000/common/k10/warm | Q | 480 | 1385.920 | 1491.020 |
| 100000/common/k10/warm | T | 480 | 587.308 | 700.909 |
| 100000/common/k10/warm | J | 480 | 454.306 | 677.808 |
| 100000/common/k100/warm | Q | 480 | 1515.122 | 1646.122 |
| 100000/common/k100/warm | T | 480 | 705.910 | 828.011 |
| 100000/common/k100/warm | J | 480 | 2238.079 | 2691.936 |

### Paired competitor latency relative to Quervant

| Lane | Competitor | Ratio | 95% ratio interval | Gain % | 95% gain interval (%) | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| 10000/absent/k10/warm | T | 1.0855 | [0.9670, 1.2072] | -8.5469 | [-20.7157, 3.2966] | INCONCLUSIVE |
| 10000/absent/k10/warm | J | 28.3439 | [27.1330, 30.3680] | -2734.3865 | [-2936.8032, -2613.2967] | REGRESSED |
| 10000/absent/k100/warm | T | 1.0636 | [0.9526, 1.1748] | -6.3584 | [-17.4849, 4.7418] | INCONCLUSIVE |
| 10000/absent/k100/warm | J | 20.2620 | [16.3961, 22.2324] | -1926.2043 | [-2123.2378, -1539.6113] | REGRESSED |
| 10000/rare/k10/warm | T | 0.9990 | [0.8966, 1.0411] | 0.1014 | [-4.1074, 10.3427] | INCONCLUSIVE |
| 10000/rare/k10/warm | J | 20.0694 | [19.7327, 21.1241] | -1906.9416 | [-2012.4058, -1873.2696] | REGRESSED |
| 10000/rare/k100/warm | T | 1.0211 | [0.9916, 1.0323] | -2.1131 | [-3.2264, 0.8399] | INCONCLUSIVE |
| 10000/rare/k100/warm | J | 16.4158 | [15.9143, 17.0790] | -1541.5787 | [-1607.8993, -1491.4328] | REGRESSED |
| 10000/medium/k10/warm | T | 0.2245 | [0.2206, 0.2294] | 77.5526 | [77.0584, 77.9389] | IMPROVED |
| 10000/medium/k10/warm | J | 4.9908 | [4.7550, 5.0106] | -399.0759 | [-401.0628, -375.5020] | REGRESSED |
| 10000/medium/k100/warm | T | 0.4059 | [0.3898, 0.4127] | 59.4129 | [58.7327, 61.0174] | IMPROVED |
| 10000/medium/k100/warm | J | 11.3749 | [11.0231, 11.6372] | -1037.4911 | [-1063.7167, -1002.3106] | REGRESSED |
| 10000/common/k10/warm | T | 0.4813 | [0.4752, 0.4844] | 51.8653 | [51.5636, 52.4769] | IMPROVED |
| 10000/common/k10/warm | J | 2.5152 | [2.4488, 2.6152] | -151.5231 | [-161.5231, -144.8801] | REGRESSED |
| 10000/common/k100/warm | T | 0.5568 | [0.5463, 0.5635] | 44.3193 | [43.6485, 45.3690] | IMPROVED |
| 10000/common/k100/warm | J | 7.3703 | [7.2655, 7.6119] | -637.0346 | [-661.1923, -626.5546] | REGRESSED |
| 100000/absent/k10/warm | T | 2.1859 | [1.9049, 2.4439] | -118.5902 | [-144.3883, -90.4917] | REGRESSED |
| 100000/absent/k10/warm | J | 28.8476 | [24.4614, 29.9162] | -2784.7586 | [-2891.6231, -2346.1434] | REGRESSED |
| 100000/absent/k100/warm | T | 1.9663 | [1.7326, 2.0364] | -96.6302 | [-103.6434, -73.2624] | REGRESSED |
| 100000/absent/k100/warm | J | 18.8232 | [15.7069, 19.5683] | -1782.3186 | [-1856.8342, -1470.6921] | REGRESSED |
| 100000/rare/k10/warm | T | 1.6181 | [1.5506, 1.7429] | -61.8127 | [-74.2884, -55.0553] | REGRESSED |
| 100000/rare/k10/warm | J | 21.8322 | [21.4271, 22.8107] | -2083.2226 | [-2181.0723, -2042.7120] | REGRESSED |
| 100000/rare/k100/warm | T | 1.5907 | [1.5517, 1.6283] | -59.0723 | [-62.8330, -55.1705] | REGRESSED |
| 100000/rare/k100/warm | J | 17.1621 | [16.6397, 17.6750] | -1616.2052 | [-1667.5020, -1563.9728] | REGRESSED |
| 100000/medium/k10/warm | T | 0.5198 | [0.5086, 0.5291] | 48.0233 | [47.0894, 49.1423] | IMPROVED |
| 100000/medium/k10/warm | J | 2.6548 | [2.5908, 2.7324] | -165.4813 | [-173.2418, -159.0783] | REGRESSED |
| 100000/medium/k100/warm | T | 0.6280 | [0.6161, 0.6381] | 37.1976 | [36.1940, 38.3887] | IMPROVED |
| 100000/medium/k100/warm | J | 7.3642 | [7.1986, 7.4630] | -636.4203 | [-646.3018, -619.8604] | REGRESSED |
| 100000/common/k10/warm | T | 0.4218 | [0.4193, 0.4289] | 57.8158 | [57.1128, 58.0716] | IMPROVED |
| 100000/common/k10/warm | J | 0.3256 | [0.3178, 0.3460] | 67.4406 | [65.4047, 68.2244] | IMPROVED |
| 100000/common/k100/warm | T | 0.4649 | [0.4623, 0.4706] | 53.5117 | [52.9365, 53.7701] | IMPROVED |
| 100000/common/k100/warm | J | 1.4849 | [1.4709, 1.5060] | -48.4874 | [-50.5992, -47.0924] | REGRESSED |

### Steady serial throughput at 10K / medium / K10

| Arm | Requests | Wall ms | Ops/s |
| --- | --- | --- | --- |
| Q | 100 | 32.682 | 3059.748 |
| T | 100 | 12.757 | 7838.545 |
| J | 100 | 130.982 | 763.462 |

### Preparation-stage index measurements

| Documents | Arm | Index ms | Commit ms | Reopen ms | Bytes | Segments |
| --- | --- | --- | --- | --- | --- | --- |
| 10000 | Q | 20.278 | 113.601 | 20.117 | 1406726 | 1 |
| 10000 | T | 0.775 | 100.759 | 0.397 | 230642 | 4 |
| 10000 | J | 135.457 | 122.282 | 28.636 | 186052 | 1 |
| 100000 | Q | 200.023 | 1097.393 | 209.295 | 14312375 | 1 |
| 100000 | T | 1674.512 | 60.210 | 0.416 | 2433544 | 4 |
| 100000 | J | 408.959 | 271.343 | 26.406 | 1858642 | 1 |

### Quervant latency across two unpaired sessions (descriptive only)

| Lane | Previous Q (µs) | Current Q (µs) | Q change (%) | T change (%) | J change (%) |
| --- | --- | --- | --- | --- | --- |
| 10000/absent/k10/warm | 14.613 | 10.813 | -26.00 | +4.28 | +4.41 |
| 10000/absent/k100/warm | 14.200 | 11.925 | -16.02 | +22.46 | +0.29 |
| 10000/rare/k10/warm | 26.375 | 23.650 | -10.33 | +41.05 | +0.40 |
| 10000/rare/k100/warm | 26.050 | 23.675 | -9.12 | +26.62 | -3.27 |
| 10000/medium/k10/warm | 217.216 | 212.203 | -2.31 | +6.00 | -2.45 |
| 10000/medium/k100/warm | 337.692 | 331.854 | -1.73 | +10.80 | +0.47 |
| 10000/common/k10/warm | 768.936 | 172.302 | -77.59 | +4.31 | -2.19 |
| 10000/common/k100/warm | 838.840 | 298.366 | -64.43 | +12.44 | -0.48 |
| 100000/absent/k10/warm | 16.925 | 11.312 | -33.16 | -16.63 | -1.50 |
| 100000/absent/k100/warm | 16.413 | 12.838 | -21.78 | -18.73 | -4.85 |
| 100000/rare/k10/warm | 26.388 | 23.538 | -10.80 | -1.88 | -0.57 |
| 100000/rare/k100/warm | 26.338 | 23.725 | -9.92 | -2.20 | -0.50 |
| 100000/medium/k10/warm | 1730.952 | 380.793 | -78.00 | +8.44 | -4.06 |
| 100000/medium/k100/warm | 1765.990 | 523.733 | -70.34 | +3.89 | -0.77 |
| 100000/common/k10/warm | 6872.081 | 1386.508 | -79.82 | +5.11 | -1.35 |
| 100000/common/k100/warm | 6615.414 | 1514.048 | -77.11 | +2.90 | -1.97 |

Negative change means lower observed latency. This comparison supplies no paired interval or causal estimate of either optimization.

### Reading the threshold-eligible and contrast lanes

Six of the 16 lanes exceed 4,096 postings and are the only ones where the ordered-prefix route can be admitted (subject to its other preconditions): 10K common at K10/K100 and 100K medium and common at K10/K100. The serial throughput lane `10000/medium/k10` has only 1,250 hits and is **below** the threshold, so it measures schema-reuse and fixed costs, not prefix skipping.

Median block latency, eligible lanes, current session (µs):

- `10000/common/k10/warm`: Q 172.302, T 82.826, J 431.982; T/Q 0.4813 [0.4752, 0.4844] (IMPROVED); J/Q 2.5152 [2.4488, 2.6152] (REGRESSED).
- `10000/common/k100/warm`: Q 298.366, T 165.702, J 2208.417; T/Q 0.5568 [0.5463, 0.5635] (IMPROVED); J/Q 7.3703 [7.2655, 7.6119] (REGRESSED).
- `100000/medium/k10/warm`: Q 380.793, T 196.990, J 1013.150; T/Q 0.5198 [0.5086, 0.5291] (IMPROVED); J/Q 2.6548 [2.5908, 2.7324] (REGRESSED).
- `100000/medium/k100/warm`: Q 523.733, T 327.204, J 3824.738; T/Q 0.6280 [0.6161, 0.6381] (IMPROVED); J/Q 7.3642 [7.1986, 7.4630] (REGRESSED).
- `100000/common/k10/warm`: Q 1386.508, T 585.882, J 456.031; T/Q 0.4218 [0.4193, 0.4289] (IMPROVED); J/Q 0.3256 [0.3178, 0.3460] (IMPROVED).
- `100000/common/k100/warm`: Q 1514.048, T 704.797, J 2255.695; T/Q 0.4649 [0.4623, 0.4706] (IMPROVED); J/Q 1.4849 [1.4709, 1.5060] (REGRESSED).

Absent and rare lanes, both sizes (µs), are dominated by fixed per-query cost; the four absent lanes are exactly the lanes whose A/A control failed:

- `10000/absent/k10/warm`: Q 10.813, T 11.288, J 312.155; T/Q 1.0855 (INCONCLUSIVE); J/Q 28.3439 (REGRESSED).
- `10000/absent/k100/warm`: Q 11.925, T 13.425, J 236.803; T/Q 1.0636 (INCONCLUSIVE); J/Q 20.2620 (REGRESSED).
- `10000/rare/k10/warm`: Q 23.650, T 23.450, J 474.919; T/Q 0.9990 (INCONCLUSIVE); J/Q 20.0694 (REGRESSED).
- `10000/rare/k100/warm`: Q 23.675, T 23.963, J 385.318; T/Q 1.0211 (INCONCLUSIVE); J/Q 16.4158 (REGRESSED).
- `100000/absent/k10/warm`: Q 11.312, T 25.013, J 306.655; T/Q 2.1859 (REGRESSED); J/Q 28.8476 (REGRESSED).
- `100000/absent/k100/warm`: Q 12.838, T 25.063, J 233.690; T/Q 1.9663 (REGRESSED); J/Q 18.8232 (REGRESSED).
- `100000/rare/k10/warm`: Q 23.538, T 37.138, J 513.557; T/Q 1.6181 (REGRESSED); J/Q 21.8322 (REGRESSED).
- `100000/rare/k100/warm`: Q 23.725, T 37.738, J 411.231; T/Q 1.5907 (REGRESSED); J/Q 17.1621 (REGRESSED).

The serial window is its own timed measurement, not derived from the block schedule: Q 3059.748 ops/s, T 7838.545 ops/s and J 763.462 ops/s over 100 requests each. Index build, commit, reopen, byte size and segment count are kept separate from warm query latency in the preparation-stage table; in this session Tantivy's 100K index has 4 segments (the previous session recorded 7) while Q and J have 1, and Tantivy's index is 2,433,544 bytes (previously 2,228,571). That difference is recorded as observed; no mechanism is attributed to it.

## 4. Historical movement is unpaired and descriptive

The earlier session (`65e941e`, run `8349244d`) and this session (`f3b831b`, run `8bf26311-b964-462f-be1f-3b32792bb649`) are **independent sessions**, so the Q differences below are descriptive percentages only. They carry no paired interval and no causal estimate of schema reuse or of ordered-prefix skipping, individually or in combination.

- On the six threshold-eligible lanes, Q median latency changed by between -79.82% and -64.43% relative to the earlier session, e.g. `10000/common/k10` 768.936→172.302 µs and `100000/common/k10` 6872.081→1386.508 µs; all six rows are in the last table.
- On the two 10K medium lanes, which do not meet the 4,096-posting threshold, Q changed -2.31% and -1.73%, consistent with a small fixed-cost change rather than suffix skipping.
- On absent/rare lanes Q moved by between -33.16% and -9.12%; these are the smallest measurements in the study and the four absent lanes are where the control itself failed, so they carry the least interpretive weight.
- Engine context for the same span: Tantivy medians moved by roughly +3% to +12% at 10K and −19% to +8% at 100K, and Lucene by roughly −5% to +4% across lanes. The engines' relative within-run ordering in this session is still given only by the native T/Q and J/Q verdicts in the tables above.

## 5. Limits and completion

- Disposition: `ORDERED_PREFIX_CROSS_ENGINE_MEASURED_EXPLORATORY` — complete acquisition cells with four genuine A/A statistical FAILs, native advisory continuation and native `INCONCLUSIVE`; all 32 treatment comparisons are exploratory.
- Scope record: unit tests, integration tests, QA, coverage, lint, adapter self-tests, host qualification, load sampling, profiling, RustFS, CI polling and a separate Q-old/Q-new campaign were excluded from this owner-scoped benchmark assignment and were not run; their absence is not a PASS for any of them.
- This study measures one warm workload on one assumed-valid, unpinned host in one session. It does not establish production speedup, roadmap completion, CI status, per-stage causality, cold or Quervant-versus-C4 behavior, distributed/vector capabilities, or a universal engine ranking, and it cannot be used as a historical regression gate.
- The durable sources of every number are the untouched native JSON files linked in §1 (this run and the previous run) and the committed configuration. Console logs, the native renderer output and the appendix tables remain outside Git under the task work directory.
