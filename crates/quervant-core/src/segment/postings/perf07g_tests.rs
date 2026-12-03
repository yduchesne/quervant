//! PERF-07-G: certified block seeking acceptance bodies (S01-S06).
//!
//! Every expected value is derived from the plan's literal input formula and its
//! fixed per-target table, never from a decoder, a seek helper or a production
//! count. The observations are recorded at the real production sites and reset
//! only after fixture construction, warmup and cursor conversion.

use super::*;
use crate::analysis::Cancellation;
use crate::search::perf07f_support::Family;
use crate::search::perf07g_support as sparse;
use crate::segment::dictionary::DictionaryEntry;
use crate::segment::metadata::MetadataBudget;
use crate::segment::reader::{SegmentReader, VerifiedSegmentState, candidate_allowance_for_test};

/// Extra metadata allowance so an admitted fixture owner always fits.
const OWNER_SPARE_BYTES: u64 = 65_536;

/// Build a real metered verified owner over genuinely encoded segment bytes.
fn owner(bytes: Vec<u8>) -> (Arc<VerifiedSegmentState>, Arc<MetadataBudget>) {
    let limits = SegmentLimits::default();
    let allowance = candidate_allowance_for_test(&bytes, limits).expect("candidate allowance");
    let budget = MetadataBudget::new(allowance.checked_add(OWNER_SPARE_BYTES).expect("checked"));
    let state = VerifiedSegmentState::build_cached(Arc::new(bytes), limits, &budget)
        .expect("candidate state")
        .expect("admitted owner");
    (state, budget)
}

/// The `tag`/`common` dictionary entry of a sparse fixture owner.
fn tag_entry(reader: &SegmentReader) -> DictionaryEntry {
    let field = reader.schema().field_id("tag").expect("tag field");
    reader
        .dictionary()
        .expect("dictionary")
        .lookup(field, "common")
        .expect("common term")
        .clone()
}

/// A fresh lean cursor over one entry (the conversion freezes the access mode).
fn lean_cursor<'a>(
    reader: &'a SegmentReader,
    entry: &DictionaryEntry,
) -> DocFreqPostingsReader<'a> {
    reader
        .postings_for_entry(entry)
        .expect("open postings")
        .into_doc_freq()
}

/// Drain a warmup cursor through its actual successful terminal `None`.
fn warm_owner(reader: &SegmentReader) {
    let entry = tag_entry(reader);
    let mut cursor = lean_cursor(reader, &entry);
    while cursor.next().expect("clean warmup traversal").is_some() {}
}

/// One plain cancellation counter that never cancels (or cancels at an ordinal).
#[derive(Debug)]
struct PollCount {
    polls: std::cell::Cell<u64>,
    cancel_at: u64,
}

impl PollCount {
    fn never() -> Self {
        Self {
            polls: std::cell::Cell::new(0),
            cancel_at: u64::MAX,
        }
    }

    fn cancelling_at(ordinal: u64) -> Self {
        assert!(ordinal > 0, "ordinal 1 is the first poll");
        Self {
            polls: std::cell::Cell::new(0),
            cancel_at: ordinal,
        }
    }

    fn polls(&self) -> u64 {
        self.polls.get()
    }

    fn reset(&self) {
        self.polls.set(0);
    }
}

impl Cancellation for PollCount {
    fn is_cancelled(&self) -> bool {
        let next = self.polls.get() + 1;
        self.polls.set(next);
        next >= self.cancel_at
    }
}

/// A cancellation source that must never be polled.
struct PanicCancel;

impl Cancellation for PanicCancel {
    fn is_cancelled(&self) -> bool {
        panic!("PERF07G: this call must not poll cancellation")
    }
}

/// Actual observations captured for one measured operation.
#[derive(Debug, PartialEq, Eq)]
struct Measured {
    g: perf07g_observation::Counts,
    b: perf07b_observation::Counts,
    e: (u64, u64),
    decode: (u64, u64),
    polls: u64,
}

/// Run one measured operation from a zero observation baseline.
fn measure<R>(polls: &PollCount, body: impl FnOnce() -> R) -> (R, Measured) {
    let scope = perf07g_observation::Scope::arm();
    perf07b_observation::reset();
    crate::segment::docs_postings::perf07e_observation::reset();
    decode_observation::reset();
    polls.reset();
    let value = body();
    let measured = Measured {
        g: perf07g_observation::counts(),
        b: perf07b_observation::counts(),
        e: crate::segment::docs_postings::perf07e_observation::counts(),
        decode: decode_observation::counts(),
        polls: polls.polls(),
    };
    drop(scope);
    (value, measured)
}

/// The literal `(doc_id, freq)` sequence of the sparse corpus.
fn literal_pairs(postings: u64) -> Vec<(u64, u64)> {
    (0..postings)
        .map(|ordinal| (sparse::sparse_doc_id(ordinal), sparse::sparse_freq(ordinal)))
        .collect()
}

/// The sparse cursor's observed frequency sum and committed-skip flag.
fn split_state(cursor: &DocFreqPostingsReader<'_>) -> (u64, bool) {
    match &cursor.inner.streams {
        PostingStreams::Split(split) => (
            split.observed_freq_total,
            cursor.inner.certified_prefix_skipped,
        ),
        _ => panic!("PERF07G: the sparse corpus is split-framed"),
    }
}

/// One fixed S01 row.
struct SeekRow {
    target: u64,
    expected: Option<(u64, u64)>,
    skipped: u64,
    decoded: u64,
    probes: u64,
    polls: u64,
}

/// The literal S01 target table.
const SEEK_ROWS: [SeekRow; 16] = [
    SeekRow {
        target: 0,
        expected: Some((1, 1)),
        skipped: 0,
        decoded: 1,
        probes: 2,
        polls: 1,
    },
    SeekRow {
        target: 1,
        expected: Some((1, 1)),
        skipped: 0,
        decoded: 1,
        probes: 2,
        polls: 1,
    },
    SeekRow {
        target: 2,
        expected: Some((4, 2)),
        skipped: 0,
        decoded: 2,
        probes: 2,
        polls: 2,
    },
    SeekRow {
        target: 379,
        expected: Some((379, 1)),
        skipped: 0,
        decoded: 127,
        probes: 2,
        polls: 127,
    },
    SeekRow {
        target: 380,
        expected: Some((382, 2)),
        skipped: 0,
        decoded: 128,
        probes: 2,
        polls: 128,
    },
    SeekRow {
        target: 382,
        expected: Some((382, 2)),
        skipped: 0,
        decoded: 128,
        probes: 2,
        polls: 128,
    },
    SeekRow {
        target: 383,
        expected: Some((385, 3)),
        skipped: 0,
        decoded: 129,
        probes: 2,
        polls: 129,
    },
    SeekRow {
        target: 384,
        expected: Some((385, 3)),
        skipped: 0,
        decoded: 129,
        probes: 2,
        polls: 129,
    },
    SeekRow {
        target: 385,
        expected: Some((385, 3)),
        skipped: 128,
        decoded: 1,
        probes: 2,
        polls: 1,
    },
    SeekRow {
        target: 386,
        expected: Some((388, 1)),
        skipped: 128,
        decoded: 2,
        probes: 2,
        polls: 2,
    },
    SeekRow {
        target: 766,
        expected: Some((766, 1)),
        skipped: 128,
        decoded: 128,
        probes: 2,
        polls: 128,
    },
    SeekRow {
        target: 767,
        expected: Some((769, 2)),
        skipped: 128,
        decoded: 129,
        probes: 2,
        polls: 129,
    },
    SeekRow {
        target: 768,
        expected: Some((769, 2)),
        skipped: 128,
        decoded: 129,
        probes: 2,
        polls: 129,
    },
    SeekRow {
        target: 769,
        expected: Some((769, 2)),
        skipped: 256,
        decoded: 1,
        probes: 2,
        polls: 1,
    },
    SeekRow {
        target: 770,
        expected: None,
        skipped: 256,
        decoded: 1,
        probes: 2,
        polls: 2,
    },
    SeekRow {
        target: u64::MAX,
        expected: None,
        skipped: 256,
        decoded: 1,
        probes: 2,
        polls: 2,
    },
];

/// The independent sequential reference: a `next_with` loop, never `advance`.
fn reference_advance(
    reader: &SegmentReader,
    entry: &DictionaryEntry,
    target: u64,
) -> Option<(u64, u64)> {
    let mut cursor = lean_cursor(reader, entry);
    loop {
        match cursor
            .next_with(&PollCount::never())
            .expect("reference decode")
        {
            Some(pair) if pair.doc_id >= target => return Some((pair.doc_id, pair.freq)),
            Some(_) => continue,
            None => return None,
        }
    }
}

