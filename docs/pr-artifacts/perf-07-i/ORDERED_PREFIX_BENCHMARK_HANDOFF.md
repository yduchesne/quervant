# PR #144 handoff — benchmark Quervant schema reuse and ordered-prefix search

## 1. Assignment and completion

Run **one new, warm, cross-engine study** on the optimization commit below. Build the real production adapters, build their indexes and measure Quervant, Tantivy and Lucene. Preserve the native result, write the tables, and publish the result and report to the **existing PR #144**. The previous study remains the historical reference.

The project owner accepts the host and delegates **only the benchmark**. Skip unit tests, integration tests, QA, coverage, lint, adapter self-tests, host validation, load sampling, profiling, RustFS, CI polling and a separate Q-old/Q-new campaign. The BM-10 runner's checks of the actual benchmark answers and the saved result are part of measuring the workload. Use the existing dependencies, data formats, code, adapters and configuration. There is no implementation or repair assignment for the coding agent.

**Continue without routine approval.** Assume an unlimited work budget and no agent-imposed time limit. Successful checkpoints automatically advance to the next step. A quiet build, a slow acquisition, an expired shell watcher, a negative result or a valid A/A statistical failure is not a stop condition. Reattach to the same process. Retain native subprocess timeouts. The exception matrix is exhaustive for autonomous decisions. For an uncovered case, preserve the evidence and stop the affected work.

## 2. Frozen identities

| Item | Fixed value |
|---|---|
| Repository / PR branch | `yduchesne/quervant` · PR #144 · `perf-07-i-results-821f3f96-f799-41a0-a989-ce77504b0fcd` |
| Candidate to compile and measure | `f3b831b887f92172b155ded8c192a0b69f630a71` · tree `52f8135a2209b7f085d09bd8b45103e79e14558f` |
| New configuration | `benchmarks/studies/cross-engine/warm/configurations/quervant-perf07i-ordered-prefix-tantivy-lucene-warm-2026-12-04.json` |
| New configuration identity | UUID `648e2a6d-dab9-4d2d-b78c-63794228abcc` · Git blob `52ef1cc73dc24f169b7386d09b504d6976be1488` |
| Previous measured source | `65e941e44dcb41e6be0f3e62162fd8c927a7e92a` |
| Previous results commit / run | `2b549465d9a3e7fe17a5826d1928772844078e0c` · run `8349244d-1302-4e13-9d54-d75b839ae92a` · config `821f3f96-f799-41a0-a989-ce77504b0fcd` |
| Previous native result | `benchmarks/studies/cross-engine/warm/results/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json` |
| New human-readable report | `docs/pr-artifacts/perf-07-i/ORDERED_PREFIX_CROSS_ENGINE_REPORT.md` |
| This handoff in the PR | `docs/pr-artifacts/perf-07-i/ORDERED_PREFIX_BENCHMARK_HANDOFF.md` |

The new configuration is **already committed**. Only its name, description, creation time and UUID differ from the previous study configuration. The immutable source to measure includes **both** optimizations and the new config. A later documentation/results commit may be the PR tip. Fetch the PR branch and use the pinned commit in the measured worktree. Do not use `main`, create a config with `prepare`, or retime the old result UUID.

## 3. What the benchmark exercises

- **Schema reuse.** Quervant resolves schema/analyzer information once for cursor validation and query compilation. Lexical clauses borrow the existing codec and bindings. The change can affect short queries even when the ordered-prefix route declines.
- **Ordered prefix.** A first-page ascending single-keyword sort can stop decoding and ranking an already-validated posting suffix. Admission requires a single all-live segment, a completed cursor proof for unit frequencies, at least 4,096 postings, unique byte-ordered logical keys and verified Single sort ordinals matching physical document order. The evaluator finishes the current 128-row block, retains K+1 candidates including lookahead, and preserves the logical charges, cancellation and error order for the full list. Other requests use their existing path.
- The release adapters use the public default scoring contract. Do not change signs, demand, sort, feature flags, source, index construction or a fraction of the workload to make a path appear faster. The production benchmark does not emit internal route counts. The submitted regression demonstrates the mechanism on its fixture; timed lanes alone cannot prove path activation.

| Corpus | Absent hits | Rare hits | Medium hits | Common hits | Lanes above 4,096 hits |
|---|---:|---:|---:|---:|---|
| 10,000 | 0 | 1 | 1,250 | 4,999 | Common K10 and K100 |
| 100,000 | 0 | 1 | 12,500 | 49,999 | Medium and common, both K values |

