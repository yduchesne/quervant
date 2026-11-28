# PERF-07-B postings-validation reuse contract

Status: implemented, local acceptance passed, independent review pending.

This document is the delivered contract for PERF-07-B: a document/frequency
cursor may omit positional payload access only after a complete, error-free
semantic traversal of the exact same immutable term extent, under the same
decoder interpretation and limits, has been retained by its verified owner.

## Trust boundary and identity

The proof lives in `VerifiedSegmentState` (`crates/quervant-core/src/segment/reader.rs`)
as a `PostingsValidationCache` implemented in `segment/postings.rs`. The owner
fixes:

* the exact immutable `Arc<Vec<u8>>` segment bytes,
* the whole `SegmentLimits`,
* the segment document count, and
* the required/optional feature interpretation.

Inside that owner, one retained fact is identified by exactly:

```rust
struct PostingsValidationKey {
    offset: u64,   // relative to this owner's POSTINGS body
    length: u64,   // complete exact per-term payload extent
    doc_freq: u64, // checked equal to the parsed posting count before attachment
}
```

A term name, a content digest, a pointer alone or a selected subset of limits is
never sufficient identity. Two independent verified owners are cold even when
they hold equal bytes or the same `Arc<Vec<u8>>`; clones of the same owner may
share the fact. A dictionary entry whose `doc_freq` disagrees with the parsed
posting count still fails before any binding is attached, and an entry with the
same extent and count but a different term string describes the same bytes and
may safely reuse the fact.

The proof establishes every check performed by the ordinary traversal through
its terminal `finish`: positional canonical varints and semantic relationships,
document/frequency validation, split directory-to-stream relationships, exact
stream exhaustion and applicable totals/limits. It does **not** prove query
membership, visibility, BM25 statistics, final response success, STORED data or
document keys; those are always checked normally.

## Eligible representations

Eligibility is selected from the successfully constructed private
`PostingStreams` variant and `positional` flag, never by sniffing bytes:

| Constructor family | Marker | Behaviour |
| --- | --- | --- |
| Legacy `new` | 0 (doc-only) | unchanged, no proof binding |
| Legacy `new` | 1 (positional) | always ordinary validation (positions are interleaved) |
| `new_split` / adaptive-delegated split | 2 (doc-only) | unchanged, no proof binding |
| `new_split` / adaptive-delegated split | 3 (positional) | eligible |
| Compact singleton | 4 / 5 | 4 unchanged; 5 eligible |
| Compact short | 6 / 7 | 6 unchanged; 7 eligible |
| Unsupported marker/version/feature | — | exact existing constructor error; never another family |

Direct raw `PostingsReader` construction without a segment-owner binding always
validates in full; there is no caller-supplied "ready" flag.

## The three omitted operations

For the private `CertifiedDocFreq` detail only:

1. the positional occurrence loop that calls `position_varint` five times per
   occurrence;
2. the split block-start comparison of the positional stream position against
   the directory `pos_byte_offset`;
3. the split/compact terminal "position stream is empty" check.

Everything else keeps its original order, including cancellation polling before
finished/EOF handling, `check_entries`, document-id decode/range/monotonicity,
every document/frequency directory check and absolute block first-doc check,
frequency decode and zero-frequency rejection, the decoded-entry ceiling,
`limits.check_alloc::<Occurrence>(freq)` for positional payloads (even in
certified mode), document/frequency exhaustion and the observed frequency total.

Full `next`/`next_with`/`advance` always request `Full` detail and continue to
decode occurrences, whether or not a proof exists.

## Publication boundary

`read_one_with` clears a private `validation_clean` flag before the shared
decoder body runs and restores it only after `Ok`. Publication requires all of:

* `prior_clean` (this cursor never returned an error or was unwound),
* `!was_finished` (a repeated EOF never republishes or retries a miss),
* `finished` (terminal validation succeeded) and `Ok(None)`,
* detail was not `CertifiedDocFreq` (a certified read revalidated nothing).