// S01 — fresh seek results, actual decode work and the independent reference.
#[test]
fn perf07g_s01_sparse_seek_results_and_decode_bounds() {
    sparse::assert_literal_framing_tables();
    let mut families = 0usize;
    let mut rows = 0usize;
    for family in [Family::SplitPos, Family::AdaptivePos, Family::EPos] {
        let (state, budget) = owner(sparse::sparse_corpus(family));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        assert!(
            reader.postings_validation_fifo().is_some(),
            "{}: warmup publishes the complete proof",
            family.label()
        );
        for row in &SEEK_ROWS {
            let label = format!("{} target={}", family.label(), row.target);
            let mut cursor = lean_cursor(&reader, &entry);
            assert_eq!(
                cursor.detail,
                DecodeDetail::CertifiedDocFreq,
                "{label}: certified freeze"
            );
            let polls = PollCount::never();
            let (result, measured) = measure(&polls, || cursor.advance_with(row.target, &polls));
            let returned = result
                .unwrap_or_else(|error| panic!("{label}: {error:?}"))
                .map(|pair| (pair.doc_id, pair.freq));
            assert_eq!(returned, row.expected, "{label}: literal pair");
            assert_eq!(
                measured.g.successful_pairs, row.decoded,
                "{label}: decoded pairs"
            );
            assert_eq!(
                measured.g.doc_id_calls, row.decoded,
                "{label}: document-id reads"
            );
            assert_eq!(
                measured.e.1, row.decoded,
                "{label}: genuine frequency reads"
            );
            assert_eq!(measured.e.0, 0, "{label}: no document-only varints");
            assert_eq!(
                measured.b.position_varints, 0,
                "{label}: no positional payload reads"
            );
            assert_eq!(measured.b.position_bytes, 0, "{label}: no positional bytes");
            assert_eq!(
                measured.decode,
                (0, 0),
                "{label}: no occurrence reserve or full-posting clone"
            );
            assert_eq!(
                measured.g.seek_directory_probes, row.probes,
                "{label}: directory probes"
            );
            assert_eq!(
                measured.g.committed_jumps,
                u64::from(row.skipped > 0),
                "{label}: committed jump count"
            );
            assert_eq!(
                measured.g.skipped_physical_rows, row.skipped,
                "{label}: skipped rows"
            );
            assert_eq!(measured.polls, row.polls, "{label}: cancellation polls");
            assert_eq!(
                measured.g.terminal_finishes,
                u64::from(row.expected.is_none()),
                "{label}: successful terminal finishes"
            );
            assert!(
                measured.g.skipped_physical_rows == 0 || measured.g.committed_jumps == 1,
                "{label}: a skip always implies one committed jump"
            );
            assert_eq!(
                reference_advance(&reader, &entry, row.target),
                row.expected,
                "{label}: sequential reference"
            );
            rows += 1;
        }
        drop(reader);
        drop(state);
        assert_eq!(
            budget.used(),
            0,
            "{}: owner budget released",
            family.label()
        );
        families += 1;
    }
    assert_eq!(families, 3, "S01 three certified split families");
    assert_eq!(rows, 3 * SEEK_ROWS.len(), "S01 fixed row count");
    eprintln!("PERF07G S01 families={families} rows={rows}");
}

// S02 — lean current, conversion, interleaving and the terminal frequency proof.
#[test]
fn perf07g_s02_current_conversion_and_terminal_state() {
    let (state, budget) = owner(sparse::sparse_corpus(Family::SplitPos));
    let reader = SegmentReader::from_shared(Arc::clone(&state));
    let entry = tag_entry(&reader);
    warm_owner(&reader);

    // 1. Ordinary next, then one real forward jump.
    let mut cursor = lean_cursor(&reader, &entry);
    assert_eq!(
        cursor.next().expect("next"),
        Some(DocFreqPosting { doc_id: 1, freq: 1 })
    );
    let (jump, measured) = measure(&PollCount::never(), || cursor.advance(385));
    assert_eq!(
        jump.expect("advance 385"),
        Some(DocFreqPosting {
            doc_id: 385,
            freq: 3
        })
    );
    assert_eq!(
        measured.g.skipped_physical_rows, 127,
        "127 unread rows skipped"
    );
    assert_eq!(measured.g.committed_jumps, 1);

    // 2. Cached-current shortcuts poll and decode nothing at all.
    for target in [384u64, 385] {
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(target, &polls));
        assert_eq!(
            result.expect("cached current"),
            Some(DocFreqPosting {
                doc_id: 385,
                freq: 3
            }),
            "target {target} returns the cached pair"
        );
        assert_eq!(
            measured,
            Measured {
                g: perf07g_observation::Counts::default(),
                b: perf07b_observation::Counts::default(),
                e: (0, 0),
                decode: (0, 0),
                polls: 0,
            },
            "target {target}: zero polls, probes, jumps and decoding"
        );
    }
    let (result, measured) = measure(&PollCount::never(), || cursor.advance_with(0, &PanicCancel));
    assert_eq!(
        result.expect("cached current under a panic-poll cancel"),
        Some(DocFreqPosting {
            doc_id: 385,
            freq: 3
        })
    );
    assert_eq!(measured.polls, 0, "the shortcut never polls");

    // 3. Sequential continuation, then a second real jump.
    assert_eq!(
        cursor.next().expect("next"),
        Some(DocFreqPosting {
            doc_id: 388,
            freq: 1
        })
    );
    let (jump, measured) = measure(&PollCount::never(), || cursor.advance(769));
    assert_eq!(
        jump.expect("advance 769"),
        Some(DocFreqPosting {
            doc_id: 769,
            freq: 2
        })
    );
    assert_eq!(measured.g.skipped_physical_rows, 126);
    assert_eq!(measured.g.committed_jumps, 1);

    // 4. Cached current still answers before the terminal operation.
    let (result, measured) = measure(&PollCount::never(), || cursor.advance_with(0, &PanicCancel));
    assert_eq!(
        result.expect("cached current"),
        Some(DocFreqPosting {
            doc_id: 769,
            freq: 2
        })
    );
    assert_eq!(measured.polls, 0);

    // 5. Successful EOF clears the lean current and reuses the captured proof.
    assert_eq!((split_state(&cursor).0, split_state(&cursor).1), (7, true));
    let eof_polls = PollCount::never();
    let (eof, measured) = measure(&eof_polls, || cursor.next_with(&eof_polls));
    assert_eq!(eof.expect("EOF"), None, "terminal success");
    assert_eq!(measured.polls, 1, "one EOF poll");
    assert_eq!(
        measured.g.terminal_finishes, 1,
        "one first finish transition"
    );
    assert_eq!(
        measured.b.fully_validated_finishes, 0,
        "a certified terminal never republishes a fact"
    );
    assert_eq!(measured.b.inserted_keys, 0, "no new proof key");
    assert!(cursor.current.is_none(), "EOF clears the lean current");

    // 6. A later small target is still EOF: one poll, no search or decoding.
    let polls = PollCount::never();
    let (after, measured) = measure(&polls, || cursor.advance_with(0, &polls));
    assert_eq!(after.expect("EOF after finish"), None);
    assert_eq!(
        (
            measured.polls,
            measured.g.seek_directory_probes,
            measured.g.doc_id_calls
        ),
        (1, 0, 0),
        "one existing EOF poll only"
    );
    assert_eq!(measured.g.terminal_finishes, 0, "already finished");
    assert!(cursor.current.is_none(), "no cached resurrection");

    // 7. A fresh jump to 769 then EOF: actual sum 2 against header 513.
    let mut fresh = lean_cursor(&reader, &entry);
    let polls = PollCount::never();
    let (jump, measured) = measure(&polls, || fresh.advance_with(769, &polls));
    assert_eq!(
        jump.expect("fresh advance 769"),
        Some(DocFreqPosting {
            doc_id: 769,
            freq: 2
        })
    );
    assert_eq!(measured.g.skipped_physical_rows, 256);
    assert_eq!(split_state(&fresh), (2, true), "actual sum 2 vs header 513");
    let polls = PollCount::never();
    let (eof, measured) = measure(&polls, || fresh.next_with(&polls));
    assert_eq!(eof.expect("terminal success"), None);
    assert_eq!(split_state(&fresh).0, 2, "the observed sum stays actual");
    assert_eq!(
        (measured.g.terminal_finishes, measured.b.inserted_keys),
        (1, 0),
        "terminal success without a new proof"
    );
    drop(fresh);

    // 8. Conversion rows.
    {
        // A full prefix consumes the first posting; conversion continues at the
        // NEXT unread row and never re-emits it.
        let mut full = reader.postings_for_entry(&entry).expect("open full");
        let first = full.next().expect("first full").expect("record");
        assert_eq!((first.doc_id, first.freq), (1, 1));
        let mut lean = full.into_doc_freq();
        assert!(
            lean.current.is_none(),
            "conversion initializes lean current"
        );
        assert!(lean.inner.current.is_none(), "the full current is dropped");
        assert_eq!(
            lean.advance(0).expect("converted advance"),
            Some(DocFreqPosting { doc_id: 4, freq: 2 }),
            "the consumed prefix is never re-emitted"
        );
    }
    {
        // A partial clean full history still converts certified and may jump.
        let mut full = reader.postings_for_entry(&entry).expect("open full");
        let first = full.next().expect("first full").expect("record");
        assert_eq!((first.doc_id, first.freq), (1, 1));
        let mut lean = full.into_doc_freq();
        assert_eq!(lean.detail, DecodeDetail::CertifiedDocFreq);
        let (jump, measured) = measure(&PollCount::never(), || lean.advance(385));
        assert_eq!(
            jump.expect("advance"),
            Some(DocFreqPosting {
                doc_id: 385,
                freq: 3
            })
        );
        assert_eq!(measured.g.skipped_physical_rows, 127);
        assert_eq!(measured.g.committed_jumps, 1);
    }
    {
        // A full cursor that already finished converts to an ordinary EOF.
        let mut full = reader.postings_for_entry(&entry).expect("open full");
        while full.next().expect("full drain").is_some() {}
        let mut lean = full.into_doc_freq();
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || lean.advance_with(0, &polls));
        assert_eq!(result.expect("EOF"), None);
        assert_eq!(
            (
                measured.polls,
                measured.g.seek_directory_probes,
                measured.g.doc_id_calls
            ),
            (1, 0, 0),
            "finished conversion takes one EOF poll and no jump"
        );
    }
    {
        // A fully sequential certified traversal keeps the ordinary sum check.
        let mut sequential = lean_cursor(&reader, &entry);
        assert_eq!(sequential.detail, DecodeDetail::CertifiedDocFreq);
        while sequential.next().expect("sequential").is_some() {}
        assert_eq!(
            split_state(&sequential),
            (513, false),
            "no actual jump keeps the full observed sum and a false skip flag"
        );
        assert_eq!(sequential.current, None);
    }

    drop(cursor);
    drop(reader);
    drop(state);
    assert_eq!(budget.used(), 0, "S02 owner budget released");
    eprintln!("PERF07G S02 conversions=4 sequences=1");
}

/// The literal S03 posting-count matrix.
const S03_LENGTHS: [u64; 9] = [1, 2, 127, 128, 129, 255, 256, 257, 513];