Six of 16 lanes meet the **frequency-count threshold**. The other ten are useful comparisons for small fixed costs and possible regressions. The single throughput lane, 10K/medium/K10, is below the threshold. Interpret it accordingly.

## 4. Workload and decision rules fixed before timing

| Dimension | Specification |
|---|---|
| Arms | Q = current production Quervant with its default by-top-K policy; T = Tantivy 0.25.0; J = Lucene 9.12.3. The within-run baseline is Q. |
| Contract | `pr15d-exact-keyword-v1`; exact total hits and projected `doc_id` strings in ascending UTF-8 lexical order. First page. No explicit NoScores or experimental strategy. |
| Lanes | 2 corpus sizes × 4 term classes × K in {10,100}; warm only. Absent returns none; rare returns `d00000000`; medium returns indices 0,8,16,…; common returns indices 2,4,6,…, truncated to K. |
| A/A | Same Q against itself (AA and AA2). Native advisory mode is prospective. PASS requires the point gain and both gain CI endpoints inside ±15%. One genuine statistical FAIL makes the whole treatment exploratory. Do not rerun to get green. |
| Acquisition | Seed 20261122, 12 position-balanced blocks, 2 slots per arm per block, 5 warmups and 20 timed samples per slot. All blocks retained. |
| Statistics | Median paired block ratio, 10,000 whole-block bootstrap resamples and nominal 95% intervals. Lower latency is better. With Q as baseline, competitor/Q <1 favors the competitor; positive gain is the competitor's. A treatment verdict may be INCONCLUSIVE in a completed run. |
| Throughput | One warm 100-request serial session per engine on 10K/medium/K10, after five warmups. Elapsed wall time includes JSONL transport, excludes process start. |
| Host execution | Call the existing production `run_benchmark(..., check_host=False)` as written below. This skips host acceptance/readiness probes **and** disables controller/adapter pinning. The runner still records passive platform/toolchain metadata. The public `run` and `stage` commands enable validation by default. |

The applicable authoring and implementation references are `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, the PERF-07-I entry in `docs/PERF_OPTIMIZATION_ROADMAP.md`, and `benchmarks/quervant_bench/lean/{configuration,preparation,runtime,statistics,reporting,artifacts}.py`. The previous report is `docs/pr-artifacts/perf-07-i/PERF07I_CROSS_ENGINE_REPORT.md`. No host-verification or QA requirement from earlier PRs applies to this agent's benchmark assignment.

## 5. Gate schedule

| Gate | Dependencies and action | Evidence | Automatic next step |
|---|---|---|---|
| G0 · Bind the candidate | Fetch the existing PR branch, locate the exact commit/config, check for a previous attempt. These are source/identity reads. | Source SHA/tree, config UUID/blob, previous result UUID and task working directory. | G1. No test or host prerequisite. |
| G1 · Compile and prepare | The single native call builds Q/T/J, generates corpora, builds six indexes and checks exact answers before timing. | Candidate in both native source fields; fresh preparation `BUILT`; `verified_oracles=true`. | Same process moves to G2. |
| G2 · Measure | Native A/A, treatment and three throughput windows. Use the fixed advisory policy. | One native result for this UUID and attempt, captured exit code/log; preserve any partial artifact. | G3 on any terminal result. |
| G3 · Interpret | Read and render the saved result. Use Appendix A exactly for a complete result. | 16 A/A, 48 absolute arm/lanes with raw-sample p50/p95, 32 paired comparisons, 3 throughput and 6 index rows. Historical movements labeled unpaired. | G4. |
| G4 · Publish | Add only the native new result(s) and one report to the existing PR branch via normal fast-forward push. | Exact measured source, result UUID, resulting commit, remote branch tip. | Deliver immediately. No approval checkpoint, CI polling or merge. |

## 6. Execute from a Quervant clone

### G0. Prepare an isolated worktree

Use Bash. Each block assumes the preceding shell variables. The fixed directory is deliberately stable across reconnects. On a restart, restore the variables below without repeating mutations. Use D02/D03 before creating a second attempt or worktree.

```bash
set -euo pipefail
CLONE="$(git rev-parse --show-toplevel)"
PR_BRANCH=perf-07-i-results-821f3f96-f799-41a0-a989-ce77504b0fcd
SOURCE=f3b831b887f92172b155ded8c192a0b69f630a71
TREE=52f8135a2209b7f085d09bd8b45103e79e14558f
UUID=648e2a6d-dab9-4d2d-b78c-63794228abcc
STUDY=benchmarks/studies/cross-engine/warm
NAME=quervant-perf07i-ordered-prefix-tantivy-lucene-warm
CONFIG="$STUDY/configurations/$NAME-2026-12-04.json"
OLD="$STUDY/results/quervant-perf07i-tantivy-lucene-lexical-sort-warm-2026-12-04-001.json"
REPORT=docs/pr-artifacts/perf-07-i/ORDERED_PREFIX_CROSS_ENGINE_REPORT.md
PLAN=docs/pr-artifacts/perf-07-i/ORDERED_PREFIX_BENCHMARK_HANDOFF.md
RUN="$(dirname "$CLONE")/quervant-bench-$UUID"
export CLONE PR_BRANCH SOURCE TREE UUID STUDY NAME CONFIG OLD REPORT PLAN RUN
git -C "$CLONE" fetch --no-tags origin "refs/heads/$PR_BRANCH"
PR_HEAD="$(git -C "$CLONE" rev-parse --verify 'FETCH_HEAD^{commit}')"
git -C "$CLONE" merge-base --is-ancestor "$SOURCE" "$PR_HEAD"
test "$(git -C "$CLONE" rev-parse "$SOURCE^{tree}")" = "$TREE"
test "$(git -C "$CLONE" rev-parse "$SOURCE:$CONFIG")" = 52ef1cc73dc24f169b7386d09b504d6976be1488
git -C "$CLONE" diff --name-only "$SOURCE" "$PR_HEAD"
git -C "$CLONE" ls-tree -r --name-only "$PR_HEAD" -- "$STUDY/results" |
  awk -v prefix="$STUDY/results/$NAME-" 'index($0, prefix) == 1'
