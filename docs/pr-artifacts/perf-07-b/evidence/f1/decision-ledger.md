# PERF-07-B-F1 decision ledger

| Stage | Rule | Observation | Action |
| --- | --- | --- | --- |
| Preflight | D01 | `MAIN_BASE`/`FIX_BASE`/PR #136 matched §1; all seven source blobs matched; checkout clean apart from the preserved foreign untracked file | executed continuously |
| Patch extraction | — | exactly one block per marker; canonical patch SHA-256 `fc8ff198…` | applied with `--unidiff-zero`; `cmp` identity |
| Baseline | — | `f1-base-unit` 20 passed, `f1-base-phys` 2 passed; three inventories captured | starting behaviour established |
| Controls | D11 | LOCK-EMPTY and LOCK-READY each: build 0, runner 0, binary 101, exact case Timeout diagnostic, one selected/failed test, 5.00 s (inside the receive bound) | recorded; disposable worktrees restored and removed; injections not delivered |
| Freeze | — | commit `05d6cc7`; four blobs equal the canonical patch's `index` lines; complete diff byte-identical | `FIX_TESTED` |
| Acceptance | — | 9 focused commands, 3 inventories, 2 real-service targets, 17 QA commands all exit 0 on `FIX_TESTED` | local acceptance passed |
| Inventory | D15 | lib 1254, physical 16, RustFS 3, `segment::tests::` prefix 83, broad filter 85 | identical name sets; no rename, no filter change |
| Real service | — | pinned image, Podman, 19007 free, healthy on probe 1; 3 + 1 bodies passed; provider requests unchanged | container removed after capture |
| Whitespace | D22 | raw logs contain libtest trailing spaces | committed as lossless Base64 with decoded SHA-256/length |

Rules not triggered: D02 (no resume needed), D03 (checkout clean), D04, D05, D06,
D07, D08 (Podman used), D09, D10, D12, D13, D16, D17 (pending observation after
delivery), D19, D20, D21, D23, D24.