/// One literal forward-seek expectation computed from the input formula alone.
#[derive(Debug, PartialEq, Eq)]
struct ExpectedSeek {
    jump: bool,
    skipped: u64,
    decoded: u64,
    result: Option<(u64, u64)>,
    probes: u64,
}

/// Simulate the prescribed floor search and sequential decode over the literal
/// document-id list. This never calls a production seek helper.
fn expected_seek(postings: u64, target: u64, jump_allowed: bool) -> ExpectedSeek {
    let first_doc_id = |block: u64| sparse::sparse_doc_id(block * 128);
    let block_count = postings.div_ceil(128);
    let mut lo = 0u64;
    let mut hi = block_count;
    let mut candidate: Option<u64> = None;
    let mut probes = 0u64;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        probes += 1;
        if first_doc_id(mid) <= target {
            candidate = Some(mid);
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let (jump, skipped, mut ordinal) = match candidate {
        Some(block) if jump_allowed && block > 0 => (true, block * 128, block * 128),
        _ => (false, 0, 0),
    };
    let mut decoded = 0u64;
    let mut result = None;
    while ordinal < postings {
        decoded += 1;
        let doc_id = sparse::sparse_doc_id(ordinal);
        if doc_id >= target {
            result = Some((doc_id, sparse::sparse_freq(ordinal)));
            break;
        }
        ordinal += 1;
    }
    ExpectedSeek {
        jump,
        skipped,
        decoded,
        result,
        probes,
    }
}

/// Whether this family can ever commit a forward jump: a certified positional
/// cursor over split framing.
fn seek_eligible(family: Family, postings: u64) -> bool {
    match family {
        Family::SplitPos => true,
        // The adaptive/E positional families use compact framing at <=128.
        Family::AdaptivePos | Family::EPos => postings > 128,
        _ => false,
    }
}

/// The two independent admission expectations of one fixed S03 row.
struct SeekAdmission {
    expected_jump: bool,
    probe_eligible: bool,
}

/// Assert one measured seek/scan against the literal expectation.
fn assert_seek(
    label: &str,
    family: Family,
    postings: u64,
    target: u64,
    admission: SeekAdmission,
    measured: &Measured,
    result: Option<(u64, u64)>,
) {
    let SeekAdmission {
        expected_jump,
        probe_eligible,
    } = admission;
    let expected = expected_seek(postings, target, expected_jump);
    assert_eq!(result, expected.result, "{label}: literal result");
    assert_eq!(
        measured.g.successful_pairs, expected.decoded,
        "{label}: decoded pairs"
    );
    assert_eq!(
        measured.g.doc_id_calls, expected.decoded,
        "{label}: document-id reads"
    );
    assert_eq!(
        measured.e.1, expected.decoded,
        "{label}: genuine frequency reads"
    );
    assert_eq!(measured.e.0, 0, "{label}: no document-only varints");
    assert_eq!(
        measured.decode,
        (0, 0),
        "{label}: no occurrence materialization"
    );
    if expected_jump {
        assert_eq!(measured.g.committed_jumps, 1, "{label}: one committed jump");
        assert_eq!(
            measured.g.skipped_physical_rows, expected.skipped,
            "{label}: skipped rows"
        );
        assert_eq!(
            measured.g.seek_directory_probes, expected.probes,
            "{label}: floor-search probes"
        );
        assert!(
            measured.g.successful_pairs <= 129,
            "{label}: the <=129 decoded-pair bound"
        );
        assert_eq!(
            measured.b.position_varints, 0,
            "{label}: a jump decodes no positional payload"
        );
        assert!(
            family == Family::SplitPos || family == Family::AdaptivePos || family == Family::EPos,
            "{label}: only certified positional split cursors jump"
        );
    } else {
        assert_eq!(measured.g.committed_jumps, 0, "{label}: no jump");
        assert_eq!(
            measured.g.skipped_physical_rows, 0,
            "{label}: no skipped rows"
        );
        let eligible_probes = if probe_eligible {
            // A certified split cursor probes the directory even when no later
            // block exists.
            expected.probes
        } else {
            0
        };
        assert_eq!(
            measured.g.seek_directory_probes, eligible_probes,
            "{label}: directory probes"
        );
    }
}

// S03 — families, lengths, raw/unbound readers, siblings and limits.
#[test]
fn perf07g_s03_family_geometry_and_sibling_fallbacks() {
    let mut rows = 0usize;
    let families = [
        Family::LegacyFreq,
        Family::LegacyPos,
        Family::SplitFreq,
        Family::SplitPos,
        Family::AdaptiveFreq,
        Family::AdaptivePos,
        Family::EFreq,
        Family::EPos,
    ];
    for family in families {
        for postings in S03_LENGTHS {
            let slots = 3 * postings;
            let bytes = sparse::sparse_segment(family, slots, postings);
            let targets = [0u64, 2, 3 * postings - 2, 3 * postings - 1];
            // Cold history: a fresh owner has no completed fact.
            for target in targets {
                let (state, budget) = owner(bytes.clone());
                let reader = SegmentReader::from_shared(Arc::clone(&state));
                let entry = tag_entry(&reader);
                let mut cursor = lean_cursor(&reader, &entry);
                assert_eq!(
                    cursor.detail,
                    DecodeDetail::DocFreq,
                    "{} P={postings}: a cold cursor is ordinary",
                    family.label()
                );
                let polls = PollCount::never();
                let (result, measured) = measure(&polls, || cursor.advance_with(target, &polls));
                let label = format!("{} P={postings} cold target={target}", family.label());
                assert_seek(
                    &label,
                    family,
                    postings,
                    target,
                    SeekAdmission {
                        expected_jump: false,
                        probe_eligible: false,
                    },
                    &measured,
                    result
                        .expect("cold decode")
                        .map(|pair| (pair.doc_id, pair.freq)),
                );
                assert_eq!(
                    measured.g.seek_directory_probes, 0,
                    "{label}: a cold history never probes"
                );
                assert_eq!(measured.g.committed_jumps, 0, "{label}: no jump");
                if family.positional() {
                    // An ordinary positional cursor still validates positions.
                    assert!(
                        measured.b.position_varints > 0 || measured.g.successful_pairs == 0,
                        "{label}: an ordinary positional decode reads positions"
                    );
                }
                drop(cursor);
                drop(reader);
                drop(state);
                assert_eq!(budget.used(), 0, "{label}: owner released");
                rows += 1;
            }
            // Completed-warm history: one real traversal publishes the fact.
            let (state, budget) = owner(bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            warm_owner(&reader);
            let eligible = seek_eligible(family, postings);
            let positional_certified = matches!(
                family,
                Family::SplitPos | Family::AdaptivePos | Family::EPos
            );
            for target in targets {
                let mut cursor = lean_cursor(&reader, &entry);
                assert_eq!(
                    cursor.detail,
                    if positional_certified {
                        DecodeDetail::CertifiedDocFreq
                    } else {
                        DecodeDetail::DocFreq
                    },
                    "{} P={postings}: warm access mode",
                    family.label()
                );
                let polls = PollCount::never();
                let (result, measured) = measure(&polls, || cursor.advance_with(target, &polls));
                let label = format!("{} P={postings} warm target={target}", family.label());
                let expected = expected_seek(postings, target, eligible);
                assert_seek(
                    &label,
                    family,
                    postings,
                    target,
                    SeekAdmission {
                        expected_jump: eligible && expected.jump,
                        probe_eligible: eligible,
                    },
                    &measured,
                    result
                        .expect("warm decode")
                        .map(|pair| (pair.doc_id, pair.freq)),
                );
                assert_eq!(
                    split_flag(&cursor),
                    eligible && expected.jump,
                    "{label}: committed-skip flag"
                );
                drop(cursor);
                rows += 1;
            }
            drop(reader);
            drop(state);
            assert_eq!(
                budget.used(),
                0,
                "{} P={postings}: owner released",
                family.label()
            );
        }
    }

    // Unbound raw split/adaptive readers stay sequential even with a warm owner.
    {
        let (warm_state, warm_budget) = owner(sparse::sparse_corpus(Family::SplitPos));
        let warm_reader = SegmentReader::from_shared(Arc::clone(&warm_state));
        warm_owner(&warm_reader);
        let limits = SegmentLimits::default();
        for payload in [
            sparse::sparse_split_payload(sparse::SPARSE_P),
            sparse::sparse_adaptive_payload(sparse::SPARSE_P),
        ] {
            let mut raw = PostingsReader::new_adaptive(&payload, sparse::SPARSE_N, &limits)
                .expect("adaptive parse")
                .into_doc_freq();
            let polls = PollCount::never();
            let (result, measured) = measure(&polls, || raw.advance_with(u64::MAX, &polls));
            assert_eq!(
                result.expect("raw decode"),
                None,
                "an unbound raw cursor reaches EOF"
            );
            assert_eq!(
                (
                    measured.g.seek_directory_probes,
                    measured.g.committed_jumps,
                    measured.g.skipped_physical_rows
                ),
                (0, 0, 0),
                "an unbound raw cursor never seeks"
            );
            assert_eq!(
                measured.g.successful_pairs,
                sparse::SPARSE_P,
                "an unbound raw cursor decodes every row"
            );
        }
        drop(warm_reader);
        drop(warm_state);
        assert_eq!(warm_budget.used(), 0);
    }

    // Absent term: the existing opener returns `None`, never a zero-posting
    // extent, and true `Docs` keeps its capability rejection.
    {
        let (state, budget) = owner(sparse::sparse_corpus(Family::SplitPos));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let field = reader.schema().field_id("tag").expect("tag field");
        assert!(
            reader
                .postings(field, "absent")
                .expect("absent term")
                .is_none(),
            "an absent term is None"
        );
        assert!(
            reader
                .doc_ids(field, "absent")
                .expect("absent ids")
                .is_none(),
            "an absent term has no id cursor"
        );
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }
    {
        let bytes = sparse::sparse_segment(Family::EDocs, sparse::SPARSE_N, sparse::SPARSE_P);
        let (state, budget) = owner(bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let field = reader.schema().field_id("tag").expect("tag field");
        for term in ["common", "absent"] {
            match reader.postings(field, term) {
                Err(SegmentError::PostingsCapabilityUnavailable {
                    required,
                    available,
                }) => {
                    assert_eq!(
                        required,
                        crate::contract::schema::PostingsDetail::DocsAndFreqs
                    );
                    assert_eq!(available, crate::contract::schema::PostingsDetail::Docs);
                }
                other => panic!("true Docs {term}: expected the capability error, got {other:?}"),
            }
        }
        let mut ids = reader
            .doc_ids(field, "common")
            .expect("docs cursor")
            .expect("term present");
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || ids.advance_with(769, &polls));
        assert_eq!(
            result.expect("docs advance").map(|posting| posting.doc_id),
            Some(769),
            "true Docs advance reaches the literal id"
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (0, 0, 0),
            "true Docs advance stays sequential"
        );
        drop(ids);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // Positional siblings on a warm split owner: full and DocId advance stay
    // sequential and keep their own cached-current behaviour.
    {
        let (state, budget) = owner(sparse::sparse_corpus(Family::SplitPos));
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        let field = reader.schema().field_id("tag").expect("tag field");
        let mut full = reader.postings_for_entry(&entry).expect("open full");
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || full.advance_with(769, &polls));
        let posting = result.expect("full advance").expect("reached");
        assert_eq!((posting.doc_id, posting.freq), (769, 2));
        assert_eq!(
            posting.occurrences.len(),
            2,
            "the full sibling still materializes real occurrences"
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (0, 0, 0),
            "full advance stays sequential"
        );
        assert_eq!(
            measured.g.successful_pairs, 257,
            "full advance decodes the whole prefix"
        );
        assert!(
            measured.b.position_varints > 0,
            "full advance reads positions"
        );
        let cached = full
            .advance_with(769, &PanicCancel)
            .expect("cached full current");
        assert_eq!(cached.expect("cached").doc_id, 769);
        assert_eq!(full.next().expect("full EOF"), None, "full EOF unchanged");
        drop(full);

        let mut ids = reader.doc_ids(field, "common").expect("ids").expect("term");
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || ids.advance_with(769, &polls));
        assert_eq!(
            result.expect("ids advance").map(|posting| posting.doc_id),
            Some(769)
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (0, 0, 0),
            "DocId advance stays sequential"
        );
        drop(ids);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // Limited raw split cursors: the entry ceiling is unchanged and no jump is
    // authorised for an unbound cursor.
    {
        let payload = sparse::sparse_split_payload(sparse::SPARSE_P);
        let exact = SegmentLimits::default().with_max_decoded_entries(sparse::SPARSE_P);
        let mut reached_eof = PostingsReader::new_split(&payload, sparse::SPARSE_N, &exact)
            .expect("exact limit parse")
            .into_doc_freq();
        assert_eq!(
            reached_eof.advance(u64::MAX).expect("exact limit EOF"),
            None,
            "max_decoded_entries=257 still reaches valid EOF"
        );
        let short = SegmentLimits::default().with_max_decoded_entries(sparse::SPARSE_P - 1);
        let mut refused = PostingsReader::new_split(&payload, sparse::SPARSE_N, &short)
            .expect("short limit parse")
            .into_doc_freq();
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || refused.advance_with(u64::MAX, &polls));
        match result {
            Err(SegmentError::LimitExceeded { limit, requested }) => {
                assert_eq!((limit, requested), (256, 257), "exact limit refusal values");
            }
            other => panic!("expected the literal entry-limit refusal, got {other:?}"),
        }
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (0, 0, 0),
            "a limited unbound cursor never seeks"
        );
    }

    assert_eq!(rows, 8 * 9 * 8, "S03 row count");
    eprintln!("PERF07G S03 rows={rows}");
}