```

Inspect the displayed delta using D01/D02. The filename filter prints nothing on a fresh study. If no result/attempt exists, continue. If an attempt exists, **resume it** under D02/D03. Use the following only for a fresh study.

```bash
mkdir -- "$RUN"
git -C "$CLONE" worktree add --detach "$RUN/source" "$SOURCE"
git -C "$CLONE" show "$PR_HEAD:$PLAN" > "$RUN/handoff.md"
cd "$RUN/source"
printf '%s\n' "$PR_HEAD" > "$RUN/initial-pr-head"
export PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$PWD/benchmarks"
python3 - <<'PY'
import json, os
from pathlib import Path
c = json.loads(Path(os.environ["CONFIG"]).read_text())
h = json.loads(Path(os.environ["OLD"]).read_text())
metadata = {"name", "description", "configuration_id", "created_utc"}
def protocol(x):
    return {k: v for k, v in x.items() if k not in metadata}
if (c["configuration_id"] != os.environ["UUID"] or c["name"] != os.environ["NAME"]
        or h["run_id"] != "8349244d-1302-4e13-9d54-d75b839ae92a"
        or protocol(c) != protocol(h["configuration"])):
    raise SystemExit("D04: study identity or protocol mismatch")
print("candidate configuration and historical reference bound")
PY
```

### G1–G2. Run the real benchmark exactly once

No separate host discovery, toolchain inventory, `stage`, CLI `run`, adapter self-test, cold opener, service provisioning or timed warmup campaign. The function uses real programs, real indexes, the real scheduler, oracle and timing; leave all injection arguments unset. Let Cargo build both Rust adapters in locked release mode, and let the checked-in Gradle wrapper build Lucene using JDK 21 and `--no-daemon installDist`. All compilation and index construction precede timed acquisition.

```bash
cd "$RUN/source"
export PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$PWD/benchmarks"
ATTEMPT=1  # Use 2 only under D05, with the original attempt retained.
A="$RUN/attempt-$ATTEMPT"
mkdir -- "$A"
export A
set +e
python3 -u - <<'PY' 2>&1 | tee "$A/console.log"
from pathlib import Path
import os
from quervant_bench.lean.runtime import run_benchmark
attempt = Path(os.environ["A"])
with (attempt / "started").open("x") as f:
    f.write(os.environ["SOURCE"] + "\n")
print("Starting warm Q/T/J acquisition", flush=True)
location, result = run_benchmark(Path(os.environ["CONFIG"]).resolve(),
                                 root=Path.cwd(), scratch_root=attempt / "bm10",
                                 check_host=False)
