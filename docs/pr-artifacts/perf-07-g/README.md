# PERF-07-G — certified block seeking with conservative exact visible counts

**Current disposition: `PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`.**
The reviewer-supplied acceptance corrections are verified locally on
`fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`): ten G bodies serial and parallel, the
six amended bodies individually, the C02 `arms=18 recovery=6` schedule, twenty
PERF-07-B and twelve PERF-07-F bodies, both real-filesystem lifecycles, four Clippy
configurations, four whole-workspace test regimes (2883/2928/2883/2928, zero
failures), Lines coverage 94.62% / 94.31%, and a fresh 108/0 script suite. The
amendment changed only `#[cfg(test)]` assertions in the three permitted G test
locations; production source is byte-identical to the reviewed head. Hosted CI is
unobserved, no merge was performed and no performance/timing claim is made. See the
[reviewer-fix verification report](review-fix-verification.md),
[correction checklist](correction-checklist.tsv) and
[reviewer fixes](reviewer-fixes.md).

| Identity | Value |
|---|---|
| `BASE_G` | `3f0fa2d6d330e2091c64d7463a9fc2251281e8aa` (main; contains the reviewed PERF-07-F source merged through merge commit `3f0fa2d`, F tree `0c9f86b1`) |
| Predecessor | `dev/perf-07-f` `ecca79f6e45cf3679a4991b8de8e56cb1567fa88` (merged — no stacked dependency remains) |
| Historical `TESTED_G` | `a5a58deadc03b09e9965b6627bbcc389101b85cd` |
| Historical `TESTED_G` tree | `287e5f20d99a75aaf1c732a93361cab7f0f1f64b` |
| Reviewed evidence/source head | `fe08dd0548d2323670360aeb1f03802858a49a29`; documentation/evidence-only delta from historical `TESTED_G` |
| Reviewer-fix source (`FIX_SOURCE`) | `3160f9954e7445d22336cf8cfc5cd43800ffc573` (tree `f6a153f6d52e1a2ccc3c3641356c3475f6d68fb8`) |
| Reviewer-fix `TESTED_G_FIX` | `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree `5769314ac33609132434b69d5df0c2d7ca2bdce1`); `D05` rustfmt commit over `START_G_FIX` `eed37e2…` |
| Historical evidence archive | `evidence/terminal-a5a58de.tar.gz` (413 regular members; SHA-256 `0144740…`), preserved unchanged |
| Reviewer-fix evidence archive | `evidence/review-fix-fc5a628bc6ef.tar.gz` (287 regular members; SHA-256 `8da4805eee752b200dea2fb0921898d7c3ddde87c9f4b6266e1ce7a3adc1c05b`), independently verified from a fresh extraction root |

## Scope

G adds exactly one additive low-level capability and validates the existing
conservative exact-count path. It does **not** integrate skipping into counting or
Top-K.

- **New API:** `DocFreqPostingsReader::advance(target)` and
  `advance_with(target, cancel)`, operating on **physical** document ids.
  Admitted only for a clean cursor frozen in `CertifiedDocFreq` mode over
  positional split framing; everything else keeps checked sequential decoding.
- **Unchanged:** every persisted format, marker, feature, directory field, format
  version, writer layout, compaction, manifest, mutation publication, validation
  cache policy, visible-count cache, search request mode, selector, sort, scoring,
  duplicate handling, K+1, projection, aggregation, batch, cursor/PIT contract and
  every production counting/budgeting/qualification path. The existing full and
  `DocId` advance methods are untouched.

After opening (which still validates every directory entry) and first-use
certification (which still traverses the complete posting extent), one admitted
seek costs `O(log B)` borrowed directory probes and at most 129 decoded
document/frequency pairs, retains no postings-sized structure and allocates
nothing. This is a structural statement, not a latency or speedup claim.

## Structural evidence

These are the results retained for historical `TESTED_G`. Subsequent review found
missing S04/S06, C02 and I01 assertions and a Q01/I01 fixture-reason correction;
the passing body counts below do not close those gaps. The correction checklist
tracks their implementation and pending
verification separately. Preterminal focused receipts were not retained and their
previous PASS claims are now marked **UNVERIFIED** in the historical checklist.

| Case | Literal result |
|---|---|
| Split/Adaptive/E positional sparse corpus (P=257) | 16 targets per family × 3 families = 48 total cases, exact pairs and decode bounds |
| Last block, `advance(769)` | 1 decoded pair, 2 directory probes, 1 committed jump, 256 skipped rows |
| Gap target `767` | 129 decoded pairs, 1 committed jump, 128 skipped rows |
| `advance(770)` / `u64::MAX` | 1 decoded pair then authoritative EOF |
| Families × lengths × cold/warm | 576 rows (8 legal families, 9 lengths, 4 targets) |
| Corrupt payload rows | K01–K06 with their exact typed errors, plus the early-target tail case |
| Cancellation/unwind arms | 9 exact arms plus 1 unwind arm |

## Exact counts

| View | Term count | `p:common AND n∈[0,385)` | Scanned frequencies | Total work |
|---|---:|---:|---:|---:|
| all-live | 257 | 128 | 513 | 1541 |
| masked (7 deletions) | 252 | 126 | 513 | 1534 |

Direct bounded-count resource boundaries: scanned 513, work 1541/1534, candidate
bytes 4112/4032 — exact at the literal value and rejected at value − 1 with the
exact `ResourceLimit { limit, requested }`. The cumulative leaf peak (257/4112 and
252/4032) is observed at the pre-Drop ledger snapshot of the arm that fails at the
final live-examination charge, and the Drop releases it exactly.

## Real boundary

`perf07g_i01_real_fs_seek_and_visibility_lifecycle` writes 771 real documents
through the real `Index` writer into an owned temporary root on `FsDirectory`,
drops and reopens the index, uses the real guarded snapshot reader and
`prepared_effective_live_docs`, verifies the persisted object bytes read back from
disk (not a retained in-memory reference), commits a deletion-only G2, and replays
the held G1 view:

```text
PERF07G_I01_PASS physical=771 g1_live=771 g2_live=764 term=257,252 range=128,126 held=257,128 seek_last_rows=1 seek_gap_rows=129 root_removed=true
```

A physically dead document (`769` in G2) is still returned by a physical advance,
which proves the seek did not silently become a visible seek.

## Residual limits

- **Hosted CI unobserved.** No CI polling, no merge, no branch-protection change.
- **Reviewer-fix verification pending.** Historical terminal PASS entries apply
  only to `a5a58de…`; they are not reused as acceptance of changed test bodies.
- **No new local RustFS/S3 campaign is applicable.** G changes no remote adapter,
  segment materialization, cache identity, persisted format, publication path or
  remote query integration. The existing real-filesystem F lifecycle body is the
  semantic regression for the public query path; unit bodies do not prove S3
  behaviour.
- **PERF-07-H** still owns query-level candidate pruning/layout and logical
  accounting integration; **PERF-07-I** owns timing and qualification.

## Artifacts

- [Plan copy](plan.md) — the approved plan, whitespace-normalized only (see
  [decisions](decisions.md), historical plan-copy-whitespace row).
- [Verification and closeout plan](review-fix-verification-plan.md) — exact coding-agent handoff
- [Reviewer fixes and evidence amendments](reviewer-fixes.md)
- [Current correction checklist](correction-checklist.tsv)
- [Implementation and verification](implementation-and-verification.md)
- [Decisions](decisions.md)
- [Historical checklist](checklist.tsv) — terminal results at `a5a58de…`, unsupported
  focused claims marked UNVERIFIED
- [Historical command ledger](commands.tsv)
- [Receipt runner](run-local.sh)
- [Evidence layout](evidence/README.md)