/// The committed-skip flag of a lean cursor (split framing only).
fn split_flag(cursor: &DocFreqPostingsReader<'_>) -> bool {
    match &cursor.inner.streams {
        PostingStreams::Split(_) => cursor.inner.certified_prefix_skipped,
        _ => cursor.inner.certified_prefix_skipped,
    }
}

/// Warm one named term's completed proof on an owner.
fn warm_term(reader: &SegmentReader, term: &str) {
    let field = reader.schema().field_id("tag").expect("tag field");
    let entry = reader
        .dictionary()
        .expect("dictionary")
        .lookup(field, term)
        .unwrap_or_else(|| panic!("term {term}"))
        .clone();
    let mut cursor = lean_cursor(reader, &entry);
    while cursor.next().expect("clean warmup").is_some() {}
}

/// Drain a full owner through successful EOF without reusing the plan's seek.
fn drain_ordinary(reader: &SegmentReader) -> Vec<(u64, u64)> {
    let entry = tag_entry(reader);
    let mut cursor = lean_cursor(reader, &entry);
    let mut rows = Vec::new();
    while let Some(pair) = cursor.next().expect("ordinary decode") {
        rows.push((pair.doc_id, pair.freq));
    }
    rows
}

/// Assert that an operation performed no B cache activity or publication.
fn assert_no_cache_activity(measured: &Measured, label: &str) {
    assert_eq!(
        (
            measured.b.cache_hits,
            measured.b.fully_validated_finishes,
            measured.b.inserted_keys,
            measured.b.cache_admissions,
            measured.b.cache_refusals,
            measured.b.cache_evictions,
        ),
        (0, 0, 0, 0, 0, 0),
        "{label}: no cache activity or publication"
    );
}

/// A real sticky refusal keeps a fresh same-owner advance entirely sequential.
fn assert_unavailable_seek(reader: &SegmentReader, label: &str) {
    let used_before = reader
        .shared_state()
        .access_budget_used()
        .expect("refusal owner has an access account");
    let entry = tag_entry(reader);
    let mut cursor = lean_cursor(reader, &entry);
    assert_eq!(
        cursor.detail,
        DecodeDetail::DocFreq,
        "{label}: ordinary freeze"
    );
    assert_eq!(
        cursor
            .inner
            .validation
            .as_ref()
            .expect("owner-bound positional cursor")
            .cache
            .snapshot(),
        PostingsValidationSnapshot::Unavailable,
        "{label}: actual sticky Unavailable state"
    );
    let polls = PollCount::never();
    let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
    assert_eq!(
        result
            .expect("ordinary advance after refusal")
            .map(|pair| (pair.doc_id, pair.freq)),
        Some((769, 2)),
        "{label}: literal pair"
    );
    assert_eq!(
        (
            measured.g.successful_pairs,
            measured.g.doc_id_calls,
            measured.e.1,
            measured.polls,
        ),
        (257, 257, 257, 257),
        "{label}: every physical row is decoded and polled"
    );
    assert_eq!(
        (
            measured.g.seek_directory_probes,
            measured.g.committed_jumps,
            measured.g.skipped_physical_rows,
        ),
        (0, 0, 0),
        "{label}: no seek authority after refusal"
    );
    assert_eq!(measured.e.0, 0, "{label}: no document-only varints");
    assert!(
        measured.b.position_varints > 0,
        "{label}: ordinary positional validation"
    );
    assert!(
        measured.b.position_bytes > 0,
        "{label}: real positional bytes read"
    );
    assert_eq!(
        measured.decode,
        (0, 0),
        "{label}: no full occurrence materialization"
    );
    assert_no_cache_activity(&measured, label);
    assert_eq!(
        split_state(&cursor),
        (513, false),
        "{label}: full actual frequency sum, no skip"
    );
    assert_eq!(
        cursor
            .inner
            .validation
            .as_ref()
            .expect("owner-bound positional cursor")
            .cache
            .snapshot(),
        PostingsValidationSnapshot::Unavailable,
        "{label}: advance does not retry or unstick the cache"
    );
    assert_eq!(
        reader.shared_state().access_budget_used(),
        Some(used_before),
        "{label}: no additional retained metadata charge"
    );
}