(attempt / "result.path").write_text(str(location.resolve()) + "\n")
print("RESULT_JSON=" + str(location.resolve()), flush=True)
print("NATIVE_STATUS=" + result["status"], flush=True)
raise SystemExit(4 if result["status"] == "INCOMPLETE" else 0)
PY
status=("${PIPESTATUS[@]}")
set -e
printf '%s\n' "${status[@]}" > "$A/exit-codes"
printf 'runner=%s log=%s\n' "${status[0]}" "${status[1]}"
```

Leave the process running through silent periods. The native filename is `<name>-<UTC execution date>-NNN.json`, next sequence assigned by the publisher. Use the actual path and UUID. Do not predict the date, assign a sequence yourself, or turn an incomplete file into a complete one. A native `INCONCLUSIVE` can be a fully acquired study with an advisory A/A FAIL. An `INCOMPLETE` can also exit cleanly from the native publisher and is kept as partial evidence.

### G3. Produce the report without another acquisition

For a full study, preserve the native renderer output locally and embed the Appendix A tables in the report. Extract the appendix from **this copy of the handoff**. Run from `$RUN/source`.

```bash
RESULT="$(cat "$A/result.path")"
export RESULT
python3 -m quervant_bench report --result "$RESULT" > "$A/native-report.md"
python3 - <<'PY'
from pathlib import Path
import os
run = Path(os.environ["RUN"])
text = (run / "handoff.md").read_text()
head = "\n## Appendix A · Offline receipt and table generator\n"
code = text.split(head, 1)[1].split("```python\n", 1)[1].split("\n```", 1)[0]
(run / "tables.py").write_text(code + "\n")
PY
python3 "$RUN/tables.py" "$RESULT" "$OLD" "$CONFIG" "$SOURCE" > "$A/tables.md"
```

The preliminary `report` command reads stored values only. On a partial result, bypass the full-study extractor and write a partial report following D06/D08. Record any native renderer failure with the original JSON. Add the following in order:

1. Title and disposition from §8. Include the candidate SHA/tree, UTC, native status, source revision in both native fields, configuration UUID, run UUID and sequence. Show the prior SHA/run on their own line and link to **both** native results and the new config using relative links. Use `../../../benchmarks/studies/...` from the report directory.
2. State: “Operator-assumed host; host validation and readiness sampling disabled; controller and adapters unpinned.” Quote native A/A status and failed control lanes, if any. Classify all 32 comparisons as exploratory following any valid statistical control failure. Include receipt counts and actual preparation status.
3. Include the tables generated above, with units. Highlight absent/rare times at both sizes, the eligible 10K common and 100K medium/common lanes at both K, and throughput from its own timed window. Separate index build/commit/reopen and segment counts from warm query latency. Keep native ratios and intervals even when a result is unfavorable.
4. Label the earlier and later Quervant medians as independent sessions. Percent changes in Q medians are descriptive; do not attach a paired interval, claim measured optimization uplift, or attribute changes separately to schema reuse and prefix skipping. Compare the actual T/J medians, segment counts, and run conditions for context. A native verdict for T/Q or J/Q refers to that **within-run** competitor comparison. If the data are incomplete, state the earliest failing phase and list actual coverage.
5. Include a one-line scope record for the excluded unit/integration/QA/host work. No broad roadmap completion, CI or production speedup claim. The durable sources of numbers are the untouched native JSON files.

### G4. Deliver to PR #144

Use the owned source worktree to stage the new result file(s) for this UUID and the new report **by exact pathname**. The historical config/result/report and the measured commit remain intact. Keep stdout, temporary code, compiled programs, scratch indexes and corpus files outside Git.

```bash
# From the source worktree, after writing the report. For D05 add the first
# attempt's distinct native result, if one was published, in the same commit.
git add -- "$REPORT"
if [[ -n "${RESULT:-}" && -f "$RESULT" ]]; then git add -- "$RESULT"; fi
git diff --cached --name-status
git commit -m 'Record ordered-prefix warm cross-engine results'
EVIDENCE="$(git rev-parse HEAD)"
git -C "$CLONE" fetch --no-tags origin "refs/heads/$PR_BRANCH"
PUBLISH_BASE="$(git -C "$CLONE" rev-parse --verify 'FETCH_HEAD^{commit}')"
git -C "$CLONE" merge-base --is-ancestor "$SOURCE" "$PUBLISH_BASE"
git -C "$CLONE" diff --name-only "$SOURCE" "$PUBLISH_BASE"
```

Apply D01/D02/D10 to the displayed delta **before** publishing. On the ordinary docs-only PR tip with no concurrent result for this run:

```bash
git -C "$CLONE" worktree add --detach "$RUN/publish" "$PUBLISH_BASE"
git -C "$RUN/publish" cherry-pick "$EVIDENCE"
git -C "$RUN/publish" push origin "HEAD:refs/heads/$PR_BRANCH"
git -C "$RUN/publish" rev-parse HEAD
git -C "$RUN/publish" ls-remote origin "refs/heads/$PR_BRANCH"
```

Verify the published commit, or its ancestry if the branch advanced. Report the measured SHA **and** published commit. Give GitHub links to the report, raw result(s) and config at that published commit. Do not open another PR or wait for CI. The owner authorized the normal update to PR #144; never force-push or alter someone else's work.

## 7. Decision matrix

Record each exception's ID, observed field/command/exit, action and affected gate. AUTO decisions are the coding agent's. DEFER means finish the independent evidence/report and withhold only the affected step. HARD STOP means preserve the evidence, state the smallest decision needed from the project owner, and do no unlisted repair. A hard-stop rule takes precedence.

| ID / observed condition | Class | Authorized action and evidence | Boundary and escalation |
|---|---|---|---|
| D01 · Dirty personal checkout or PR ref advances only through documentation or unrelated already published result JSONs | AUTO | Use isolated worktrees. Bind source/config by §2 and publish against the latest eligible tip. Keep both identities. | G0/G4. No reset, stash, rebase of someone else's commits or branch switch in their checkout. |
| D02 · Owned task directory or native result already exists | AUTO if unique; otherwise HARD STOP | Match UUID, candidate source, run ID and attempt records in local/remote results. If complete, resume G3/G4 only. If partial, classify the original attempt first. Recover the existing worktree/session; do not mint another UUID or acquire again on reconnect. | G0–G4. Ambiguous ownership or duplicate concurrent results: owner decides. |
| D03 · Running or silent subprocess; tool wait expires | AUTO | Reattach to the same live session. Wait through compile, index, bootstrap analysis and timing. Keep its log. | G1/G2. Silence is not evidence of failure or permission for a second launch. |
| D04 · Frozen source/config/protocol unavailable, config differs, branch does not contain the measured commit, or measured executable inputs have drifted before starting | HARD STOP | Save exact diff, object ID or missing path and request the correct revision. | G0. No fresh `prepare`, source patches, cherry-picked binaries, hand-edited config or arbitrary fallback branch. |
| D05 · Explicit HTTP 429/5xx or connection reset **during locked dependency download**, before any scheduled samples, first attempt only | AUTO once | Keep failure log and any native JSON. Respect Retry-After. Reuse same source/config, fresh `attempt-2` and fresh scratch. Then follow normal G2/G3/G4. | G1. Absence of raw rows alone does not establish a build failure. Second failure or unclear phase is D06. |
| D06 · Build error outside D05, credential failure, oracle mismatch, malformed native control, adapter timeout or interruption once timing began | HARD STOP on acquisition; complete reporting | Preserve partial result, errors, row counts and console. Classify actual environment/harness or correctness failure. Publish an explicitly incomplete report if its identity is sound. | G1/G2. No engine/harness fixes, weakened answer checks, host diagnostics, mock replacements, partial-lane reruns or switching toolchain policy. |
| D07 · Complete A/A with genuine statistical FAIL in any lane | AUTO | Native advisory schedule finishes. Show all failed IDs and intervals, native status and all 32 treatment values as exploratory. | G2/G3. No block removal, repeated timing, threshold change or selective publication. |
| D08 · Console/receipt pointer/Markdown output missing after process exited | DEFER AND CONTINUE | Look for a uniquely matching native result alongside the config (sibling `results/`). Recover pointers/rendering offline. If identity is uncertain, retain candidates and report which identity is missing. | G3. Re-rendering is permitted; reacquisition for missing paperwork is not. |
| D09 · Healthy study has slower results, indecisive intervals or different native index segment counts | AUTO | Record values and units, highlight differences, keep native verdicts. A new result has no minimum speedup requirement. | G3. No tuning, profiling, compensating acquisition, timing of an old binary or baseline promotion. |
| D10 · Push rejected because the remote advanced | AUTO for additive docs/results only; otherwise DEFER | Fetch once, verify source ancestry, compare intervening paths and check the same UUID for publication. If still docs/results-only, use a new owned publication worktree atop the refreshed tip, cherry-pick the same evidence commit and push normally. If executable/config changed, commit conflicts, or branch is closed, deliver the local commit with measured SHA and await owner publication direction. | G4. No force-push, no silent overwrite, no second run. |
| D11 · Contradictory completeness, CPU/host-mode, source identity, or any unlisted situation | HARD STOP | Give expected and observed values, exact path/command, available evidence and smallest decision. Preserve and report independently recoverable facts. | Affected gate. Owner decides. No improvisation. |

## 8. Disposition and final message

| Conditions | Assignment disposition |
|---|---|
| Complete identity and receipts, all 16 A/A PASS, 32 valid paired results, three serial windows, native COMPLETE | **ORDERED_PREFIX_CROSS_ENGINE_MEASURED** |
| All acquisition cells present, one or more valid statistical A/A failures, native advisory continuation and INCONCLUSIVE | **ORDERED_PREFIX_CROSS_ENGINE_MEASURED_EXPLORATORY** |
| Missing/corrupt/oracle/identity evidence, genuine native INCOMPLETE, or an unsupported status combination | **ORDERED_PREFIX_CROSS_ENGINE_INCOMPLETE**; specify the cause and actual observations. |

Hand back the disposition, source and artifacts commits, config and run IDs, gate results G0–G4, link to the full tables, and one sentence on the six threshold-eligible workloads. Preserve any failure and distinguish a measurement outcome from a command error. No further work is implied by a negative or inconclusive comparison.

## Appendix A · Offline receipt and table generator

Use this code verbatim with the paths in G3. It reads saved JSON using Python’s standard library.

```python
"""Render the two saved PERF-07-I studies. Usage: python3 handoff_tables.py NEW OLD CONFIG COMMIT"""
import json
import math
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median
from uuid import UUID