Any error — including cancellation before any bytes or at EOF — and any unwind
leaves the flag false permanently for that cursor, so a cursor that later
appears to reach EOF still never certifies. A later score/key/projection/query
error after successful postings EOF does not revoke an already completed
immutable-byte fact.

No publication happens in `finish` itself or in `Drop`; the last returned
posting alone is insufficient.

## Retention, accounting, contention and poison

Retention is exactly one lazily allocated `Vec<Option<PostingsValidationKey>>`
of length 64 with FIFO replacement (`POSTINGS_VALIDATION_SLOTS`). This is a fixed
bounded first implementation, not a measured optimum. Lookup scans at most 64
keys and never allocates. Hits and duplicate publications do not reorder
entries. There is no LRU, hashing, timestamp, configurable size or unbounded map.

State is `Empty` → `Ready { slots, next, _reservation }`, or sticky
`Unavailable`. Admission for the one additional retained allocation is:

1. `element_bytes::<Option<PostingsValidationKey>>(64)`, checked;
2. `limits.check_alloc::<Option<PostingsValidationKey>>(64)` before allocating;
3. `MetadataMeter::reserve(owner_access_budget, C)`;
4. `meter.charge_vec::<Option<PostingsValidationKey>>(64)` before allocating;
5. `reserve_exact_vec` of an empty `Vec` to exactly 64 elements;
6. `meter.finalize(capacity_bytes(slots.capacity()))` against **actual**
   capacity, never length.

The inline cache/mutex/state size is already inside the existing
`parser_allowance`/`measured_charge` `size_of::<VerifiedSegmentState>()` term, so
it is not charged twice. The table reservation lives inside the ready state and
is released with the last owning verified state. Evicting a key does not resize
or recharge the table.

Both lookup and publication use a single `Mutex::try_lock`. `WouldBlock` or
`Poisoned` means miss/skipped publication with no new query error, no wait, no
retry, no extra cancellation poll and no recovery of poisoned data; poisoned
contents are never trusted (`PoisonError::into_inner` is never called on this
optional cache). Only allocation/capacity/accounting refusal becomes the sticky
`Unavailable` fallback; it returns the ordinary validated result and releases
the temporary reservation. An owner with no optional access account never
allocates, binds, looks up or retains anything.

## Physical versus logical work

Reuse removes **positional payload decoding**, not query work. A certified
document/frequency traversal still reads M document/frequency pairs, still
performs `check_entries`, document/frequency validation and limits, still
performs `charge_scanned(freq)` = `1 + freq` total work and `freq` scanned units,
and still retains the existing query intermediates. Cold remote segment
materialization is unchanged.

## Compatibility and non-goals

Public signatures, segment features/versions, encoder byte grammars, error
variants, query demand, returned scores and logical work/memory charges are
unchanged. Not in scope: skipping document/frequency validation, eliminating
their M-sized intermediates, removing scores, turning `advance` into a seek,
reducing whole-segment remote materialization, effective-live state (C), explicit
query demand (D), new per-field formats (E), bounded block execution (F), real
skip/pruning (G/H) and timing qualification (I).

First access, every miss, every refusal, contention, poison and all full/phrase
reads still validate positions. **This contract claims no speedup.**

## Invariant tests

| Contract area | Tests |
| --- | --- |
| Owner/extent/count identity, no cross-owner reuse | R02, R07, R10 |
| Publication only after a clean complete traversal | R01, R03, R04, R05, R14 |
| Zero positional payload reads on certified reuse | R01, R02, R06, R15, Q01, Q02, P01 |
| First-use/fallback error and cancellation ordering | R04, R08, R13, R14, Q04 |
| 64-entry FIFO, accounting, refusal, poison, contention | R08, R09, R10, R11, R12 |
| Full/phrase and query-shape semantics, scores, ledgers | Q01-Q04, P01, I01, I02 |
| Real storage boundaries (FsDirectory, RustFS) | I01, I02, RF01 |