// S04 — genuine proof histories, real budgets, eviction and cache state.
#[test]
fn perf07g_s04_real_proof_histories_and_identity() {
    let pairs = literal_pairs(sparse::SPARSE_P);
    let bytes = sparse::sparse_corpus(Family::SplitPos);
    let mut histories = 0usize;

    // History 1: empty cache — sequential, no probes and no jumps.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        assert_eq!(cursor.detail, DecodeDetail::DocFreq);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (0, 0, 0),
            "empty cache: strictly sequential"
        );
        assert!(reader.postings_validation_fifo().is_none());
        drop(cursor);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 2: a traversal stopped after the final Some retains no fact.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        {
            let mut cursor = lean_cursor(&reader, &entry);
            for _ in 0..sparse::SPARSE_P {
                assert!(cursor.next().expect("row").is_some());
            }
            assert_eq!(
                reader.postings_validation_fifo(),
                None,
                "no terminal validation, no fact"
            );
        }
        let mut fresh = lean_cursor(&reader, &entry);
        assert_eq!(fresh.detail, DecodeDetail::DocFreq, "fresh cursor ordinary");
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || fresh.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(measured.g.committed_jumps, 0);
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        drop(fresh);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 3: a traversal cancelled at its terminal poll retains no fact.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        let cancel = PollCount::cancelling_at(sparse::SPARSE_P + 1);
        let mut cursor = lean_cursor(&reader, &entry);
        let mut error = None;
        while error.is_none() {
            if let Err(failure) = cursor.next_with(&cancel) {
                error = Some(failure);
            }
        }
        assert!(
            matches!(error, Some(SegmentError::Cancelled)),
            "the terminal poll cancels the traversal"
        );
        assert_eq!(cancel.polls(), sparse::SPARSE_P + 1);
        assert_eq!(
            reader.postings_validation_fifo(),
            None,
            "a cancelled terminal poll publishes nothing"
        );
        drop(cursor);
        let mut fresh = lean_cursor(&reader, &entry);
        assert_eq!(fresh.detail, DecodeDetail::DocFreq);
        assert_eq!(
            fresh
                .advance(769)
                .expect("decode")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        drop(fresh);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 4: a completed clean traversal admits a real jump.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        assert_eq!(drain_ordinary(&reader), pairs, "history 4: full traversal");
        assert!(reader.postings_validation_fifo().is_some());
        let mut fresh = lean_cursor(&reader, &entry);
        assert_eq!(fresh.detail, DecodeDetail::CertifiedDocFreq);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || fresh.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(measured.g.committed_jumps, 1);
        assert_eq!(measured.g.skipped_physical_rows, 256);
        assert_eq!(measured.g.successful_pairs, 1);
        drop(fresh);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 5: a cursor converted while cold never upgrades.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        let mut early = lean_cursor(&reader, &entry);
        assert_eq!(early.detail, DecodeDetail::DocFreq);
        assert_eq!(
            drain_ordinary(&reader),
            pairs,
            "history 5: later certification"
        );
        assert!(reader.postings_validation_fifo().is_some());
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || early.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.successful_pairs
            ),
            (0, 0, sparse::SPARSE_P),
            "history 5: no midstream upgrade"
        );
        drop(early);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 6: no owner access account — unbound and sequential.
    {
        let limits = SegmentLimits::default();
        let reader = SegmentReader::open(bytes.clone(), limits).expect("uncached owner");
        let entry = tag_entry(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        assert_eq!(cursor.detail, DecodeDetail::DocFreq);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.successful_pairs
            ),
            (0, 0, sparse::SPARSE_P),
            "history 6: no access budget, no admission"
        );
        drop(cursor);
        drop(reader);
        histories += 1;
    }

    // History 7: the real proof-table budget at 0, C-1 and C.
    {
        // C is the real published table charge measured through the owner's
        // access account, never a guessed size.
        let probe = SegmentReader::open_with_test_access_budget(bytes.clone(), u64::MAX / 4)
            .expect("probe owner");
        assert_eq!(drain_ordinary(&probe), pairs, "probe: literal pairs");
        assert!(probe.postings_validation_fifo().is_some());
        let table_bytes = probe
            .shared_state()
            .access_budget_used()
            .expect("the probe owner has an access account");
        assert!(table_bytes > 0, "the published table is charged");
        drop(probe);
        for (label, cap) in [("cap0", 0u64), ("capC-1", table_bytes - 1)] {
            let reader = SegmentReader::open_with_test_access_budget(bytes.clone(), cap)
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            perf07b_observation::reset();
            assert_eq!(drain_ordinary(&reader), pairs, "{label}: literal pairs");
            assert_eq!(
                perf07b_observation::counts().cache_refusals,
                1,
                "{label}: one real refusal"
            );
            assert_eq!(
                reader.postings_validation_fifo(),
                None,
                "{label}: sticky refusal"
            );
            assert_eq!(
                reader.shared_state().access_budget_used(),
                Some(0),
                "{label}: zero retained table charge"
            );
            perf07b_observation::reset();
            assert_eq!(
                drain_ordinary(&reader),
                pairs,
                "{label}: sequential fallback repeat"
            );
            assert_eq!(
                perf07b_observation::counts().cache_refusals,
                0,
                "{label}: no allocation retry"
            );
            assert_unavailable_seek(&reader, label);
            assert_eq!(
                reader.shared_state().access_budget_used(),
                Some(0),
                "{label}: no retained proof-table charge after advance"
            );
            drop(reader);
            histories += 1;
        }
        // C: B's exact-capacity policy, preserved unchanged.
        let reader = SegmentReader::open_with_test_access_budget(bytes.clone(), table_bytes)
            .expect("capC owner");
        perf07b_observation::reset();
        assert_eq!(drain_ordinary(&reader), pairs, "capC: literal pairs");
        match reader.postings_validation_fifo() {
            Some((occupancy, next, capacity)) => {
                assert_eq!((occupancy, next, capacity), (1, 1, 64), "capC: exact table");
                assert_eq!(
                    reader.shared_state().access_budget_used(),
                    Some(table_bytes),
                    "capC: retained charge equals the table"
                );
                let mut fresh = lean_cursor(&reader, &tag_entry(&reader));
                assert_eq!(fresh.detail, DecodeDetail::CertifiedDocFreq);
                let polls = PollCount::never();
                let (result, measured) = measure(&polls, || fresh.advance_with(769, &polls));
                assert_eq!(
                    result
                        .expect("capC decode")
                        .map(|pair| (pair.doc_id, pair.freq)),
                    Some((769, 2))
                );
                assert_eq!(measured.g.committed_jumps, 1, "capC: admitted jump");
                assert_eq!(measured.g.successful_pairs, 1);
                assert_eq!(measured.polls, 1);
                drop(fresh);
            }
            None => {
                // C_EXACT_CAPACITY_REFUSAL: B R08's pre-existing exact-capacity
                // refusal branch. Record the real state and keep the mandatory
                // positive path on the generous owner above.
                assert_eq!(
                    perf07b_observation::counts().cache_refusals,
                    1,
                    "C_EXACT_CAPACITY_REFUSAL: one real admission refusal"
                );
                assert_eq!(
                    reader.shared_state().access_budget_used(),
                    Some(0),
                    "C_EXACT_CAPACITY_REFUSAL: zero retained table charge"
                );
                assert_unavailable_seek(&reader, "C_EXACT_CAPACITY_REFUSAL");
                eprintln!(
                    "PERF07G C_EXACT_CAPACITY_REFUSAL requested=64 actual_capacity=unobserved \
                     table_bytes={table_bytes}"
                );
            }
        }
        drop(reader);
        histories += 1;
    }

    // History 8: real table allocation and finalize refusals are sticky.
    {
        for label in ["allocate", "finalize"] {
            let (state, budget) = owner(bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let owner_charge = budget.used();
            let guard = if label == "allocate" {
                perf07b_observation::FaultGuard::refuse_before_table_allocate()
            } else {
                perf07b_observation::FaultGuard::refuse_before_table_finalize()
            };
            perf07b_observation::reset();
            assert_eq!(drain_ordinary(&reader), pairs, "{label}: literal pairs");
            drop(guard);
            assert_eq!(
                perf07b_observation::counts().cache_refusals,
                1,
                "{label}: one refusal observation"
            );
            assert_eq!(
                budget.used(),
                owner_charge,
                "{label}: the temporary proof-table reservation is fully released"
            );
            assert_eq!(
                reader.postings_validation_fifo(),
                None,
                "{label}: sticky refusal"
            );
            perf07b_observation::reset();
            assert_eq!(drain_ordinary(&reader), pairs, "{label}: fallback repeat");
            assert_eq!(
                perf07b_observation::counts().cache_refusals,
                0,
                "{label}: no retry"
            );
            assert_unavailable_seek(&reader, label);
            assert_eq!(
                budget.used(),
                owner_charge,
                "{label}: retained proof-table charge remains zero"
            );
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "{label}: released");
            histories += 1;
        }
    }

    // History 9: same owner and length/doc_freq but another term extent.
    {
        let terms = vec![
            (
                "t000".to_owned(),
                sparse::SPARSE_P,
                sparse::sparse_split_payload(sparse::SPARSE_P),
            ),
            (
                "t001".to_owned(),
                sparse::SPARSE_P,
                sparse::sparse_shifted_payload(sparse::SPARSE_P, 1),
            ),
        ];
        assert_eq!(
            terms[0].2.len(),
            terms[1].2.len(),
            "both extents have the same length and doc_freq"
        );
        assert_ne!(terms[0].2, terms[1].2, "but different immutable bytes");
        let container = crate::search::perf07f_support::install_terms_container(
            Family::AdaptivePos,
            sparse::SPARSE_N as usize,
            &terms,
        );
        let (state, budget) = owner(container);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let field = reader.schema().field_id("tag").expect("tag field");
        warm_term(&reader, "t000");
        let other = reader
            .dictionary()
            .expect("dictionary")
            .lookup(field, "t001")
            .expect("t001")
            .clone();
        let mut cursor = lean_cursor(&reader, &other);
        assert_eq!(
            cursor.detail,
            DecodeDetail::DocFreq,
            "a different exact extent is not certified"
        );
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((770, 2)),
            "the shifted extent's literal id (3*256 + 2)"
        );
        assert_eq!(measured.g.committed_jumps, 0);
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        drop(cursor);
        warm_term(&reader, "t001");
        let mut certified = lean_cursor(&reader, &other);
        assert_eq!(certified.detail, DecodeDetail::CertifiedDocFreq);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || certified.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((770, 2))
        );
        assert_eq!(
            measured.g.committed_jumps, 1,
            "its own extent now certified"
        );
        drop(certified);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // History 10: another immutable owner with identical bytes transfers nothing.
    {
        let (warm_state, warm_budget) = owner(bytes.clone());
        let warm_reader = SegmentReader::from_shared(Arc::clone(&warm_state));
        drain_ordinary(&warm_reader);
        assert!(warm_reader.postings_validation_fifo().is_some());
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        assert_eq!(cursor.detail, DecodeDetail::DocFreq, "no transferred proof");
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (0, 0)
        );
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        drop(cursor);
        drop(reader);
        drop(state);
        drop(warm_reader);
        drop(warm_state);
        assert_eq!(budget.used(), 0);
        assert_eq!(warm_budget.used(), 0);
        histories += 1;
    }

    // Histories 11-12: genuine 64-slot FIFO eviction before and after conversion.
    {
        let terms: Vec<(String, u64, Vec<u8>)> = (0..65)
            .map(|index| {
                (
                    format!("t{index:03}"),
                    sparse::SPARSE_P,
                    sparse::sparse_split_payload(sparse::SPARSE_P),
                )
            })
            .collect();
        let container = crate::search::perf07f_support::install_terms_container(
            Family::AdaptivePos,
            sparse::SPARSE_N as usize,
            &terms,
        );
        let (state, budget) = owner(container);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let field = reader.schema().field_id("tag").expect("tag field");
        for index in 0..64 {
            warm_term(&reader, &format!("t{index:03}"));
        }
        assert_eq!(
            reader.postings_validation_fifo(),
            Some((64, 0, 64)),
            "the fixed 64-slot table is full"
        );
        let t000 = reader
            .dictionary()
            .expect("dictionary")
            .lookup(field, "t000")
            .expect("t000")
            .clone();
        let mut captured = lean_cursor(&reader, &t000);
        assert_eq!(
            captured.detail,
            DecodeDetail::CertifiedDocFreq,
            "t000 is certified before eviction"
        );
        perf07b_observation::reset();
        warm_term(&reader, "t064");
        let eviction_counts = perf07b_observation::counts();
        assert_eq!(eviction_counts.cache_evictions, 1, "one real FIFO eviction");
        assert_eq!(
            reader.postings_validation_fifo(),
            Some((64, 1, 64)),
            "the evicted slot is reused"
        );
        let mut fresh = lean_cursor(&reader, &t000);
        assert_eq!(
            fresh.detail,
            DecodeDetail::DocFreq,
            "the evicted extent's fresh cursor is ordinary"
        );
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || fresh.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (0, 0),
            "an evicted extent never jumps"
        );
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        drop(fresh);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || captured.advance_with(769, &polls));
        assert_eq!(
            result
                .expect("captured decode")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (2, 1),
            "the captured proof survives eviction with no seek-time lookup"
        );
        assert_eq!(measured.g.successful_pairs, 1);
        assert_no_cache_activity(&measured, "captured proof after FIFO eviction");
        drop(captured);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 2;
    }

    // History 13: the ready table is contended during conversion.
    {
        use std::sync::mpsc;
        use std::time::Duration;
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        drain_ordinary(&reader);
        assert!(reader.postings_validation_fifo().is_some());
        let worker_state = Arc::clone(&state);
        let worker_entry = tag_entry(&reader);
        let (first_tx, first_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel();
        let (worker, received_first) = reader.with_postings_validation_lock(|| {
            let handle = std::thread::spawn(move || {
                let worker_reader = SegmentReader::from_shared(worker_state);
                let mut cursor = lean_cursor(&worker_reader, &worker_entry);
                let polls = PollCount::never();
                let (result, measured) = measure(&polls, || cursor.advance_with(385, &polls));
                if first_tx
                    .send((cursor.detail, result, measured, cursor.inner.docs_read))
                    .is_err()
                {
                    return;
                }
                // Keep this exact cursor and its unread suffix alive until the
                // parent has released the Ready-cache lock. A dropped parent or
                // a missing signal cannot leave this worker waiting forever.
                if resume_rx.recv_timeout(Duration::from_secs(5)).is_err() {
                    return;
                }
                let polls = PollCount::never();
                let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
                let _ = second_tx.send((cursor.detail, result, measured, cursor.inner.docs_read));
            });
            let received = first_rx.recv_timeout(Duration::from_secs(5));
            (handle, received)
        });
        // Always release the cache lock and signal the worker before joining or
        // reporting any timeout/failure. The signal is sent even if phase one
        // timed out, so a blocking-conversion regression can unwind cleanly.
        let resumed = resume_tx.send(());
        drop(resume_tx);
        let received_second = second_rx.recv_timeout(Duration::from_secs(5));
        if let Err(payload) = worker.join() {
            std::panic::resume_unwind(payload);
        }
        let first = received_first.expect("worker finished phase one under contention");
        resumed.expect("the same cursor was retained until lock release");
        let second = received_second.expect("worker finished phase two after lock release");
        for (label, observed, expected_pair, expected_rows, expected_docs_read) in [
            ("under contention", first, (385, 3), 129, 129),
            ("after contention release", second, (769, 2), 128, 257),
        ] {
            let (detail, result, measured, docs_read) = observed;
            assert_eq!(
                detail,
                DecodeDetail::DocFreq,
                "{label}: frozen ordinary mode"
            );
            assert_eq!(
                result
                    .expect("contended cursor decode")
                    .map(|pair| (pair.doc_id, pair.freq)),
                Some(expected_pair),
                "{label}: literal pair"
            );
            assert_eq!(
                docs_read, expected_docs_read,
                "{label}: same-cursor physical position"
            );
            assert_eq!(
                (
                    measured.g.successful_pairs,
                    measured.g.doc_id_calls,
                    measured.e.1,
                    measured.polls,
                ),
                (expected_rows, expected_rows, expected_rows, expected_rows),
                "{label}: every unread row is decoded and polled"
            );
            assert_eq!(
                (
                    measured.g.seek_directory_probes,
                    measured.g.committed_jumps,
                    measured.g.skipped_physical_rows,
                ),
                (0, 0, 0),
                "{label}: the same cursor never gains seek authority"
            );
            assert_eq!(measured.e.0, 0, "{label}: no document-only varints");
            assert!(
                measured.b.position_varints > 0,
                "{label}: ordinary positional validation"
            );
            assert!(
                measured.b.position_bytes > 0,
                "{label}: real positional bytes read"
            );
            assert_eq!(
                measured.decode,
                (0, 0),
                "{label}: no occurrence materialization"
            );
            assert_no_cache_activity(&measured, label);
        }
        assert!(reader.postings_validation_fifo().is_some());
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 1;
    }

    // Histories 14-15: poison before conversion, capture before poison.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        drain_ordinary(&reader);
        assert!(reader.postings_validation_fifo().is_some());
        let mut captured = lean_cursor(&reader, &entry);
        assert_eq!(captured.detail, DecodeDetail::CertifiedDocFreq);
        reader.poison_postings_validation_lock();
        let mut fresh = lean_cursor(&reader, &entry);
        assert_eq!(
            fresh.detail,
            DecodeDetail::DocFreq,
            "a poisoned table is an ordinary miss"
        );
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || fresh.advance_with(769, &polls));
        assert_eq!(
            result.expect("decode").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (0, 0)
        );
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        drop(fresh);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || captured.advance_with(769, &polls));
        assert_eq!(
            result
                .expect("captured decode")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (2, 1),
            "a captured proof stays usable while clean after poison"
        );
        drop(captured);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
        histories += 2;
    }

    // 15 plan rows; the budget row contributes its two refusal arms and its
    // exact-capacity arm, and the FIFO/poison rows contribute their two arms.
    assert_eq!(histories, 18, "S04 fixed history count");
    eprintln!("PERF07G S04 histories={histories}");
}