LANES = [f"{n}/{c}/k{k}/warm" for n in (10000, 100000)
         for c in ("absent", "rare", "medium", "common") for k in (10, 100)]
OLD_CONFIG = "821f3f96-f799-41a0-a989-ce77504b0fcd"
OLD_RUN = "8349244d-1302-4e13-9d54-d75b839ae92a"
OLD_BASE = "65e941e44dcb41e6be0f3e62162fd8c927a7e92a"
NEW_CONFIG = "648e2a6d-dab9-4d2d-b78c-63794228abcc"
ARMS = ("Q", "T", "J")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def positive(value):
    return type(value) in (int, float) and math.isfinite(value) and value > 0


def protocol(config):
    return {k: v for k, v in config.items()
            if k not in ("name", "description", "configuration_id", "created_utc")}


def table(title, headings, rows):
    print(f"\n### {title}\n")
    for cells in (headings, ["---"] * len(headings), *rows):
        print("| " + " | ".join(map(str, cells)) + " |")


def check_phase(rows, analysis, arms, baseline):
    expected_positions = set(range(1, 2 * len(arms) + 1))
    positions = defaultdict(set)
    slots = Counter()
    for row in rows:
        lane, block, arm, position = (row[key] for key in ("lane_id", "block", "arm_id", "position"))
        msg = f"slot {lane}/{block}/{arm}/{position}"
        require(lane in LANES and type(block) is int and 1 <= block <= 12 and arm in arms, msg)
        require(type(position) is int and position in expected_positions and
                position not in positions[lane, block], msg + " position")
        require(row["oracle_ok"] is True and row["warmups"] == 5 and
                len(row["samples_ns"]) == 20 and
                all(type(v) is int and v > 0 for v in row["samples_ns"]), msg + " samples")
        positions[lane, block].add(position)
        slots[lane, block, arm] += 1
    require(len(rows) == 16 * 12 * 2 * len(arms), "slot count")
    require(analysis["estimator"] == "median-paired-ratios-v1" and
            analysis["bootstrap_method"] == "paired-whole-block-percentile-v1", "estimator")
    require(set(analysis["lanes"]) == set(LANES), "analysis lanes")
    for lane in LANES:
        a = analysis["lanes"][lane]
        require(a["raw_blocks"] == a["retained_blocks"] == 12 and a["excluded_blocks"] == [],
                lane + " retained blocks")
        require(a["unit"] == "ns" and a["direction"] == "lower" and
                set(a["arm_absolute"]) == set(arms) and
                set(a["comparisons"]) == set(arms) - {baseline}, lane + " comparison roles")
        for arm in arms:
            require(all(positions[lane, b] == expected_positions and slots[lane, b, arm] == 2
                        for b in range(1, 13)), lane + " schedule " + arm)
            v = a["arm_absolute"][arm]
            require(positive(v["median_block_value"]) and len(v["block_values"]) == 12 and
                    all(positive(x) for x in v["block_values"]), lane + " absolute " + arm)
            if arm == baseline:
                continue
            c = a["comparisons"][arm]
            ci = c["ratio_ci_95"]
            gain_ci = c["gain_ci_95_percent"]
            require(c["baseline_arm"] == baseline and c["treatment_arm"] == arm and
                    c["bootstrap_resamples"] == 10000 and len(c["retained_paired_ratios"]) == 12 and
                    positive(c["ratio_b_over_a"]) and len(ci) == 2 and all(positive(x) for x in ci)
                    and ci[0] <= ci[1] and math.isfinite(c["gain_percent"]) and
                    len(gain_ci) == 2 and all(math.isfinite(x) for x in gain_ci) and
                    gain_ci[0] <= gain_ci[1], lane + " estimate " + arm)
            if baseline == "AA":
                status = "PASS" if (-15 <= c["gain_percent"] <= 15 and
                                    gain_ci[0] >= -15 and gain_ci[1] <= 15) else "FAIL"
                kind = "A/A"
            else:
                status = ("IMPROVED" if gain_ci[0] > 0 else
                          "REGRESSED" if gain_ci[1] < 0 else "INCONCLUSIVE")
                kind = "treatment"
            require(c["kind"] == kind and c["status"] == status, lane + " native verdict " + arm)