/// One exact typed failure the corruption rows must reproduce.
#[derive(Debug)]
enum ExpectedError {
    NonMonotone {
        previous: u64,
        next: u64,
    },
    ZeroFrequency {
        doc_id: u64,
    },
    Corrupt {
        context: &'static str,
        detail: &'static str,
    },
}

impl ExpectedError {
    fn matches(&self, error: &SegmentError) -> bool {
        match (self, error) {
            (
                Self::NonMonotone { previous, next },
                SegmentError::NonMonotoneDocId {
                    previous: actual_previous,
                    next: actual_next,
                },
            ) => previous == actual_previous && next == actual_next,
            (Self::ZeroFrequency { doc_id }, SegmentError::ZeroFrequency { doc_id: actual }) => {
                doc_id == actual
            }
            (
                Self::Corrupt { context, detail },
                SegmentError::Corrupt {
                    context: actual_context,
                    detail: actual_detail,
                },
            ) => context == actual_context && detail == actual_detail,
            _ => false,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::NonMonotone { previous, next } => {
                format!("NonMonotoneDocId {{ previous: {previous}, next: {next} }}")
            }
            Self::ZeroFrequency { doc_id } => format!("ZeroFrequency {{ doc_id: {doc_id} }}"),
            Self::Corrupt { context, detail } => {
                format!("Corrupt {{ context: {context}, detail: {detail} }}")
            }
        }
    }
}

/// Assert one exact typed error.
fn assert_exact<T>(result: SegmentResult<T>, expected: &ExpectedError, label: &str) {
    match result {
        Err(error) => assert!(
            expected.matches(&error),
            "{label}: expected {}, got {error:?}",
            expected.label()
        ),
        Ok(_) => panic!("{label}: expected {}, got success", expected.label()),
    }
}

/// Write one little-endian `u64` at a fixed payload offset.
fn write_u64(payload: &mut [u8], offset: usize, value: u64) {
    payload[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

// S05 — corrupt prefixes and tails can never acquire skip authority.
#[test]
fn perf07g_s05_corrupt_prefix_tail_and_proof_refusal() {
    let valid_segment = sparse::sparse_corpus(Family::SplitPos);
    let base_payload = sparse::sparse_payload_of(&valid_segment);
    // The literal framing is asserted before any mutation uses these offsets.
    sparse::assert_split_framing(
        &base_payload,
        &sparse::literal_split_framing(sparse::SPARSE_P),
    );
    assert_eq!(
        (
            sparse::SPARSE_DOC_START,
            sparse::SPARSE_FREQ_START,
            sparse::SPARSE_POS_START,
            sparse::SPARSE_DIRECTORY_START
        ),
        (56, 315, 572, 3137),
        "canonical stream starts"
    );

    struct FaultRow {
        label: &'static str,
        mutate: fn(&mut Vec<u8>),
        expected: ExpectedError,
    }

    let rows = [
        FaultRow {
            label: "K01 second doc delta becomes zero",
            mutate: |payload| payload[57] = 0,
            expected: ExpectedError::NonMonotone {
                previous: 1,
                next: 1,
            },
        },
        FaultRow {
            label: "K02 frequency at ordinal 255 becomes zero",
            mutate: |payload| payload[570] = 0,
            expected: ExpectedError::ZeroFrequency { doc_id: 766 },
        },
        FaultRow {
            label: "K03 first position length of ordinal 256 becomes zero",
            mutate: |payload| payload[3128] = 0,
            expected: ExpectedError::Corrupt {
                context: "postings",
                detail: "zero position length",
            },
        },
        FaultRow {
            label: "K04 header frequency total becomes 512",
            mutate: |payload| write_u64(payload, 24, 512),
            expected: ExpectedError::Corrupt {
                context: "split postings",
                detail: "frequency total mismatch",
            },
        },
        FaultRow {
            label: "K05 block 1 doc offset becomes 129",
            mutate: |payload| write_u64(payload, 3193, 129),
            expected: ExpectedError::Corrupt {
                context: "split postings",
                detail: "block doc offset mismatch",
            },
        },
        FaultRow {
            label: "K06 block 1 first doc id becomes 386",
            mutate: |payload| write_u64(payload, 3177, 386),
            expected: ExpectedError::Corrupt {
                context: "split postings",
                detail: "block first doc id mismatch",
            },
        },
    ];

    for row in &rows {
        let mut payload = base_payload.clone();
        (row.mutate)(&mut payload);
        assert_ne!(payload, base_payload, "{}: the mutation applies", row.label);
        let bad_bytes = sparse::rebuild_sparse_payload(&valid_segment, &payload);

        // 1. Ordinary warmup through the exact typed failure.
        {
            let (state, budget) = owner(bad_bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            let mut cursor = lean_cursor(&reader, &entry);
            assert_eq!(
                cursor.detail,
                DecodeDetail::DocFreq,
                "{}: ordinary",
                row.label
            );
            perf07b_observation::reset();
            let mut outcome = Ok(());
            loop {
                match cursor.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            assert_exact(outcome, &row.expected, row.label);
            assert_eq!(
                perf07b_observation::counts().inserted_keys,
                0,
                "{}: no fact publication",
                row.label
            );
            assert_eq!(
                reader.postings_validation_fifo(),
                None,
                "{}: no retained proof",
                row.label
            );
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0, "{}: released", row.label);
        }

        // 2. A fresh bad-owner cursor: the same typed error, zero jumps, no fact.
        {
            let (state, budget) = owner(bad_bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            let mut cursor = lean_cursor(&reader, &entry);
            let polls = PollCount::never();
            let (result, measured) = measure(&polls, || cursor.advance_with(u64::MAX, &polls));
            assert_exact(result, &row.expected, row.label);
            assert_eq!(
                (
                    measured.g.committed_jumps,
                    measured.g.skipped_physical_rows,
                    measured.g.seek_directory_probes
                ),
                (0, 0, 0),
                "{}: a corrupt owner never seeks",
                row.label
            );
            assert_eq!(measured.b.inserted_keys, 0, "{}: no publication", row.label);
            assert_eq!(reader.postings_validation_fifo(), None);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }

        // 3. A warm independent owner with matching geometry transfers nothing.
        {
            let (warm_state, warm_budget) = owner(valid_segment.clone());
            let warm_reader = SegmentReader::from_shared(Arc::clone(&warm_state));
            drain_ordinary(&warm_reader);
            assert!(warm_reader.postings_validation_fifo().is_some());
            let (state, budget) = owner(bad_bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            let mut cursor = lean_cursor(&reader, &entry);
            assert_eq!(
                cursor.detail,
                DecodeDetail::DocFreq,
                "{}: another owner's proof is not reused",
                row.label
            );
            let mut outcome = Ok(());
            loop {
                match cursor.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            assert_exact(outcome, &row.expected, row.label);
            drop(cursor);
            drop(reader);
            drop(state);
            drop(warm_reader);
            drop(warm_state);
            assert_eq!(budget.used(), 0);
            assert_eq!(warm_budget.used(), 0);
        }

        // 4. Recover on a fresh valid owner with the full literal result.
        {
            let (state, budget) = owner(valid_segment.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            drain_ordinary(&reader);
            let mut cursor = lean_cursor(&reader, &entry);
            let polls = PollCount::never();
            let (result, measured) = measure(&polls, || cursor.advance_with(769, &polls));
            assert_eq!(
                result
                    .expect("valid decode")
                    .map(|pair| (pair.doc_id, pair.freq)),
                Some((769, 2)),
                "{}: valid recovery",
                row.label
            );
            assert_eq!(measured.g.committed_jumps, 1, "{}: real jump", row.label);
            assert_eq!(measured.g.skipped_physical_rows, 256);
            let polls = PollCount::never();
            let (eof, _) = measure(&polls, || cursor.next_with(&polls));
            assert_eq!(eof.expect("valid EOF"), None, "{}: valid EOF", row.label);
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }
    }

    // K03 with an early target: an ordinary cursor may answer before it reaches
    // the corrupt tail, and it must acquire no authority from that.
    {
        let mut payload = base_payload.clone();
        payload[3128] = 0;
        let bad_bytes = sparse::rebuild_sparse_payload(&valid_segment, &payload);
        let (state, budget) = owner(bad_bytes);
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        let polls = PollCount::never();
        let (result, measured) = measure(&polls, || cursor.advance_with(385, &polls));
        assert_eq!(
            result.expect("early valid pair").map(|pair| pair.doc_id),
            Some(385),
            "an early target returns a genuinely valid pair"
        );
        assert_eq!(
            (
                measured.g.committed_jumps,
                measured.g.seek_directory_probes,
                measured.b.inserted_keys
            ),
            (0, 0, 0),
            "an early pair acquires no skip authority"
        );
        let mut tail = Ok(());
        loop {
            match cursor.next() {
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(error) => {
                    tail = Err(error);
                    break;
                }
            }
        }
        assert_exact(
            tail,
            &ExpectedError::Corrupt {
                context: "postings",
                detail: "zero position length",
            },
            "K03 early-target tail",
        );
        drop(cursor);
        let fresh = lean_cursor(&reader, &entry);
        assert_eq!(
            fresh.detail,
            DecodeDetail::DocFreq,
            "a corrupt tail never certifies a later conversion"
        );
        drop(fresh);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // The frequency-mismatch check survives full and forced-ordinary traversals.
    {
        let mut payload = base_payload.clone();
        write_u64(&mut payload, 24, 512);
        let bad_bytes = sparse::rebuild_sparse_payload(&valid_segment, &payload);
        let expected = ExpectedError::Corrupt {
            context: "split postings",
            detail: "frequency total mismatch",
        };
        // Full traversal.
        {
            let (state, budget) = owner(bad_bytes.clone());
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            let mut full = reader.postings_for_entry(&entry).expect("open full");
            let mut outcome = Ok(());
            loop {
                match full.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            assert_exact(outcome, &expected, "K04 full traversal");
            drop(full);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }
        // Forced ordinary doc/frequency traversal.
        {
            let (state, budget) = owner(bad_bytes);
            let reader = SegmentReader::from_shared(Arc::clone(&state));
            let entry = tag_entry(&reader);
            let guard = perf07b_observation::ForceValidationGuard::arm();
            let mut cursor = lean_cursor(&reader, &entry);
            drop(guard);
            assert_eq!(
                cursor.detail,
                DecodeDetail::DocFreq,
                "forced ordinary detail"
            );
            let mut outcome = Ok(());
            loop {
                match cursor.next() {
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            assert_exact(outcome, &expected, "K04 forced ordinary");
            drop(cursor);
            drop(reader);
            drop(state);
            assert_eq!(budget.used(), 0);
        }
    }

    // A certified split cursor that never actually jumped keeps the comparison.
    {
        let (state, budget) = owner(valid_segment.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        drain_ordinary(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        assert_eq!(cursor.detail, DecodeDetail::CertifiedDocFreq);
        // Target 0 selects no floor block, so this is a certified sequential read.
        assert_eq!(
            cursor
                .advance(0)
                .expect("first pair")
                .map(|pair| pair.doc_id),
            Some(1)
        );
        assert_eq!((split_state(&cursor).0, split_state(&cursor).1), (1, false));
        while cursor.next().expect("sequential").is_some() {}
        assert_eq!(
            split_state(&cursor),
            (513, false),
            "a certified non-skipping traversal compares the full observed sum"
        );
        drop(cursor);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    eprintln!(
        "PERF07G S05 faults={} early=1 full=1 forced=1 control=1",
        rows.len()
    );
}

// S06 — exact cancellation, unwind and forward-only retry.
#[test]
fn perf07g_s06_cancellation_unwind_and_resume() {
    let bytes = sparse::sparse_corpus(Family::SplitPos);

    // Establish independent healthy counts before any refusal arm. Each target
    // gets a fresh certified cursor; no failed cursor supplies this baseline.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        for (target, expected, rows, skipped, expected_polls, finishes) in [
            (769, Some((769, 2)), 1, 256, 1, 0),
            (770, None, 1, 256, 2, 1),
            (767, Some((769, 2)), 129, 128, 129, 0),
        ] {
            let mut cursor = lean_cursor(&reader, &entry);
            assert_eq!(cursor.detail, DecodeDetail::CertifiedDocFreq);
            let polls = PollCount::never();
            let (result, measured) = measure(&polls, || cursor.advance_with(target, &polls));
            assert_eq!(
                result
                    .expect("healthy baseline")
                    .map(|pair| (pair.doc_id, pair.freq)),
                expected,
                "healthy target {target}: literal result"
            );
            assert_eq!(
                (
                    measured.g.successful_pairs,
                    measured.g.doc_id_calls,
                    measured.e.1,
                ),
                (rows, rows, rows),
                "healthy target {target}: exact decoder work"
            );
            assert_eq!(
                measured.polls, expected_polls,
                "healthy target {target}: exact polls"
            );
            assert_eq!(
                (
                    measured.g.seek_directory_probes,
                    measured.g.committed_jumps,
                    measured.g.skipped_physical_rows,
                    measured.g.terminal_finishes,
                ),
                (2, 1, skipped, finishes),
                "healthy target {target}: exact seek and terminal work"
            );
            assert_eq!(
                measured.e.0, 0,
                "healthy target {target}: no document-only varints"
            );
            assert_eq!(
                (measured.b.position_varints, measured.b.position_bytes),
                (0, 0),
                "healthy target {target}: captured positional proof"
            );
            assert_eq!(
                measured.decode,
                (0, 0),
                "healthy target {target}: no materialization"
            );
            assert_no_cache_activity(&measured, "healthy seek baseline");
        }
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0, "healthy baseline owner released");
    }

    // Arm 1-2: cancelled before any planning, then a sequential retry.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        let cancel = PollCount::cancelling_at(1);
        let (result, measured) = measure(&cancel, || cursor.advance_with(769, &cancel));
        assert!(
            matches!(result, Err(SegmentError::Cancelled)),
            "cancel at 1"
        );
        assert_eq!(measured.polls, 1, "cancel at 1: exactly one poll");
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows,
                measured.g.successful_pairs
            ),
            (0, 0, 0, 0),
            "cancel at 1: no probe, jump or decode"
        );
        assert_eq!(cursor.inner.docs_read, 0, "cancel at 1: no row consumed");
        assert!(cursor.current.is_none(), "cancel at 1: no current pair");
        assert!(
            !cursor.inner.validation_clean,
            "cancel at 1: the history is unclean"
        );

        let polls = PollCount::never();
        let (retry, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            retry.expect("retry").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2)),
            "the retry is sequential"
        );
        assert_eq!(measured.g.successful_pairs, sparse::SPARSE_P);
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (0, 0),
            "an interrupted history never jumps"
        );
        assert_eq!(
            measured.b.position_varints, 0,
            "the frozen certified detail still omits positions"
        );
        assert_eq!(
            measured.polls,
            sparse::SPARSE_P,
            "sequential retry poll count"
        );
        drop(cursor);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // Arm 3-6: a jump commits, the terminal read cancels, then EOF succeeds.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        let cancel = PollCount::cancelling_at(2);
        let (result, measured) = measure(&cancel, || cursor.advance_with(770, &cancel));
        assert!(
            matches!(result, Err(SegmentError::Cancelled)),
            "cancel at 2"
        );
        assert_eq!(
            (
                measured.polls,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows
            ),
            (2, 1, 256),
            "cancel at 2: one jump then a cancelled terminal read"
        );
        assert_eq!(measured.g.successful_pairs, 1, "one decoded row");
        assert_eq!(
            cursor.inner.docs_read, 257,
            "docs_read after the cancelled EOF"
        );
        assert_eq!(
            cursor.current,
            Some(DocFreqPosting {
                doc_id: 769,
                freq: 2
            }),
            "the cancelled read keeps the last decoded pair"
        );
        assert!(split_state(&cursor).1, "the committed jump flag remains");
        assert!(!cursor.inner.validation_clean, "the history is unclean");

        let (cached, measured) = measure(&PollCount::never(), || {
            cursor.advance_with(769, &PanicCancel)
        });
        assert_eq!(
            cached.expect("cached"),
            Some(DocFreqPosting {
                doc_id: 769,
                freq: 2
            })
        );
        assert_eq!(measured.polls, 0, "the cached pair needs no poll");

        let polls = PollCount::never();
        let (eof, measured) = measure(&polls, || cursor.advance_with(770, &polls));
        assert_eq!(eof.expect("terminal success"), None, "EOF");
        assert_eq!(measured.polls, 1, "one EOF poll");
        assert!(cursor.current.is_none(), "EOF clears the current pair");
        assert_eq!(
            split_state(&cursor),
            (2, true),
            "the captured proof still permits the terminal sum reuse"
        );

        let polls = PollCount::never();
        let (after, measured) = measure(&polls, || cursor.advance_with(0, &polls));
        assert_eq!(after.expect("EOF"), None, "no cached resurrection");
        assert_eq!(measured.polls, 1, "one EOF poll and no cached pair");
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.doc_id_calls),
            (0, 0)
        );
        drop(cursor);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // Arms 7-9: partial-decode cancellation boundaries.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);

        // cancel at 2: one decoded row after the jump, then the retry.
        let mut cursor = lean_cursor(&reader, &entry);
        let cancel = PollCount::cancelling_at(2);
        let (result, measured) = measure(&cancel, || cursor.advance_with(767, &cancel));
        assert!(matches!(result, Err(SegmentError::Cancelled)));
        assert_eq!(measured.polls, 2, "cancel at 2: exact poll boundary");
        assert_eq!(
            (
                measured.g.successful_pairs,
                measured.g.seek_directory_probes
            ),
            (1, 2)
        );
        assert_eq!(measured.g.skipped_physical_rows, 128, "skip 128");
        assert_eq!(cursor.inner.docs_read, 129, "docs_read 129");
        assert_eq!(
            cursor.current,
            Some(DocFreqPosting {
                doc_id: 385,
                freq: 3
            })
        );
        let polls = PollCount::never();
        let (retry, measured) = measure(&polls, || cursor.advance_with(767, &polls));
        assert_eq!(
            retry.expect("retry").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2)),
            "the retry finishes sequentially"
        );
        assert_eq!(measured.g.successful_pairs, 128, "the retry reads 128 rows");
        assert_eq!(
            measured.polls, 128,
            "the retry polls once per remaining row"
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows,
            ),
            (0, 0, 0),
            "the retry never jumps"
        );
        drop(cursor);

        // cancel at 129: 128 decoded rows, then the retry reads one row.
        let mut cursor = lean_cursor(&reader, &entry);
        let cancel = PollCount::cancelling_at(129);
        let (result, measured) = measure(&cancel, || cursor.advance_with(767, &cancel));
        assert!(matches!(result, Err(SegmentError::Cancelled)));
        assert_eq!(measured.polls, 129, "cancel at 129: exact poll boundary");
        assert_eq!(measured.g.successful_pairs, 128, "128 decoded rows");
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (2, 1),
            "cancel at 129: one prepared jump before sequential decoding"
        );
        assert_eq!(cursor.inner.docs_read, 256, "docs_read 256");
        assert_eq!(
            cursor.current,
            Some(DocFreqPosting {
                doc_id: 766,
                freq: 1
            }),
            "the last decoded row is 766"
        );
        assert_eq!(measured.g.skipped_physical_rows, 128);
        let polls = PollCount::never();
        let (retry, measured) = measure(&polls, || cursor.advance_with(767, &polls));
        assert_eq!(
            retry.expect("retry").map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2)),
            "the retry reads the final row"
        );
        assert_eq!(measured.g.successful_pairs, 1, "exactly one remaining row");
        assert_eq!(
            measured.polls, 1,
            "the retry polls for the one remaining row"
        );
        assert_eq!(
            (
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.skipped_physical_rows,
            ),
            (0, 0, 0),
            "the one-row retry remains sequential"
        );
        drop(cursor);

        // cancel at 130: the refusal never fires.
        let mut cursor = lean_cursor(&reader, &entry);
        let cancel = PollCount::cancelling_at(130);
        let (result, measured) = measure(&cancel, || cursor.advance_with(767, &cancel));
        assert_eq!(
            result
                .expect("healthy")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2)),
            "cancel at 130 never fires"
        );
        assert_eq!(measured.polls, 129, "129 healthy polls");
        assert_eq!(measured.g.successful_pairs, 129, "129 decoded rows");
        assert_eq!(measured.g.skipped_physical_rows, 128);
        drop(cursor);

        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    // Unwind: an armed read-body panic leaves the cursor exactly where it was.
    {
        let (state, budget) = owner(bytes.clone());
        let reader = SegmentReader::from_shared(Arc::clone(&state));
        let entry = tag_entry(&reader);
        warm_owner(&reader);
        let mut cursor = lean_cursor(&reader, &entry);
        assert_eq!(
            cursor.next().expect("first pair"),
            Some(DocFreqPosting { doc_id: 1, freq: 1 })
        );
        let docs_position = match &cursor.inner.streams {
            PostingStreams::Split(split) => split.docs.position(),
            _ => panic!("split framing"),
        };
        let guard = perf07b_observation::FaultGuard::panic_before_read_body();
        let polls = PollCount::never();
        let (unwind, measured) = measure(&polls, || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                cursor.advance_with(769, &polls)
            }))
        });
        drop(guard);
        assert!(unwind.is_err(), "the injected panic unwinds");
        assert_eq!(
            (
                measured.polls,
                measured.g.seek_directory_probes,
                measured.g.committed_jumps,
                measured.g.successful_pairs
            ),
            (0, 0, 0, 0),
            "the unwound read performed no poll, probe, jump or decode"
        );
        assert_eq!(
            cursor.current,
            Some(DocFreqPosting { doc_id: 1, freq: 1 }),
            "the prior current pair is unchanged"
        );
        assert_eq!(cursor.inner.docs_read, 1, "docs_read unchanged");
        assert_eq!(
            match &cursor.inner.streams {
                PostingStreams::Split(split) => split.docs.position(),
                _ => panic!("split framing"),
            },
            docs_position,
            "the stream position is unchanged"
        );
        assert!(!cursor.inner.validation_clean, "the history is unclean");
        // Sequential continuation on the same cursor.
        let polls = PollCount::never();
        let (resumed, measured) = measure(&polls, || cursor.advance_with(769, &polls));
        assert_eq!(
            resumed
                .expect("sequential resume")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (0, 0),
            "an unwound history never jumps"
        );
        drop(cursor);
        // A fresh same-owner certified cursor proves normal jump recovery.
        let mut fresh = lean_cursor(&reader, &entry);
        assert_eq!(fresh.detail, DecodeDetail::CertifiedDocFreq);
        let polls = PollCount::never();
        let (recovered, measured) = measure(&polls, || fresh.advance_with(769, &polls));
        assert_eq!(
            recovered
                .expect("recovered")
                .map(|pair| (pair.doc_id, pair.freq)),
            Some((769, 2))
        );
        assert_eq!(
            (measured.g.seek_directory_probes, measured.g.committed_jumps),
            (2, 1),
            "a fresh certified cursor jumps normally"
        );
        drop(fresh);
        drop(reader);
        drop(state);
        assert_eq!(budget.used(), 0);
    }

    eprintln!("PERF07G S06 arms=9 unwind=1");
}