def check_study(d, source, config):
    ctx, controls = d["context"], d["controls"]
    require(d["schema"] == "benchmark-result-v1" and d["family"] == "cross-engine" and
            d["configuration"] == config and d["configuration_id"] == config["configuration_id"]
            and d["configuration_name"] == config["name"], "study configuration")
    require(str(UUID(d["run_id"])) == d["run_id"] and d["sequence"] >= 1, "native run ID/sequence")
    require(ctx["source_revision"] == ctx["build"]["source_revision"] == source, "measured source")
    require(ctx["build"]["sort_contract"] == "doc_id:keyword:utf8-lex-asc:v1" and
            ctx["build"]["quervant_strategy_feature_enabled"] is False and
            ctx["preparation"]["cache_status"] == "BUILT" and ctx["preparation"]["verified_oracles"]
            is True, "release build/preparation")
    require(ctx["host_readiness_mode"] == ctx["aa_control_mode"] == "advisory" and
            ctx["controller_cpu"] is None and ctx["adapter_cpu"] is None and
            not any(k.startswith("readiness_") for k in controls), "unpinned assumed-host mode")
    require(len(d["lanes"]) == 16 and {l["id"] for l in d["lanes"]} == set(LANES), "declared lanes")
    check_phase(controls["raw_samples"], controls["analysis"], ("AA", "AA2"), "AA")
    check_phase(d["raw_samples"], d["analysis"], ARMS, "Q")
    failed = sorted(lane for lane in LANES
                    if controls["analysis"]["lanes"][lane]["comparisons"]["AA2"]["status"] == "FAIL")
    require(controls["aa_gate"] == {"mode": "advisory", "status": "FAIL" if failed else "PASS",
            "failed_lanes": failed, "continued_after_failure": bool(failed)}, "A/A gate")
    require(d["status"] == ("INCONCLUSIVE" if failed else "COMPLETE") and not d["errors"],
            "native execution status")
    require(set(d["throughput_metrics"]) == set(ARMS) == set(d["index_metrics"]), "metric arms")
    for arm in ARMS:
        t = d["throughput_metrics"][arm]
        require(t["status"] == "MEASURED" and t["lane_id"] == "10000/medium/k10/warm" and
                t["requests"] == 100 and t["warmups"] == 5 and positive(t["wall_ns"]) and
                positive(t["serial_ops_per_second"]), "serial window " + arm)
        ix = d["index_metrics"][arm]
        require(set(ix) == {"10000", "100000"}, "index sizes " + arm)
        for metrics in ix.values():
            require(all(positive(metrics[k]) for k in
                        ("index_ns", "commit_ns", "reopen_ns", "index_bytes", "segment_count")),
                    "index metrics " + arm)
    return failed


def interval(pair):
    return f"[{pair[0]:.4f}, {pair[1]:.4f}]"


def main():
    if len(sys.argv) != 5:
        raise ValueError(__doc__)
    new_path, old_path, cfg_path = map(Path, sys.argv[1:4])
    source = sys.argv[4]
    d = json.loads(new_path.read_text())
    if d.get("status") == "INCOMPLETE":
        print(f"Incomplete run {d.get('run_id')} at {new_path.name}.")
        print(f"A/A slots {len(d.get('controls', {}).get('raw_samples', []))}/768, "
              f"treatment slots {len(d.get('raw_samples', []))}/1152.")
        print("Native errors: " + json.dumps(d.get("errors")))
        return 4
    old, config = (json.loads(p.read_text()) for p in (old_path, cfg_path))
    require(re.fullmatch(r"[0-9a-f]{40}", source) and source != OLD_BASE, "candidate commit")
    require(old["run_id"] == OLD_RUN and old["configuration_id"] == OLD_CONFIG and
            old["status"] == "COMPLETE" and d["run_id"] != OLD_RUN, "historical run identity")
    require(config["configuration_id"] == NEW_CONFIG and
            protocol(config) == protocol(old["configuration"]) and
            d["configuration_file"] == cfg_path.name, "candidate protocol and configuration")
    for path, study in ((old_path, old), (new_path, d)):
        filename = (f"{study['configuration_name']}-{study['executed_utc'][:10]}"
                    f"-{study['sequence']:03d}.json")
        require(path.name == filename, "native result filename " + path.name)
    check_study(old, OLD_BASE, old["configuration"])
    failed = check_study(d, source, config)
    print(f"Run {d['run_id']} on {source}; {d['status']}. "
          f"Failed A/A lanes: {', '.join(failed) if failed else 'none'}.")
    print("All 32 treatment comparisons are exploratory." if failed else "All 16 A/A controls passed.")
    print("A/A: 768 slots / 15,360 samples. Treatment: 1,152 slots / 23,040 samples. "
          "Host assumed valid; CPU affinity unset.")
    pooled = defaultdict(list)
    for slot in d["raw_samples"]:
        pooled[slot["lane_id"], slot["arm_id"]].extend(slot["samples_ns"])
    ctrl, latency, tails, effects, history = [], [], [], [], []
    for lane in LANES:
        c = d["controls"]["analysis"]["lanes"][lane]["comparisons"]["AA2"]
        ctrl.append([lane, f"{c['gain_percent']:.4f}", interval(c["gain_ci_95_percent"]), c["status"]])
        a = d["analysis"]["lanes"][lane]
        medians = [a["arm_absolute"][arm]["median_block_value"] / 1000 for arm in ARMS]
        latency.append([lane, *(f"{v:.3f}" for v in medians)])
        for arm in ARMS:
            sample = sorted(pooled[lane, arm])
            require(len(sample) == 480, lane + " pooled timed count " + arm)
            # For n=480 the one-based nearest rank for p95 is ceil(0.95*n)=456.
            tails.append([lane, arm, len(sample), f"{median(sample)/1000:.3f}", f"{sample[455]/1000:.3f}"])
        for arm in ("T", "J"):
            c = a["comparisons"][arm]
            effects.append([lane, arm, f"{c['ratio_b_over_a']:.4f}", interval(c["ratio_ci_95"]),
                            f"{c['gain_percent']:.4f}", interval(c["gain_ci_95_percent"]), c["status"]])
        prior = old["analysis"]["lanes"][lane]["arm_absolute"]
        before = [prior[arm]["median_block_value"] / 1000 for arm in ARMS]
        changes = [100 * (current / previous - 1) for current, previous in zip(medians, before)]
        history.append([lane, f"{before[0]:.3f}", f"{medians[0]:.3f}", *(f"{v:+.2f}" for v in changes)])
    table("A/A control", ["Lane", "Gain %", "95% gain interval (%)", "Verdict"], ctrl)
    table("Warm median block latency", ["Lane", "Quervant (µs)", "Tantivy (µs)", "Lucene (µs)"], latency)
    table("Descriptive distribution of pooled timed requests",
          ["Lane", "Arm", "Timed samples", "p50 (µs)", "Nearest-rank p95 (µs)"], tails)
    table("Paired competitor latency relative to Quervant",
          ["Lane", "Competitor", "Ratio", "95% ratio interval", "Gain %", "95% gain interval (%)", "Verdict"], effects)
    table("Steady serial throughput at 10K / medium / K10", ["Arm", "Requests", "Wall ms", "Ops/s"],
          [[arm, t["requests"], f"{t['wall_ns']/1e6:.3f}", f"{t['serial_ops_per_second']:.3f}"]
           for arm, t in ((arm, d["throughput_metrics"][arm]) for arm in ARMS)])
    indexes = []
    for size in ("10000", "100000"):
        for arm in ARMS:
            v = d["index_metrics"][arm][size]
            indexes.append([size, arm, *(f"{v[k]/1e6:.3f}" for k in ("index_ns", "commit_ns", "reopen_ns")),
                            v["index_bytes"], v["segment_count"]])
    table("Preparation-stage index measurements",
          ["Documents", "Arm", "Index ms", "Commit ms", "Reopen ms", "Bytes", "Segments"], indexes)
    table("Quervant latency across two unpaired sessions (descriptive only)",
          ["Lane", "Previous Q (µs)", "Current Q (µs)", "Q change (%)", "T change (%)", "J change (%)"], history)
    print("\nNegative change means lower observed latency. This comparison supplies no paired "
          "interval or causal estimate of either optimization.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, KeyError, IndexError, TypeError, ValueError) as exc:
        print(f"Receipt mismatch: {exc}", file=sys.stderr)
        sys.exit(2)
```
