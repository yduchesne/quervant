//! Positional postings: encoding, lazy bounded reader, `next`/`advance` (F05).
//!
//! Layout per posting block (interleaved per document):
//! `occurrence_kind:u8`, `posting_doc_count:u64`, `freq_total:u64`, then for
//! each document: doc-id delta varint (first absolute), frequency varint, and
//! `freq` occurrence records when positional.

use super::error::{SegmentError, SegmentResult};
use super::format::{ByteReader, ByteWriter, reserve_exact_vec};
use super::limits::SegmentLimits;
use super::metadata::{
    MetadataBudget, MetadataMeter, MetadataReservation, capacity_bytes, element_bytes,
};
use crate::analysis::{Cancellation, NeverCancel};
use std::sync::{Arc, Mutex};

/// Fixed number of retained postings-validation identities per verified owner.
///
/// This is a deterministic bounded first implementation, not a measured optimum:
/// lookup scans at most this many keys and never scales with dictionary
/// cardinality or allocates.
const POSTINGS_VALIDATION_SLOTS: usize = 64;

/// Postings carry doc ids and frequencies only.
pub const OCCURRENCE_DOC_ONLY: u8 = 0;
/// Postings carry positional records.
pub const OCCURRENCE_POSITIONAL: u8 = 1;

/// Split payload version (PERF-06-A3). Exactly one version exists.
const SPLIT_PAYLOAD_VERSION: u8 = 1;
/// Split doc-only occurrence marker.
const SPLIT_OCCURRENCE_DOC_ONLY: u8 = 2;
/// Split positional occurrence marker.
const SPLIT_OCCURRENCE_POSITIONAL: u8 = 3;
/// Fixed documents per split-postings block directory entry.
const SPLIT_BLOCK_DOCS: u32 = 128;
/// Fixed documents per block as a `u64` for ordinal arithmetic.
const SPLIT_BLOCK_DOCS_U64: u64 = SPLIT_BLOCK_DOCS as u64;
/// Exact byte length of the split per-term header.
const SPLIT_HEADER_BYTES: usize = 56;
/// Exact byte length of one split block-directory entry.
const SPLIT_DIRECTORY_ENTRY_BYTES: usize = 40;
/// Bounded error context for every split-postings structural failure.
const SPLIT_CONTEXT: &str = "split postings";

/// Adaptive compact payload version (PERF-06-A5). Exactly one version exists.
const ADAPTIVE_PAYLOAD_VERSION: u8 = 1;
/// Compact singleton doc-only marker.
const COMPACT_SINGLETON_DOC_ONLY: u8 = 4;
/// Compact singleton positional marker.
const COMPACT_SINGLETON_POSITIONAL: u8 = 5;
/// Compact short (2..=128 documents) doc-only marker.
const COMPACT_SHORT_DOC_ONLY: u8 = 6;
/// Compact short (2..=128 documents) positional marker.
const COMPACT_SHORT_POSITIONAL: u8 = 7;
/// Largest posting count encoded by the compact representation.
const ADAPTIVE_COMPACT_MAX_DOCS: u64 = 128;
/// Fixed payload version selector width plus the version byte itself.
const ADAPTIVE_MARKER_VERSION_BYTES: u64 = 2;
/// Bounded error context for every adaptive-postings structural failure.
const ADAPTIVE_CONTEXT: &str = "adaptive postings";

/// A typed adaptive-postings corruption with a fixed, bounded detail string.
fn adaptive_corrupt(detail: &'static str) -> SegmentError {
    SegmentError::Corrupt {
        context: ADAPTIVE_CONTEXT,
        detail: detail.to_owned(),
    }
}

/// A typed split-postings corruption with a fixed, bounded detail string.
fn split_corrupt(detail: &'static str) -> SegmentError {
    SegmentError::Corrupt {
        context: SPLIT_CONTEXT,
        detail: detail.to_owned(),
    }
}

/// One token occurrence within a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occurrence {
    /// Absolute position within the field.
    pub position: u64,
    /// Number of positions spanned (>= 1).
    pub position_length: u64,
    /// Index of the source field value.
    pub value_index: u64,
    /// Original-source start byte offset within the value.
    pub start_offset: u64,
    /// Original-source end byte offset within the value (exclusive).
    pub end_offset: u64,
}

/// One document's postings for a term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posting {
    /// Physical doc id.
    pub doc_id: u64,
    /// Term frequency in the document.
    pub freq: u64,
    /// Positional occurrences (empty for doc-only postings).
    pub occurrences: Vec<Occurrence>,
}

/// One term's accumulated postings before encoding, selected by the field's
/// declared capability.
///
/// This is a closed representation shared by the segment builder and compaction:
/// a document-only field never materializes a [`Posting`] (and therefore never a
/// placeholder frequency or an occurrence vector), while frequency and positional
/// fields keep the historical representation.
pub(crate) enum TermPostingsBuffer {
    /// True document-ID-only accumulation.
    Docs(Vec<u64>),
    /// Frequency and (optionally) positional accumulation.
    WithFreqs(Vec<Posting>),
}

impl TermPostingsBuffer {
    /// Number of retained postings (documents), never a token sum.
    pub(crate) fn doc_count(&self) -> u64 {
        match self {
            Self::Docs(doc_ids) => doc_ids.len() as u64,
            Self::WithFreqs(postings) => postings.len() as u64,
        }
    }
}

/// One validated true document-ID-only posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocIdPosting {
    /// Physical doc id.
    pub doc_id: u64,
}

/// A borrowed document-ID cursor over one term's postings.
///
/// Every declared capability is supported: a `Docs` field is decoded by the
/// document-only codec, while `DocsAndFreqs` and `Positions` fields are read
/// through their existing checked doc/frequency accessor and their real
/// frequency is discarded. No frequency or position is ever fabricated.
#[derive(Debug)]
pub struct DocIdPostingsReader<'a> {
    inner: DocIdInner<'a>,
    current: Option<u64>,
}

#[derive(Debug)]
enum DocIdInner<'a> {
    Docs(super::docs_postings::DocIdPostingsDecoder<'a>),
    Freqs(DocFreqPostingsReader<'a>),
}

impl<'a> DocIdPostingsReader<'a> {
    /// Wrap the true document-only decoder.
    pub(super) fn from_docs(decoder: super::docs_postings::DocIdPostingsDecoder<'a>) -> Self {
        Self {
            inner: DocIdInner::Docs(decoder),
            current: None,
        }
    }

    /// Wrap an already-opened full postings cursor through exactly one
    /// doc/frequency conversion.
    pub(super) fn from_full(reader: PostingsReader<'a>) -> Self {
        Self {
            inner: DocIdInner::Freqs(reader.into_doc_freq()),
            current: None,
        }
    }

    /// Number of documents containing the term.
    #[must_use]
    pub const fn posting_doc_count(&self) -> u64 {
        match &self.inner {
            DocIdInner::Docs(decoder) => decoder.posting_doc_count(),
            DocIdInner::Freqs(reader) => reader.posting_doc_count(),
        }
    }

    /// Return the next document id in ascending order.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> SegmentResult<Option<DocIdPosting>> {
        self.next_with(&NeverCancel)
    }

    /// Return the next document id, polling `cancel` at each posting boundary.
    pub fn next_with(&mut self, cancel: &dyn Cancellation) -> SegmentResult<Option<DocIdPosting>> {
        let result = match &mut self.inner {
            DocIdInner::Docs(decoder) => decoder
                .next_with(cancel)
                .map(|decoded| decoded.map(|doc_id| DocIdPosting { doc_id })),
            DocIdInner::Freqs(reader) => reader.next_with(cancel).map(|decoded| {
                decoded.map(|posting| DocIdPosting {
                    doc_id: posting.doc_id,
                })
            }),
        };
        match result {
            Ok(Some(posting)) => {
                self.current = Some(posting.doc_id);
                Ok(Some(posting))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                // A cached successful id may never escape after a
                // non-cancellation failure.
                if !matches!(error, SegmentError::Cancelled) {
                    self.current = None;
                }
                Err(error)
            }
        }
    }

    /// Advance to the first posting with `doc_id >= target`.
    ///
    /// Forward-only: a target at or below the cached current id returns that
    /// posting without an extra poll or decode.
    pub fn advance(&mut self, target: u64) -> SegmentResult<Option<DocIdPosting>> {
        self.advance_with(target, &NeverCancel)
    }

    /// Advance with cooperative cancellation polling.
    pub fn advance_with(
        &mut self,
        target: u64,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<DocIdPosting>> {
        if let Some(current) = self.current {
            if target <= current {
                return Ok(Some(DocIdPosting { doc_id: current }));
            }
        }
        let result = self.advance_loop(target, cancel);
        if let Err(error) = &result {
            // A cached successful id may never escape after a non-cancellation
            // failure.
            if !matches!(error, SegmentError::Cancelled) {
                self.current = None;
            }
        }
        result
    }

    fn advance_loop(
        &mut self,
        target: u64,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<DocIdPosting>> {
        loop {
            match self.next_with(cancel)? {
                Some(posting) if posting.doc_id >= target => return Ok(Some(posting)),
                Some(_) => continue,
                None => return Ok(None),
            }
        }
    }
}

/// An already validated physical posting's identity and frequency.
///
/// Produced by [`DocFreqPostingsReader`] without materializing occurrences.
/// Positional fields are validated by the ordinary traversal or by a retained
/// completed validation of the same immutable extent in the same verified owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocFreqPosting {
    /// Physical doc id.
    pub doc_id: u64,
    /// Term frequency in the document.
    pub freq: u64,
}

/// Owns one existing postings cursor in validated doc/freq-only mode.
///
/// Created by [`PostingsReader::into_doc_freq`]; the original cursor is consumed
/// so a single hande can never mix full and lean decoding.
#[derive(Debug)]
pub struct DocFreqPostingsReader<'a> {
    inner: PostingsReader<'a>,
    /// Frozen at conversion; never re-evaluated per posting.
    detail: DecodeDetail,
    /// Lean cached current pair (PERF-07-G); maintained by this cursor only.
    ///
    /// Independent of the full reader's positional `current` field, which this
    /// cursor never populates. It exists so [`DocFreqPostingsReader::advance`]
    /// can answer a target at or below the last decoded id with zero work.
    current: Option<DocFreqPosting>,
}

/// Validated source shape shared by both encoders.
struct PostingsSource {
    positional: bool,
    posting_doc_count: u64,
    freq_total: u64,
    /// Compact stream lengths measured during the same validation walk.
    ///
    /// `None` when the caller's const parameter disabled measurement (the legacy
    /// and split encoders never pay for compact arithmetic).
    compact_lengths: Option<CompactLengths>,
}

/// Compact document/frequency/positional stream lengths in bytes.
#[derive(Clone, Copy, Default)]
struct CompactLengths {
    docs: u64,
    freqs: u64,
    positions: u64,
}

/// Canonical LEB128 width of `value` in bytes.
///
/// The `| 1` makes zero one byte wide. This helper only *sizes* a value;
/// `ByteWriter::varint` remains the sole production emitter.
pub(super) fn compact_varint_len(value: u64) -> u64 {
    #[cfg(test)]
    encode_observation::record_width_call();
    u64::from((u64::BITS - (value | 1).leading_zeros()).div_ceil(7))
}

/// Sum the compact header and measured stream lengths with checked arithmetic.
fn compact_total_len(header_len: u64, lengths: CompactLengths) -> SegmentResult<u64> {
    let mut total = header_len;
    for part in [lengths.docs, lengths.freqs, lengths.positions] {
        total = total
            .checked_add(part)
            .ok_or_else(|| adaptive_corrupt("length overflow"))?;
    }
    Ok(total)
}

/// Add a measured width, remembering (not yet reporting) arithmetic overflow.
fn accumulate_width(accumulator: &mut u64, width: u64, overflow: &mut bool) {
    match accumulator.checked_add(width) {
        Some(next) => *accumulator = next,
        None => *overflow = true,
    }
}

/// The single source-data validator used by the legacy, split and adaptive
/// encoders.
///
/// Validation order is the historical per-posting order, so legacy error values
/// are preserved exactly. Invalid source data is never sorted or repaired.
/// `MEASURE_COMPACT` fuses compact stream-length accounting into the same walk:
/// it adds no traversal, no allocation and no work to the `false` specialization.
fn validate_source_postings<const MEASURE_COMPACT: bool>(
    segment_doc_count: u64,
    postings: &[Posting],
    limits: &SegmentLimits,
) -> SegmentResult<PostingsSource> {
    #[cfg(test)]
    encode_observation::record_validation_call();
    if MEASURE_COMPACT {
        #[cfg(test)]
        encode_observation::record_compact_validation_call();
    }
    let positional = postings
        .iter()
        .any(|posting| !posting.occurrences.is_empty());
    let posting_doc_count = postings.len() as u64;
    if posting_doc_count > limits.max_postings_per_term() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.max_postings_per_term(),
            requested: posting_doc_count,
        });
    }
    if posting_doc_count == 0 {
        return Err(SegmentError::Corrupt {
            context: "postings",
            detail: "empty term postings".to_owned(),
        });
    }
    if posting_doc_count > segment_doc_count {
        return Err(SegmentError::Corrupt {
            context: "postings",
            detail: "posting count exceeds segment doc count".to_owned(),
        });
    }
    let freq_total: u64 = postings
        .iter()
        .try_fold(0u64, |acc, posting| acc.checked_add(posting.freq))
        .ok_or_else(|| SegmentError::Corrupt {
            context: "postings",
            detail: "frequency total overflow".to_owned(),
        })?;

    let mut measurement = CompactLengths::default();
    let mut measurement_overflow = false;
    let mut previous_doc: Option<u64> = None;
    for posting in postings {
        if posting.doc_id >= segment_doc_count {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "doc id out of range".to_owned(),
            });
        }
        if posting.freq == 0 {
            return Err(SegmentError::ZeroFrequency {
                doc_id: posting.doc_id,
            });
        }
        if let Some(previous) = previous_doc {
            if posting.doc_id <= previous {
                return Err(SegmentError::NonMonotoneDocId {
                    previous,
                    next: posting.doc_id,
                });
            }
        }
        if positional && posting.freq != posting.occurrences.len() as u64 {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "frequency does not match occurrence count".to_owned(),
            });
        }
        if MEASURE_COMPACT {
            let doc_width = match previous_doc {
                None => posting.doc_id,
                Some(previous) => posting.doc_id - previous,
            };
            accumulate_width(
                &mut measurement.docs,
                compact_varint_len(doc_width),
                &mut measurement_overflow,
            );
            accumulate_width(
                &mut measurement.freqs,
                compact_varint_len(posting.freq),
                &mut measurement_overflow,
            );
        }
        if positional {
            let mut previous_position: Option<u64> = None;
            let mut previous_value_index = 0u64;
            for occurrence in &posting.occurrences {
                if occurrence.position_length == 0 {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "zero position length".to_owned(),
                    });
                }
                if occurrence.start_offset > occurrence.end_offset {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "start offset exceeds end offset".to_owned(),
                    });
                }
                if occurrence.value_index < previous_value_index {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "value index decreased".to_owned(),
                    });
                }
                previous_value_index = occurrence.value_index;
                if let Some(previous) = previous_position {
                    if occurrence.position <= previous {
                        return Err(SegmentError::NonMonotonePosition {
                            doc_id: posting.doc_id,
                        });
                    }
                }
                if MEASURE_COMPACT {
                    let position_delta = match previous_position {
                        None => occurrence.position,
                        Some(previous) => occurrence.position - previous,
                    };
                    for width in [
                        compact_varint_len(position_delta),
                        compact_varint_len(occurrence.position_length),
                        compact_varint_len(occurrence.value_index),
                        compact_varint_len(occurrence.start_offset),
                        compact_varint_len(occurrence.end_offset),
                    ] {
                        accumulate_width(
                            &mut measurement.positions,
                            width,
                            &mut measurement_overflow,
                        );
                    }
                }
                previous_position = Some(occurrence.position);
            }
        }
        previous_doc = Some(posting.doc_id);
    }

    if measurement_overflow {
        return Err(adaptive_corrupt("length overflow"));
    }
    Ok(PostingsSource {
        positional,
        posting_doc_count,
        freq_total,
        compact_lengths: if MEASURE_COMPACT {
            Some(measurement)
        } else {
            None
        },
    })
}

/// Encode one term's posting block.
///
/// `segment_doc_count` is the container's document count, used to reject
/// out-of-range doc ids. It is distinct from `posting_doc_count`, the number of
/// documents containing this term.
pub fn encode_postings_block(
    segment_doc_count: u64,
    postings: &[Posting],
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>> {
    let source = validate_source_postings::<false>(segment_doc_count, postings, limits)?;
    let positional = source.positional;
    let posting_doc_count = source.posting_doc_count;
    let freq_total = source.freq_total;

    let mut writer = ByteWriter::new();
    writer.u8(if positional {
        OCCURRENCE_POSITIONAL
    } else {
        OCCURRENCE_DOC_ONLY
    });
    writer.u64(posting_doc_count);
    writer.u64(freq_total);

    let mut previous_doc: Option<u64> = None;
    for posting in postings {
        let delta = match previous_doc {
            None => posting.doc_id,
            Some(previous) => posting.doc_id - previous,
        };
        writer.varint(delta);
        writer.varint(posting.freq);
        if positional {
            let mut previous_position: Option<u64> = None;
            for occurrence in &posting.occurrences {
                let position_delta = match previous_position {
                    None => occurrence.position,
                    Some(previous) => occurrence.position - previous,
                };
                writer.varint(position_delta);
                writer.varint(occurrence.position_length);
                writer.varint(occurrence.value_index);
                writer.varint(occurrence.start_offset);
                writer.varint(occurrence.end_offset);
                previous_position = Some(occurrence.position);
            }
        }
        previous_doc = Some(posting.doc_id);
    }
    Ok(writer.into_vec())
}

/// Encode one term's versioned split postings payload (PERF-06-A3 v1).
///
/// Layout: a fixed 56-byte header, the document-id stream, the frequency
/// stream, the positional stream and finally one 40-byte directory entry per
/// 128 documents. The document stream encodes an absolute id at each block
/// start and a strictly positive delta otherwise. Positional history resets at
/// every posting, never at a block boundary.
pub fn encode_split_postings_block(
    segment_doc_count: u64,
    postings: &[Posting],
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>> {
    let source = validate_source_postings::<false>(segment_doc_count, postings, limits)?;
    let block_count_value = source.posting_doc_count.div_ceil(SPLIT_BLOCK_DOCS_U64);
    let block_count =
        u32::try_from(block_count_value).map_err(|_| SegmentError::LimitExceeded {
            limit: u64::from(u32::MAX),
            requested: block_count_value,
        })?;

    let mut doc_stream = ByteWriter::new();
    let mut freq_stream = ByteWriter::new();
    let mut pos_stream = ByteWriter::new();
    let mut directory = ByteWriter::new();

    for (index, posting) in postings.iter().enumerate() {
        let ordinal = index as u64;
        if ordinal % SPLIT_BLOCK_DOCS_U64 == 0 {
            directory.u64(posting.doc_id);
            directory.u64(ordinal);
            directory.u64(doc_stream.len() as u64);
            directory.u64(freq_stream.len() as u64);
            directory.u64(pos_stream.len() as u64);
            doc_stream.varint(posting.doc_id);
        } else {
            // Strictly positive: source validation proved a strict increase.
            doc_stream.varint(posting.doc_id - postings[index - 1].doc_id);
        }
        freq_stream.varint(posting.freq);
        if source.positional {
            let mut previous_position: Option<u64> = None;
            for occurrence in &posting.occurrences {
                let position_delta = match previous_position {
                    None => occurrence.position,
                    Some(previous) => occurrence.position - previous,
                };
                pos_stream.varint(position_delta);
                pos_stream.varint(occurrence.position_length);
                pos_stream.varint(occurrence.value_index);
                pos_stream.varint(occurrence.start_offset);
                pos_stream.varint(occurrence.end_offset);
                previous_position = Some(occurrence.position);
            }
        }
    }

    let doc_len = doc_stream.len() as u64;
    let freq_len = freq_stream.len() as u64;
    let pos_len = pos_stream.len() as u64;
    let directory_len = u64::from(block_count)
        .checked_mul(SPLIT_DIRECTORY_ENTRY_BYTES as u64)
        .ok_or_else(|| split_corrupt("length overflow"))?;
    let mut total = SPLIT_HEADER_BYTES as u64;
    for part in [doc_len, freq_len, pos_len, directory_len] {
        total = total
            .checked_add(part)
            .ok_or_else(|| split_corrupt("length overflow"))?;
    }
    if total > limits.max_single_allocation() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total,
        });
    }
    let total = usize::try_from(total).map_err(|_| SegmentError::LimitExceeded {
        limit: limits.max_single_allocation(),
        requested: total,
    })?;

    let mut header = ByteWriter::new();
    header.u8(if source.positional {
        SPLIT_OCCURRENCE_POSITIONAL
    } else {
        SPLIT_OCCURRENCE_DOC_ONLY
    });
    header.u8(SPLIT_PAYLOAD_VERSION);
    header.u16(0);
    header.u32(SPLIT_BLOCK_DOCS);
    header.u32(block_count);
    header.u32(0);
    header.u64(source.posting_doc_count);
    header.u64(source.freq_total);
    header.u64(doc_len);
    header.u64(freq_len);
    header.u64(pos_len);
    debug_assert_eq!(header.len(), SPLIT_HEADER_BYTES);

    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(total)
        .map_err(|_| SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total as u64,
        })?;
    out.extend_from_slice(header.as_slice());
    out.extend_from_slice(doc_stream.as_slice());
    out.extend_from_slice(freq_stream.as_slice());
    out.extend_from_slice(pos_stream.as_slice());
    out.extend_from_slice(directory.as_slice());
    debug_assert_eq!(out.len(), total);
    Ok(out)
}

/// Encode one term's posting block with the adaptive postings family
/// (PERF-06-A5 v1).
///
/// Lists of 1-128 documents use the compact framed representation; longer
/// lists delegate to [`encode_split_postings_block`] before any compact
/// validation, sizing or allocation, so their bytes stay identical to A3.
///
/// The compact path validates the source once while fusing stream-length
/// measurement into the same walk, then admits and reserves exactly one output
/// buffer and emits the three streams into it. No scratch stream buffers, no
/// occurrence traversal solely for sizing and no capacity growth are involved.
pub fn encode_adaptive_postings_block(
    segment_doc_count: u64,
    postings: &[Posting],
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>> {
    if postings.len() as u64 > ADAPTIVE_COMPACT_MAX_DOCS {
        return encode_split_postings_block(segment_doc_count, postings, limits);
    }
    let source = validate_source_postings::<true>(segment_doc_count, postings, limits)?;
    let Some(lengths) = source.compact_lengths else {
        // Only reachable if the enabled validator failed to measure.
        return Err(adaptive_corrupt("length overflow"));
    };
    let positional = source.positional;
    let short = source.posting_doc_count != 1;

    let mut header_len = ADAPTIVE_MARKER_VERSION_BYTES;
    if short {
        header_len += compact_varint_len(source.posting_doc_count);
    }
    header_len += compact_varint_len(source.freq_total);
    header_len += compact_varint_len(lengths.docs);
    header_len += compact_varint_len(lengths.freqs);
    header_len += compact_varint_len(lengths.positions);
    let total = compact_total_len(header_len, lengths)?;
    if total > limits.max_single_allocation() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total,
        });
    }
    let total_bytes = usize::try_from(total).map_err(|_| SegmentError::LimitExceeded {
        limit: limits.max_single_allocation(),
        requested: total,
    })?;
    let mut writer =
        ByteWriter::try_with_capacity(total_bytes).map_err(|_| SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total,
        })?;
    #[cfg(test)]
    encode_observation::record_compact_output_buffer(writer.capacity_for_test());

    writer.u8(match (short, positional) {
        (false, false) => COMPACT_SINGLETON_DOC_ONLY,
        (false, true) => COMPACT_SINGLETON_POSITIONAL,
        (true, false) => COMPACT_SHORT_DOC_ONLY,
        (true, true) => COMPACT_SHORT_POSITIONAL,
    });
    writer.u8(ADAPTIVE_PAYLOAD_VERSION);
    if short {
        writer.varint(source.posting_doc_count);
    }
    writer.varint(source.freq_total);
    writer.varint(lengths.docs);
    writer.varint(lengths.freqs);
    writer.varint(lengths.positions);
    let header_end = writer.len();

    let mut previous_doc: Option<u64> = None;
    for posting in postings {
        let delta = match previous_doc {
            None => posting.doc_id,
            Some(previous) => posting.doc_id - previous,
        };
        writer.varint(delta);
        previous_doc = Some(posting.doc_id);
    }
    let docs_end = writer.len();
    for posting in postings {
        writer.varint(posting.freq);
    }
    let freqs_end = writer.len();
    if positional {
        for posting in postings {
            let mut previous_position: Option<u64> = None;
            for occurrence in &posting.occurrences {
                let position_delta = match previous_position {
                    None => occurrence.position,
                    Some(previous) => occurrence.position - previous,
                };
                writer.varint(position_delta);
                writer.varint(occurrence.position_length);
                writer.varint(occurrence.value_index);
                writer.varint(occurrence.start_offset);
                writer.varint(occurrence.end_offset);
                previous_position = Some(occurrence.position);
            }
        }
    }
    debug_assert_eq!(header_end as u64, header_len);
    debug_assert_eq!((docs_end - header_end) as u64, lengths.docs);
    debug_assert_eq!((freqs_end - docs_end) as u64, lengths.freqs);
    debug_assert_eq!((writer.len() - freqs_end) as u64, lengths.positions);
    debug_assert_eq!(writer.len() as u64, total);
    #[cfg(test)]
    encode_observation::record_final_capacity(writer.capacity_for_test());
    Ok(writer.into_vec())
}

/// Where the shared decoder currently reads posting fields from.
///
/// Rust does not permit enum items inside an `impl` block, so this private
/// module-level item sits beside [`PostingsReader`].
enum PostingStreams<'a> {
    Legacy(ByteReader<'a>),
    Split(SplitStreams<'a>),
    Compact(CompactStreams<'a>),
}

impl std::fmt::Debug for PostingStreams<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Legacy(_) => formatter.write_str("PostingStreams::Legacy"),
            Self::Split(_) => formatter.write_str("PostingStreams::Split"),
            Self::Compact(_) => formatter.write_str("PostingStreams::Compact"),
        }
    }
}

/// Borrowed compact-postings streams (PERF-06-A5).
///
/// Every field borrows the verified segment bytes: constructing a compact cursor
/// parses only the bounded header and three checked extents.
struct CompactStreams<'a> {
    docs: ByteReader<'a>,
    freqs: ByteReader<'a>,
    positions: ByteReader<'a>,
    observed_freq_total: u64,
}

impl std::fmt::Debug for CompactStreams<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CompactStreams")
            .field("observed_freq_total", &self.observed_freq_total)
            .finish_non_exhaustive()
    }
}

/// Borrowed split-postings streams plus the validated block directory.
struct SplitStreams<'a> {
    docs: ByteReader<'a>,
    freqs: ByteReader<'a>,
    positions: ByteReader<'a>,
    block_directory: &'a [u8],
    block_count: u32,
    observed_freq_total: u64,
}

impl std::fmt::Debug for SplitStreams<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SplitStreams")
            .field("block_count", &self.block_count)
            .field("observed_freq_total", &self.observed_freq_total)
            .finish_non_exhaustive()
    }
}

/// One prepared, not yet committed forward split seek (PERF-07-G).
///
/// Holds only the two advanced borrowed byte readers and the selected posting
/// ordinal: no `Vec`, `Arc`, reservation or directory copy is retained, and the
/// value is dropped at the end of the one decoded read that prepared it.
struct SplitSeekJump<'a> {
    docs: ByteReader<'a>,
    freqs: ByteReader<'a>,
    first_posting_ordinal: u64,
}

/// One 40-byte block-directory entry, parsed on demand (never retained).
#[derive(Debug, Clone, Copy)]
struct SplitBlockEntry {
    first_doc_id: u64,
    first_posting_ordinal: u64,
    doc_byte_offset: u64,
    freq_byte_offset: u64,
    pos_byte_offset: u64,
}

impl SplitStreams<'_> {
    /// Parse one directory entry from the borrowed directory bytes.
    fn block_entry(&self, index: u32) -> SegmentResult<SplitBlockEntry> {
        if index >= self.block_count {
            return Err(split_corrupt("block directory index out of range"));
        }
        let base = (index as usize)
            .checked_mul(SPLIT_DIRECTORY_ENTRY_BYTES)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let end = base
            .checked_add(SPLIT_DIRECTORY_ENTRY_BYTES)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let slice = self
            .block_directory
            .get(base..end)
            .ok_or_else(|| split_corrupt("block directory truncated"))?;
        let mut reader = ByteReader::new(slice);
        Ok(SplitBlockEntry {
            first_doc_id: reader.u64("block first doc id")?,
            first_posting_ordinal: reader.u64("block posting ordinal")?,
            doc_byte_offset: reader.u64("block doc offset")?,
            freq_byte_offset: reader.u64("block frequency offset")?,
            pos_byte_offset: reader.u64("block position offset")?,
        })
    }
}

/// A lazy, bounded postings reader.
#[derive(Debug)]
pub struct PostingsReader<'a> {
    streams: PostingStreams<'a>,
    positional: bool,
    posting_doc_count: u64,
    freq_total: u64,
    docs_read: u64,
    previous_doc: Option<u64>,
    segment_doc_count: u64,
    limits: SegmentLimits,
    current: Option<Posting>,
    finished: bool,
    /// True while no error or unwind has interrupted this cursor's history.
    ///
    /// Only a cursor whose complete ordinary traversal reached successful
    /// terminal validation may publish a reusable proof. Any error, cancellation
    /// or unwind disarms it permanently, including across a later apparent EOF.
    validation_clean: bool,
    /// Monotonic PERF-07-G witness: at least one real forward split jump was
    /// committed on this cursor.
    ///
    /// Set only by the atomic jump commit. It is never cleared, so a later
    /// interruption keeps the already captured immutable proof usable for the
    /// terminal frequency-sum rule while disarming every future jump through
    /// `validation_clean`.
    certified_prefix_skipped: bool,
    /// Owner-bound proof-cache handle; present only on eligible positional
    /// cursors opened through a checked verified-owner accessor.
    validation: Option<PostingsValidationBinding<'a>>,
}

/// Whether the shared decoder materializes positional occurrences.
///
/// The plan places this beside the decoder; Rust does not permit `enum` items
/// inside an `impl` block, so it is a private item of this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DecodeDetail {
    /// Materialize occurrences (the ordinary and phrase-capable path).
    Full,
    /// Validate every positional field without materializing occurrences.
    DocFreq,
    /// Skip positional payload access entirely; only legal after this owner has
    /// retained a complete, error-free validation of the same immutable extent.
    CertifiedDocFreq,
}

/// Exact identity of one retired postings-validation fact.
///
/// The owner fixes the immutable bytes, whole `SegmentLimits`, document count and
/// required/optional feature interpretation. This key fixes the term extent and
/// the validated dictionary count inside that owner, so a term name, a content
/// digest or a selected subset of limits is never sufficient identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PostingsValidationKey {
    /// Offset relative to this owner's POSTINGS body.
    offset: u64,
    /// Complete exact per-term payload extent.
    length: u64,
    /// Checked equal to the parsed posting count before attachment.
    doc_freq: u64,
}

/// Bounded optional state of one owner's postings-validation facts.
#[derive(Debug)]
enum PostingsValidationState {
    /// Nothing retained; no allocation has been attempted.
    Empty,
    /// Exactly `POSTINGS_VALIDATION_SLOTS` FIFO slots plus their live charge.
    Ready {
        /// Fixed-length table; never grows or shrinks after admission.
        slots: Vec<Option<PostingsValidationKey>>,
        /// Next FIFO replacement slot.
        next: usize,
        /// Retained-metadata reservation, released with the last owner `Arc`.
        _reservation: MetadataReservation,
    },
    /// Sticky optional capacity/accounting refusal for this owner.
    Unavailable,
}

/// Segment-private, owner-scoped cache of completed postings validations.
///
/// Every operation uses a single non-blocking `try_lock`. Contention and poison
/// are ordinary cache misses: they add no query error, no wait, no retry and no
/// cancellation poll, and poisoned contents are never recovered.
#[derive(Debug)]
pub(super) struct PostingsValidationCache {
    state: Mutex<PostingsValidationState>,
}

/// Owner-bound authorisation to skip positional payload access for one extent.
///
/// Constructed only by [`PostingsReader::with_validation_cache`], whose sole
/// production caller is the checked verified-owner accessor.
#[derive(Debug)]
struct PostingsValidationBinding<'a> {
    cache: &'a PostingsValidationCache,
    budget: &'a Arc<MetadataBudget>,
    key: PostingsValidationKey,
}

impl PostingsValidationCache {
    /// A cache with no retained fact and no allocation.
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(PostingsValidationState::Empty),
        }
    }

    /// `count * size_of::<Option<PostingsValidationKey>>()` for the fixed table.
    #[cfg(test)]
    pub(super) fn table_bytes(&self) -> SegmentResult<u64> {
        element_bytes::<Option<PostingsValidationKey>>(POSTINGS_VALIDATION_SLOTS as u64)
    }

    /// One non-blocking lookup; anything but a resident exact key is a miss.
    fn contains(&self, key: PostingsValidationKey) -> bool {
        match self.state.try_lock() {
            Ok(state) => match &*state {
                PostingsValidationState::Ready { slots, .. } => {
                    slots.iter().flatten().any(|existing| *existing == key)
                }
                PostingsValidationState::Empty | PostingsValidationState::Unavailable => false,
            },
            Err(_) => false,
        }
    }

    /// PERF-07-F: nonblocking membership check for one exact completed extent.
    ///
    /// This is the same bounded lookup as [`Self::contains`], constructed from the
    /// existing exact key: no allocation, publication, scan, wait or cancellation
    /// poll. Contention, poison, an empty table and a sticky refusal are ordinary
    /// misses. A miss is never an admission and never an error.
    pub(super) fn contains_completed_extent(
        &self,
        offset: u64,
        length: u64,
        doc_freq: u64,
    ) -> bool {
        self.contains(PostingsValidationKey {
            offset,
            length,
            doc_freq,
        })
    }

    /// PERF-07-F test-only: run `f` while holding this cache's state lock.
    ///
    /// Used only to produce the prescribed contention history: the F admission
    /// probe's single non-blocking `try_lock` then observes contention and must
    /// report an ordinary miss.
    #[cfg(test)]
    pub(super) fn with_state_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        let guard = self.state.lock().expect("postings validation lock");
        let result = f();
        drop(guard);
        result
    }

    /// PERF-07-F test-only: leave this cache's state mutex permanently poisoned.
    ///
    /// A poison must remain an ordinary non-blocking miss for the F admission
    /// probe and must never be recovered.
    #[cfg(test)]
    pub(super) fn poison_lock(&self) {
        let state = &self.state;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.lock().expect("postings validation lock");
            panic!("PERF07F poison postings validation lock");
        }));
        assert!(self.state.is_poisoned(), "the cache mutex is poisoned");
    }

    /// Best-effort FIFO publication of one completed validation fact.
    ///
    /// Skipping publication (contention, poison, sticky refusal) never changes a
    /// query result: the caller already completed ordinary validation.
    fn publish(
        &self,
        budget: &Arc<MetadataBudget>,
        limits: &SegmentLimits,
        key: PostingsValidationKey,
    ) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        match &mut *state {
            PostingsValidationState::Unavailable => {}
            PostingsValidationState::Ready { slots, next, .. } => {
                if slots.iter().flatten().any(|existing| *existing == key) {
                    return;
                }
                let index = *next % POSTINGS_VALIDATION_SLOTS;
                if slots[index].is_some() {
                    #[cfg(test)]
                    perf07b_observation::record_cache_eviction();
                }
                slots[index] = Some(key);
                *next = (*next + 1) % POSTINGS_VALIDATION_SLOTS;
                #[cfg(test)]
                perf07b_observation::record_inserted_key();
            }
            PostingsValidationState::Empty => match Self::try_create_table(budget, limits) {
                Some((mut slots, reservation)) => {
                    slots[0] = Some(key);
                    *state = PostingsValidationState::Ready {
                        slots,
                        next: 1 % POSTINGS_VALIDATION_SLOTS,
                        _reservation: reservation,
                    };
                    #[cfg(test)]
                    {
                        perf07b_observation::record_cache_admission();
                        perf07b_observation::record_inserted_key();
                    }
                }
                None => {
                    *state = PostingsValidationState::Unavailable;
                    #[cfg(test)]
                    perf07b_observation::record_cache_refusal();
                }
            },
        }
    }

    /// Reserve, charge, allocate and reconcile the one fixed table.
    ///
    /// Only allocation/capacity/accounting refusal returns `None`; a temporary
    /// reservation or vector is released by its own RAII owner.
    fn try_create_table(
        budget: &Arc<MetadataBudget>,
        limits: &SegmentLimits,
    ) -> Option<(Vec<Option<PostingsValidationKey>>, MetadataReservation)> {
        let count = POSTINGS_VALIDATION_SLOTS as u64;
        let bytes = element_bytes::<Option<PostingsValidationKey>>(count).ok()?;
        limits
            .check_alloc::<Option<PostingsValidationKey>>(count)
            .ok()?;
        let mut meter = MetadataMeter::reserve(budget, bytes).ok()?;
        meter
            .charge_vec::<Option<PostingsValidationKey>>(count)
            .ok()?;
        #[cfg(test)]
        if perf07b_observation::fire_fault(perf07b_observation::FaultPoint::TableAllocate) {
            return None;
        }
        let mut slots: Vec<Option<PostingsValidationKey>> = Vec::new();
        reserve_exact_vec(&mut slots, POSTINGS_VALIDATION_SLOTS, limits).ok()?;
        for _ in 0..POSTINGS_VALIDATION_SLOTS {
            slots.push(None);
        }
        let measured = capacity_bytes::<Option<PostingsValidationKey>>(slots.capacity()).ok()?;
        #[cfg(test)]
        if perf07b_observation::fire_fault(perf07b_observation::FaultPoint::TableFinalize) {
            // Exercise the real meter refusal: the reserved value is exactly
            // `bytes`, so one more measured byte must be rejected.
            let requested = bytes.checked_add(1)?;
            let _refused = meter.finalize(requested);
            return None;
        }
        let reservation = meter.finalize(measured).ok()?;
        Some((slots, reservation))
    }

    /// Test-only read-only state inspection; never recovers a poisoned guard.
    #[cfg(test)]
    pub(super) fn snapshot(&self) -> PostingsValidationSnapshot {
        match self.state.try_lock() {
            Ok(state) => match &*state {
                PostingsValidationState::Empty => PostingsValidationSnapshot::Empty,
                PostingsValidationState::Unavailable => PostingsValidationSnapshot::Unavailable,
                PostingsValidationState::Ready { slots, next, .. } => {
                    PostingsValidationSnapshot::Ready {
                        keys: slots
                            .iter()
                            .flatten()
                            .map(|key| (key.offset, key.length, key.doc_freq))
                            .collect(),
                        next: *next,
                        capacity: slots.capacity(),
                    }
                }
            },
            Err(std::sync::TryLockError::WouldBlock) => PostingsValidationSnapshot::Contended,
            Err(std::sync::TryLockError::Poisoned(_)) => PostingsValidationSnapshot::Poisoned,
        }
    }

    /// Test-only closure-based lock holder for contention and poison tests.
    #[cfg(test)]
    pub(super) fn hold_lock<R>(&self, body: impl FnOnce() -> R) -> R {
        let guard = self.state.lock().expect("perf07b: lock the optional cache");
        let result = body();
        drop(guard);
        result
    }
}

/// Test-only observable state of the optional proof cache.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PostingsValidationSnapshot {
    /// No fact retained and no allocation attempted.
    Empty,
    /// Retained facts in FIFO order with the next replacement slot and the
    /// actual allocated capacity.
    Ready {
        /// Occupied `(offset, length, doc_freq)` identities.
        keys: Vec<(u64, u64, u64)>,
        /// Next FIFO replacement slot.
        next: usize,
        /// Actual allocated table capacity.
        capacity: usize,
    },
    /// Sticky optional capacity/accounting refusal.
    Unavailable,
    /// The single try-lock found the table busy.
    Contended,
    /// The table is poisoned; its contents are never trusted.
    Poisoned,
}

impl<'a> PostingsReader<'a> {
    /// Parse the block header.
    pub fn new(
        bytes: &'a [u8],
        segment_doc_count: u64,
        limits: &SegmentLimits,
    ) -> SegmentResult<Self> {
        let mut reader = ByteReader::new(bytes);
        let occurrence_kind = reader.u8("occurrence kind")?;
        let positional = match occurrence_kind {
            OCCURRENCE_DOC_ONLY => false,
            OCCURRENCE_POSITIONAL => true,
            value => {
                return Err(SegmentError::Corrupt {
                    context: "occurrence kind",
                    detail: format!("invalid {value}"),
                });
            }
        };
        let posting_doc_count = reader.u64("posting doc count")?;
        if posting_doc_count == 0 {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "zero posting count".to_owned(),
            });
        }
        if posting_doc_count > limits.max_postings_per_term() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.max_postings_per_term(),
                requested: posting_doc_count,
            });
        }
        if posting_doc_count > segment_doc_count {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "posting count exceeds segment doc count".to_owned(),
            });
        }
        let freq_total = reader.u64("freq total")?;
        Ok(Self {
            streams: PostingStreams::Legacy(reader),
            positional,
            posting_doc_count,
            freq_total,
            docs_read: 0,
            previous_doc: None,
            segment_doc_count,
            limits: *limits,
            current: None,
            finished: false,
            validation_clean: true,
            certified_prefix_skipped: false,
            validation: None,
        })
    }

    /// Parse and validate a versioned split postings payload (PERF-06-A3 v1).
    ///
    /// Every structural field, stream extent and block-directory entry is
    /// validated here using borrowed slices; no allocation is proportional to a
    /// declared (untrusted) block count. Legacy occurrence markers are rejected:
    /// the payload version is selected by the segment's required features, never
    /// by sniffing bytes.
    pub(crate) fn new_split(
        bytes: &'a [u8],
        segment_doc_count: u64,
        limits: &SegmentLimits,
    ) -> SegmentResult<Self> {
        let mut reader = ByteReader::new(bytes);
        let marker = reader.u8("occurrence marker")?;
        let positional = match marker {
            SPLIT_OCCURRENCE_DOC_ONLY => false,
            SPLIT_OCCURRENCE_POSITIONAL => true,
            _ => return Err(split_corrupt("invalid occurrence marker")),
        };
        let payload_version = reader.u8("payload version")?;
        if payload_version != SPLIT_PAYLOAD_VERSION {
            return Err(split_corrupt("unsupported payload version"));
        }
        let flags = reader.u16("flags")?;
        if flags != 0 {
            return Err(SegmentError::UnknownFlags {
                context: SPLIT_CONTEXT,
                flags: u64::from(flags),
            });
        }
        let block_docs = reader.u32("block docs")?;
        if block_docs != SPLIT_BLOCK_DOCS {
            return Err(split_corrupt("invalid block_docs"));
        }
        let block_count = reader.u32("block count")?;
        let reserved = reader.u32("reserved")?;
        if reserved != 0 {
            return Err(split_corrupt("reserved field nonzero"));
        }
        let posting_doc_count = reader.u64("posting doc count")?;
        if posting_doc_count == 0 {
            return Err(split_corrupt("zero posting count"));
        }
        if posting_doc_count > limits.max_postings_per_term() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.max_postings_per_term(),
                requested: posting_doc_count,
            });
        }
        if posting_doc_count > segment_doc_count {
            return Err(split_corrupt("posting count exceeds segment doc count"));
        }
        let expected_blocks = posting_doc_count.div_ceil(SPLIT_BLOCK_DOCS_U64);
        if u64::from(block_count) != expected_blocks {
            return Err(split_corrupt("block count mismatch"));
        }
        let freq_total = reader.u64("freq total")?;
        if freq_total < posting_doc_count {
            return Err(split_corrupt("frequency total below posting count"));
        }
        let doc_stream_len = reader.u64("doc stream length")?;
        let freq_stream_len = reader.u64("frequency stream length")?;
        let pos_stream_len = reader.u64("position stream length")?;
        if positional {
            // Five one-byte-minimum fields per occurrence.
            let minimum_positions = freq_total
                .checked_mul(5)
                .ok_or_else(|| split_corrupt("length overflow"))?;
            if pos_stream_len < minimum_positions {
                return Err(split_corrupt("position stream too short"));
            }
        } else if pos_stream_len != 0 {
            return Err(split_corrupt(
                "position stream present for doc-only payload",
            ));
        }
        if doc_stream_len < posting_doc_count {
            return Err(split_corrupt("doc stream too short"));
        }
        if freq_stream_len < posting_doc_count {
            return Err(split_corrupt("frequency stream too short"));
        }
        let directory_len = u64::from(block_count)
            .checked_mul(SPLIT_DIRECTORY_ENTRY_BYTES as u64)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let mut declared_total = SPLIT_HEADER_BYTES as u64;
        for part in [
            doc_stream_len,
            freq_stream_len,
            pos_stream_len,
            directory_len,
        ] {
            declared_total = declared_total
                .checked_add(part)
                .ok_or_else(|| split_corrupt("length overflow"))?;
        }
        if declared_total != bytes.len() as u64 {
            return Err(split_corrupt("extent length mismatch"));
        }
        let doc_len =
            usize::try_from(doc_stream_len).map_err(|_| split_corrupt("length overflow"))?;
        let freq_len =
            usize::try_from(freq_stream_len).map_err(|_| split_corrupt("length overflow"))?;
        let pos_len =
            usize::try_from(pos_stream_len).map_err(|_| split_corrupt("length overflow"))?;
        let dir_len =
            usize::try_from(directory_len).map_err(|_| split_corrupt("length overflow"))?;
        let doc_start = SPLIT_HEADER_BYTES;
        let doc_end = doc_start
            .checked_add(doc_len)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let freq_start = doc_end;
        let freq_end = freq_start
            .checked_add(freq_len)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let pos_start = freq_end;
        let pos_end = pos_start
            .checked_add(pos_len)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        let dir_start = pos_end;
        let dir_end = dir_start
            .checked_add(dir_len)
            .ok_or_else(|| split_corrupt("length overflow"))?;
        if dir_end != bytes.len() {
            return Err(split_corrupt("extent length mismatch"));
        }

        let streams = SplitStreams {
            docs: ByteReader::new(&bytes[doc_start..doc_end]),
            freqs: ByteReader::new(&bytes[freq_start..freq_end]),
            positions: ByteReader::new(&bytes[pos_start..pos_end]),
            block_directory: &bytes[dir_start..dir_end],
            block_count,
            observed_freq_total: 0,
        };
        Self::validate_split_directory(
            &streams,
            positional,
            segment_doc_count,
            doc_stream_len,
            freq_stream_len,
            pos_stream_len,
        )?;
        Ok(Self {
            streams: PostingStreams::Split(streams),
            positional,
            posting_doc_count,
            freq_total,
            docs_read: 0,
            previous_doc: None,
            segment_doc_count,
            limits: *limits,
            current: None,
            finished: false,
            validation_clean: true,
            certified_prefix_skipped: false,
            validation: None,
        })
    }

    /// Parse a required-feature-selected adaptive postings payload
    /// (PERF-06-A5 v1).
    ///
    /// Markers 2/3 are the unchanged A3 split payload: they delegate to
    /// [`Self::new_split`] once over the complete slice and are then rejected if
    /// their (already validated) posting count could have been compact. Markers
    /// 4-7 are the compact framing; only the bounded header and three checked
    /// extents are parsed here, so posting bodies stay lazy.
    pub(crate) fn new_adaptive(
        bytes: &'a [u8],
        segment_doc_count: u64,
        limits: &SegmentLimits,
    ) -> SegmentResult<Self> {
        let mut reader = ByteReader::new(bytes);
        let marker = reader.u8("adaptive occurrence marker")?;
        if marker == SPLIT_OCCURRENCE_DOC_ONLY || marker == SPLIT_OCCURRENCE_POSITIONAL {
            let split = Self::new_split(bytes, segment_doc_count, limits)?;
            if split.posting_doc_count <= ADAPTIVE_COMPACT_MAX_DOCS {
                return Err(adaptive_corrupt("noncanonical split posting count"));
            }
            return Ok(split);
        }
        let (singleton, positional) = match marker {
            COMPACT_SINGLETON_DOC_ONLY => (true, false),
            COMPACT_SINGLETON_POSITIONAL => (true, true),
            COMPACT_SHORT_DOC_ONLY => (false, false),
            COMPACT_SHORT_POSITIONAL => (false, true),
            _ => return Err(adaptive_corrupt("invalid occurrence marker")),
        };
        let payload_version = reader.u8("adaptive payload version")?;
        if payload_version != ADAPTIVE_PAYLOAD_VERSION {
            return Err(adaptive_corrupt("unsupported payload version"));
        }
        let posting_doc_count = if singleton {
            1
        } else {
            let declared = reader.varint("adaptive posting doc count")?;
            if !(2..=ADAPTIVE_COMPACT_MAX_DOCS).contains(&declared) {
                return Err(adaptive_corrupt("noncanonical compact posting count"));
            }
            declared
        };
        if posting_doc_count > limits.max_postings_per_term() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.max_postings_per_term(),
                requested: posting_doc_count,
            });
        }
        if posting_doc_count > segment_doc_count {
            return Err(adaptive_corrupt("posting count exceeds segment doc count"));
        }
        let freq_total = reader.varint("adaptive freq total")?;
        if freq_total < posting_doc_count {
            return Err(adaptive_corrupt("frequency total below posting count"));
        }
        let doc_stream_len = reader.varint("adaptive doc stream length")?;
        let freq_stream_len = reader.varint("adaptive frequency stream length")?;
        let pos_stream_len = reader.varint("adaptive position stream length")?;
        if positional {
            // Five one-byte-minimum fields per occurrence.
            let minimum_positions = freq_total
                .checked_mul(5)
                .ok_or_else(|| adaptive_corrupt("length overflow"))?;
            if pos_stream_len < minimum_positions {
                return Err(adaptive_corrupt("position stream too short"));
            }
        } else if pos_stream_len != 0 {
            return Err(adaptive_corrupt("doc-only positional bytes"));
        }
        if doc_stream_len < posting_doc_count {
            return Err(adaptive_corrupt("doc stream too short"));
        }
        if freq_stream_len < posting_doc_count {
            return Err(adaptive_corrupt("frequency stream too short"));
        }
        let header_end = reader.position() as u64;
        let declared_total = compact_total_len(
            header_end,
            CompactLengths {
                docs: doc_stream_len,
                freqs: freq_stream_len,
                positions: pos_stream_len,
            },
        )?;
        if declared_total != bytes.len() as u64 {
            return Err(adaptive_corrupt("extent length mismatch"));
        }
        let doc_len =
            usize::try_from(doc_stream_len).map_err(|_| adaptive_corrupt("length overflow"))?;
        let freq_len =
            usize::try_from(freq_stream_len).map_err(|_| adaptive_corrupt("length overflow"))?;
        let pos_len =
            usize::try_from(pos_stream_len).map_err(|_| adaptive_corrupt("length overflow"))?;
        let header_end =
            usize::try_from(header_end).map_err(|_| adaptive_corrupt("length overflow"))?;
        let doc_end = header_end
            .checked_add(doc_len)
            .ok_or_else(|| adaptive_corrupt("length overflow"))?;
        let freq_end = doc_end
            .checked_add(freq_len)
            .ok_or_else(|| adaptive_corrupt("length overflow"))?;
        let pos_end = freq_end
            .checked_add(pos_len)
            .ok_or_else(|| adaptive_corrupt("length overflow"))?;
        if pos_end != bytes.len() {
            return Err(adaptive_corrupt("extent length mismatch"));
        }
        Ok(Self {
            streams: PostingStreams::Compact(CompactStreams {
                docs: ByteReader::new(&bytes[header_end..doc_end]),
                freqs: ByteReader::new(&bytes[doc_end..freq_end]),
                positions: ByteReader::new(&bytes[freq_end..pos_end]),
                observed_freq_total: 0,
            }),
            positional,
            posting_doc_count,
            freq_total,
            docs_read: 0,
            previous_doc: None,
            segment_doc_count,
            limits: *limits,
            current: None,
            finished: false,
            validation_clean: true,
            certified_prefix_skipped: false,
            validation: None,
        })
    }

    /// Validate every block-directory entry using borrowed bytes only.
    fn validate_split_directory(
        streams: &SplitStreams<'a>,
        positional: bool,
        segment_doc_count: u64,
        doc_stream_len: u64,
        freq_stream_len: u64,
        pos_stream_len: u64,
    ) -> SegmentResult<()> {
        let mut previous: Option<SplitBlockEntry> = None;
        for index in 0..streams.block_count {
            let entry = streams.block_entry(index)?;
            let expected_ordinal = u64::from(index)
                .checked_mul(SPLIT_BLOCK_DOCS_U64)
                .ok_or_else(|| split_corrupt("length overflow"))?;
            if entry.first_posting_ordinal != expected_ordinal {
                return Err(split_corrupt("block ordinal mismatch"));
            }
            if entry.first_doc_id >= segment_doc_count {
                return Err(split_corrupt("block first doc id out of range"));
            }
            match previous {
                None => {
                    if entry.doc_byte_offset != 0 {
                        return Err(split_corrupt("block doc offset not canonical"));
                    }
                    if entry.freq_byte_offset != 0 {
                        return Err(split_corrupt("block frequency offset not canonical"));
                    }
                    if entry.pos_byte_offset != 0 {
                        return Err(split_corrupt("block position offset not canonical"));
                    }
                }
                Some(previous) => {
                    if entry.first_doc_id <= previous.first_doc_id {
                        return Err(split_corrupt("block first doc id not ascending"));
                    }
                    if entry.doc_byte_offset <= previous.doc_byte_offset {
                        return Err(split_corrupt("block doc offset not ascending"));
                    }
                    if entry.doc_byte_offset >= doc_stream_len {
                        return Err(split_corrupt("block doc offset out of range"));
                    }
                    if entry.freq_byte_offset <= previous.freq_byte_offset {
                        return Err(split_corrupt("block frequency offset not ascending"));
                    }
                    if entry.freq_byte_offset >= freq_stream_len {
                        return Err(split_corrupt("block frequency offset out of range"));
                    }
                    if positional {
                        if entry.pos_byte_offset <= previous.pos_byte_offset {
                            return Err(split_corrupt("block position offset not ascending"));
                        }
                        if entry.pos_byte_offset >= pos_stream_len {
                            return Err(split_corrupt("block position offset out of range"));
                        }
                    } else if entry.pos_byte_offset != 0 {
                        return Err(split_corrupt("block position offset not canonical"));
                    }
                }
            }
            previous = Some(entry);
        }
        Ok(())
    }

    /// Number of documents containing the term.
    #[must_use]
    pub const fn posting_doc_count(&self) -> u64 {
        self.posting_doc_count
    }

    /// Whether this posting block carries positional occurrences.
    #[must_use]
    pub const fn is_positional(&self) -> bool {
        self.positional
    }

    /// Sum of term frequencies.
    #[must_use]
    pub const fn freq_total(&self) -> u64 {
        self.freq_total
    }

    /// Consume this cursor and continue from its NEXT unread posting.
    ///
    /// Conversion may occur at the beginning or after a previous full read; the
    /// last full cached posting is NOT re-emitted.
    pub fn into_doc_freq(mut self) -> DocFreqPostingsReader<'a> {
        self.current = None; // drop any cached positional clone
        let certified = self.certified_detail_eligible();
        #[cfg(test)]
        if certified {
            perf07b_observation::record_cache_hit();
        }
        let detail = if certified {
            DecodeDetail::CertifiedDocFreq
        } else {
            DecodeDetail::DocFreq
        };
        DocFreqPostingsReader {
            inner: self,
            detail,
            current: None,
        }
    }

    /// Attach an owner-bound proof binding; no allocation, validation, lookup,
    /// cancellation poll or new public error happens here.
    ///
    /// The only production caller is the checked verified-owner accessor, which
    /// has already checked the extent and the dictionary count.
    pub(super) fn with_validation_cache(
        mut self,
        cache: &'a PostingsValidationCache,
        budget: &'a Arc<MetadataBudget>,
        offset: u64,
        length: u64,
        doc_freq: u64,
    ) -> Self {
        if self.is_certified_eligible() {
            self.validation = Some(PostingsValidationBinding {
                cache,
                budget,
                key: PostingsValidationKey {
                    offset,
                    length,
                    doc_freq,
                },
            });
        }
        self
    }

    /// Whether this successfully constructed cursor may ever omit positional
    /// payload access: split or compact framing carrying positional records.
    ///
    /// Legacy interleaving always decodes positions adjacent to the
    /// document/frequency records, and doc-only payloads have none to omit.
    fn is_certified_eligible(&self) -> bool {
        self.positional
            && matches!(
                self.streams,
                PostingStreams::Split(_) | PostingStreams::Compact(_)
            )
    }

    /// Freeze the access choice once, at consuming conversion.
    ///
    /// A proof published after this call is never picked up by this cursor, and a
    /// cursor whose history was interrupted stays ordinary forever.
    fn certified_detail_eligible(&self) -> bool {
        let Some(binding) = self.validation.as_ref() else {
            return false;
        };
        if !self.validation_clean || !self.is_certified_eligible() {
            return false;
        }
        #[cfg(test)]
        if perf07b_observation::force_validation_armed() {
            return false;
        }
        binding.cache.contains(binding.key)
    }

    /// Retire this cursor's completed validation when a legal binding exists.
    ///
    /// Best effort only: no query error, cancellation callback or unbounded work.
    fn publish_completed_validation_if_bound(&self) {
        if let Some(binding) = self.validation.as_ref() {
            binding
                .cache
                .publish(binding.budget, &self.limits, binding.key);
        }
    }

    /// Return the next posting in ascending doc-id order.
    ///
    /// This is a domain-specific postings cursor, not an iterator adapter.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> SegmentResult<Option<Posting>> {
        self.next_with(&NeverCancel)
    }

    /// Return the next posting, polling `cancel` at each posting boundary.
    pub fn next_with(&mut self, cancel: &dyn Cancellation) -> SegmentResult<Option<Posting>> {
        let Some((head, occurrences)) = self.read_one_with(cancel, DecodeDetail::Full)? else {
            return Ok(None);
        };
        let posting = Posting {
            doc_id: head.doc_id,
            freq: head.freq,
            occurrences,
        };
        #[cfg(test)]
        decode_observation::record_cached_posting_clone();
        self.current = Some(posting.clone());
        Ok(Some(posting))
    }

    /// The single decoder shared by full and document/frequency readers.
    ///
    /// Full detail materializes occurrences; ordinary document/frequency detail
    /// validates them without materialization. Certified document/frequency
    /// detail reuses a completed owner-bound validation of the same immutable
    /// extent, omitting positional decoding and its position-cursor checks.
    /// Document/frequency validation and applicable limits remain unchanged.
    fn read_one_with(
        &mut self,
        cancel: &dyn Cancellation,
        detail: DecodeDetail,
    ) -> SegmentResult<Option<(DocFreqPosting, Vec<Occurrence>)>> {
        self.read_one_with_seek_target(cancel, detail, None)
    }

    /// The single decoder entry, optionally offering one forward seek target.
    ///
    /// The target is retained only for an already-frozen certified
    /// document/frequency cursor whose history is still clean; admission is
    /// decided from `prior_clean` *before* the shared body clears execution state.
    /// Whether an actual jump is legal is then decided inside the body from the
    /// real stream variant. Every other legal state therefore continues by
    /// checked sequential decoding.
    fn read_one_with_seek_target(
        &mut self,
        cancel: &dyn Cancellation,
        detail: DecodeDetail,
        seek_target: Option<u64>,
    ) -> SegmentResult<Option<(DocFreqPosting, Vec<Occurrence>)>> {
        let prior_clean = self.validation_clean;
        let was_finished = self.finished;
        // Cleared before any decoding so an error, cancellation or unwind leaves
        // this cursor permanently unable to publish.
        self.validation_clean = false;
        // A jump is offered only to a clean certified cursor. The body itself
        // additionally requires split framing; directory geometry alone is never
        // admission.
        let seek_target = if prior_clean && detail == DecodeDetail::CertifiedDocFreq {
            seek_target
        } else {
            None
        };
        let result = self.read_one_body_with(cancel, detail, seek_target);
        if result.is_ok() {
            if prior_clean
                && !was_finished
                && self.finished
                && matches!(&result, Ok(None))
                && detail != DecodeDetail::CertifiedDocFreq
            {
                // A complete, error-free ordinary traversal reached successful
                // terminal validation. Repository-owned tests observe this site.
                #[cfg(test)]
                perf07b_observation::record_fully_validated_finish();
                self.publish_completed_validation_if_bound();
            }
            self.validation_clean = prior_clean;
        }
        result
    }

    /// The single shared decoding body for every access detail.
    fn read_one_body_with(
        &mut self,
        cancel: &dyn Cancellation,
        detail: DecodeDetail,
        seek_target: Option<u64>,
    ) -> SegmentResult<Option<(DocFreqPosting, Vec<Occurrence>)>> {
        #[cfg(test)]
        {
            let _ = perf07b_observation::fire_fault(perf07b_observation::FaultPoint::ReadBody);
        }
        cancel_result(cancel)?;
        if self.finished {
            return Ok(None);
        }
        if self.docs_read == self.posting_doc_count {
            self.finish(detail)?;
            return Ok(None);
        }
        // PERF-07-G: the only site that may move a cursor forward. Preparation is
        // entirely fallible and completes on borrowed copies before the commit;
        // the commit itself performs no fallible operation and no cancellation
        // callback. No extra cancellation poll is taken here.
        if let Some(target) = seek_target {
            if let Some(jump) = self.prepare_split_jump(target)? {
                self.commit_split_jump(jump);
            }
        }
        self.limits.check_entries(self.docs_read + 1)?;
        let doc_id = self.read_doc_id(detail)?;
        if doc_id >= self.segment_doc_count {
            return Err(SegmentError::Corrupt {
                context: "postings",
                detail: "doc id out of range".to_owned(),
            });
        }
        let freq = self.read_frequency()?;
        if freq == 0 {
            return Err(SegmentError::ZeroFrequency { doc_id });
        }
        if freq > self.limits.max_decoded_entries() {
            return Err(SegmentError::LimitExceeded {
                limit: self.limits.max_decoded_entries(),
                requested: freq,
            });
        }
        let mut occurrences = Vec::new();
        if self.positional {
            // Preserved historical preflight: the positional occurrence payload is
            // bounded by `freq * size_of::<Occurrence>()` even in doc/freq mode,
            // where the vector itself is never allocated.
            self.limits.check_alloc::<Occurrence>(freq)?;
            if detail == DecodeDetail::Full {
                #[cfg(test)]
                decode_observation::record_positional_vector_reserve();
                occurrences.reserve(freq as usize);
            }
            let mut previous_position: Option<u64> = None;
            let mut previous_value_index = 0u64;
            // The only positional omission: a certified owner-bound fact proves
            // this exact extent already decoded and validated every occurrence.
            let decode_positions = detail != DecodeDetail::CertifiedDocFreq;
            let positional_components = if decode_positions { freq } else { 0 };
            for _ in 0..positional_components {
                let position_delta = self.position_varint("position delta")?;
                let position = match previous_position {
                    None => position_delta,
                    Some(previous) => {
                        if position_delta == 0 {
                            return Err(SegmentError::NonMonotonePosition { doc_id });
                        }
                        previous.checked_add(position_delta).ok_or_else(|| {
                            SegmentError::Corrupt {
                                context: "postings",
                                detail: "position overflow".to_owned(),
                            }
                        })?
                    }
                };
                let position_length = self.position_varint("position length")?;
                if position_length == 0 {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "zero position length".to_owned(),
                    });
                }
                let value_index = self.position_varint("value index")?;
                if value_index < previous_value_index {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "value index decreased".to_owned(),
                    });
                }
                previous_value_index = value_index;
                let start_offset = self.position_varint("start offset")?;
                let end_offset = self.position_varint("end offset")?;
                if start_offset > end_offset {
                    return Err(SegmentError::Corrupt {
                        context: "postings",
                        detail: "start offset exceeds end offset".to_owned(),
                    });
                }
                if detail == DecodeDetail::Full {
                    occurrences.push(Occurrence {
                        position,
                        position_length,
                        value_index,
                        start_offset,
                        end_offset,
                    });
                }
                previous_position = Some(position);
            }
        }
        self.docs_read += 1;
        self.previous_doc = Some(doc_id);
        match &mut self.streams {
            PostingStreams::Split(split) => {
                split.observed_freq_total = split
                    .observed_freq_total
                    .checked_add(freq)
                    .ok_or_else(|| split_corrupt("frequency total overflow"))?;
            }
            PostingStreams::Compact(compact) => {
                compact.observed_freq_total = compact
                    .observed_freq_total
                    .checked_add(freq)
                    .ok_or_else(|| adaptive_corrupt("frequency total overflow"))?;
            }
            PostingStreams::Legacy(_) => {}
        }
        #[cfg(test)]
        perf07g_observation::record_successful_pair();
        Ok(Some((DocFreqPosting { doc_id, freq }, occurrences)))
    }

    /// Select the rightmost validated block whose first document id is at or
    /// below `target`.
    ///
    /// A target inside a block must resume at that block's start; selecting the
    /// first block start at or above the target would skip past the wanted rows.
    /// The candidate entry is retained from the probe, never re-read after the
    /// search. At most `ceil(log2 B) + 1` borrowed directory probes occur for `B`
    /// validated blocks.
    fn seek_floor_block(
        split: &SplitStreams<'a>,
        target: u64,
    ) -> SegmentResult<Option<SplitBlockEntry>> {
        let mut lo = 0u32;
        let mut hi = split.block_count;
        let mut candidate: Option<SplitBlockEntry> = None;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            #[cfg(test)]
            perf07g_observation::record_seek_directory_probe();
            let entry = split.block_entry(mid)?;
            if entry.first_doc_id <= target {
                candidate = Some(entry);
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(candidate)
    }

    /// Prepare one forward split seek entirely on copied readers.
    ///
    /// Every fallible step (directory probe, ordinal comparison, offset
    /// conversion, forward-delta subtraction, checked byte advance) completes
    /// before any live cursor field is modified, so a failure here leaves the
    /// cursor exactly where it was. A selected block that starts at or before the
    /// already decoded prefix is not a forward jump and returns `None`.
    fn prepare_split_jump(&mut self, target: u64) -> SegmentResult<Option<SplitSeekJump<'a>>> {
        let PostingStreams::Split(split) = &self.streams else {
            return Ok(None);
        };
        let Some(entry) = Self::seek_floor_block(split, target)? else {
            return Ok(None);
        };
        if entry.first_posting_ordinal <= self.docs_read {
            return Ok(None);
        }
        let mut docs = split.docs;
        let mut freqs = split.freqs;
        let docs_position =
            u64::try_from(docs.position()).map_err(|_| split_corrupt("length overflow"))?;
        let doc_delta = entry
            .doc_byte_offset
            .checked_sub(docs_position)
            .ok_or_else(|| split_corrupt("certified seek doc offset precedes cursor"))?;
        let doc_delta = usize::try_from(doc_delta).map_err(|_| split_corrupt("length overflow"))?;
        let _ = docs.bytes(doc_delta, "certified seek doc offset")?;
        let freqs_position =
            u64::try_from(freqs.position()).map_err(|_| split_corrupt("length overflow"))?;
        let freq_delta = entry
            .freq_byte_offset
            .checked_sub(freqs_position)
            .ok_or_else(|| split_corrupt("certified seek frequency offset precedes cursor"))?;
        let freq_delta =
            usize::try_from(freq_delta).map_err(|_| split_corrupt("length overflow"))?;
        let _ = freqs.bytes(freq_delta, "certified seek frequency offset")?;
        Ok(Some(SplitSeekJump {
            docs,
            freqs,
            first_posting_ordinal: entry.first_posting_ordinal,
        }))
    }

    /// Publish one fully prepared split jump.
    ///
    /// Positional state, the current pair, the observed frequency sum, the proof
    /// cache and the proof key are untouched. `previous_doc` intentionally stays
    /// as decoded: the completed immutable proof establishes that the selected
    /// block starts after every previously decoded physical id, and the ordinary
    /// block decoder still checks the absolute first id and monotonicity.
    fn commit_split_jump(&mut self, jump: SplitSeekJump<'a>) {
        #[cfg(test)]
        let skipped = jump.first_posting_ordinal.saturating_sub(self.docs_read);
        let PostingStreams::Split(split) = &mut self.streams else {
            return;
        };
        split.docs = jump.docs;
        split.freqs = jump.freqs;
        self.docs_read = jump.first_posting_ordinal;
        self.certified_prefix_skipped = true;
        #[cfg(test)]
        perf07g_observation::record_committed_jump(skipped);
    }

    /// Read the next document id from the active payload.
    ///
    /// Legacy payloads encode an absolute first id and deltas afterwards. Split
    /// payloads encode an absolute id at every 128-posting block start and a
    /// strictly positive delta otherwise; the block boundary is also verified
    /// against the validated directory entry before the posting is returned.
    fn read_doc_id(&mut self, detail: DecodeDetail) -> SegmentResult<u64> {
        #[cfg(test)]
        perf07g_observation::record_doc_id_call();
        match &mut self.streams {
            PostingStreams::Legacy(reader)
            | PostingStreams::Compact(CompactStreams { docs: reader, .. }) => {
                let delta = reader.varint("doc id delta")?;
                match self.previous_doc {
                    None => Ok(delta),
                    Some(previous) => {
                        if delta == 0 {
                            return Err(SegmentError::NonMonotoneDocId {
                                previous,
                                next: previous,
                            });
                        }
                        previous
                            .checked_add(delta)
                            .ok_or_else(|| SegmentError::Corrupt {
                                context: "postings",
                                detail: "doc id overflow".to_owned(),
                            })
                    }
                }
            }
            PostingStreams::Split(split) => {
                let at_block_start = self.docs_read % SPLIT_BLOCK_DOCS_U64 == 0;
                if at_block_start {
                    let block_index = u32::try_from(self.docs_read / SPLIT_BLOCK_DOCS_U64)
                        .map_err(|_| split_corrupt("block index overflow"))?;
                    let entry = split.block_entry(block_index)?;
                    let docs_position = u64::try_from(split.docs.position())
                        .map_err(|_| split_corrupt("length overflow"))?;
                    if docs_position != entry.doc_byte_offset {
                        return Err(split_corrupt("block doc offset mismatch"));
                    }
                    let freqs_position = u64::try_from(split.freqs.position())
                        .map_err(|_| split_corrupt("length overflow"))?;
                    if freqs_position != entry.freq_byte_offset {
                        return Err(split_corrupt("block frequency offset mismatch"));
                    }
                    // Omitted only for a certified traversal, which never
                    // advances or inspects the positional stream.
                    if detail != DecodeDetail::CertifiedDocFreq {
                        let positions_position = u64::try_from(split.positions.position())
                            .map_err(|_| split_corrupt("length overflow"))?;
                        if positions_position != entry.pos_byte_offset {
                            return Err(split_corrupt("block position offset mismatch"));
                        }
                    }
                    let absolute = split.docs.varint("doc id delta")?;
                    if absolute != entry.first_doc_id {
                        return Err(split_corrupt("block first doc id mismatch"));
                    }
                    if let Some(previous) = self.previous_doc {
                        if absolute <= previous {
                            return Err(SegmentError::NonMonotoneDocId {
                                previous,
                                next: absolute,
                            });
                        }
                    }
                    Ok(absolute)
                } else {
                    let delta = split.docs.varint("doc id delta")?;
                    let previous = self
                        .previous_doc
                        .ok_or_else(|| split_corrupt("doc id delta without base"))?;
                    if delta == 0 {
                        return Err(SegmentError::NonMonotoneDocId {
                            previous,
                            next: previous,
                        });
                    }
                    previous.checked_add(delta).ok_or(SegmentError::Corrupt {
                        context: "postings",
                        detail: "doc id overflow".to_owned(),
                    })
                }
            }
        }
    }

    /// Read the next term frequency from the active payload.
    fn read_frequency(&mut self) -> SegmentResult<u64> {
        #[cfg(test)]
        super::docs_postings::perf07e_observation::record_frequency_call();
        match &mut self.streams {
            PostingStreams::Legacy(reader) => reader.varint("frequency"),
            PostingStreams::Split(split) => split.freqs.varint("frequency"),
            PostingStreams::Compact(compact) => compact.freqs.varint("frequency"),
        }
    }

    /// Read one positional component from the active payload.
    fn position_varint(&mut self, context: &'static str) -> SegmentResult<u64> {
        #[cfg(test)]
        let before = self.positional_cursor_position();
        #[cfg(test)]
        perf07b_observation::record_position_varint();
        let result = match &mut self.streams {
            PostingStreams::Legacy(reader) => reader.varint(context),
            PostingStreams::Split(split) => split.positions.varint(context),
            PostingStreams::Compact(compact) => compact.positions.varint(context),
        };
        #[cfg(test)]
        perf07b_observation::record_position_bytes(
            self.positional_cursor_position().saturating_sub(before),
        );
        result
    }

    /// Test-only byte position of the reader selected for positional components.
    ///
    /// Legacy payloads interleave the components in the single block reader; the
    /// split and compact payloads each have a dedicated positional stream.
    #[cfg(test)]
    fn positional_cursor_position(&self) -> u64 {
        let position = match &self.streams {
            PostingStreams::Legacy(reader) => reader.position(),
            PostingStreams::Split(split) => split.positions.position(),
            PostingStreams::Compact(compact) => compact.positions.position(),
        };
        u64::try_from(position).unwrap_or(u64::MAX)
    }

    /// Validate the end of the payload, then publish `finished`.
    fn finish(&mut self, detail: DecodeDetail) -> SegmentResult<()> {
        let certified = detail == DecodeDetail::CertifiedDocFreq;
        match &mut self.streams {
            PostingStreams::Legacy(reader) => reader.expect_end("postings")?,
            PostingStreams::Split(split) => {
                if !split.docs.is_empty() {
                    return Err(split_corrupt("doc stream trailing bytes"));
                }
                if !split.freqs.is_empty() {
                    return Err(split_corrupt("frequency stream trailing bytes"));
                }
                if !certified && !split.positions.is_empty() {
                    return Err(split_corrupt("position stream trailing bytes"));
                }
                // PERF-07-G: the only relaxed terminal check. A certified split
                // cursor that actually committed a forward jump never decoded the
                // skipped prefix, so its observed sum covers only the rows it read.
                // The reuse requires both the frozen certified mode and a real
                // committed jump; directory geometry or a merely certified
                // non-skipping traversal keeps the ordinary comparison.
                let prefix_proof_reused = certified && self.certified_prefix_skipped;
                if !prefix_proof_reused && split.observed_freq_total != self.freq_total {
                    return Err(split_corrupt("frequency total mismatch"));
                }
            }
            PostingStreams::Compact(compact) => {
                if !compact.docs.is_empty() {
                    return Err(adaptive_corrupt("doc stream trailing bytes"));
                }
                if !compact.freqs.is_empty() {
                    return Err(adaptive_corrupt("frequency stream trailing bytes"));
                }
                if !certified && !compact.positions.is_empty() {
                    return Err(adaptive_corrupt("position stream trailing bytes"));
                }
                if compact.observed_freq_total != self.freq_total {
                    return Err(adaptive_corrupt("frequency total mismatch"));
                }
            }
        }
        self.finished = true;
        self.current = None;
        #[cfg(test)]
        perf07g_observation::record_terminal_finish();
        Ok(())
    }

    /// Advance to the first posting with `doc_id >= target`.
    ///
    /// Without a skip index this scans sequentially and is not guaranteed
    /// sublinear. It never moves backward; `target <=` the current doc id
    /// returns the current posting.
    pub fn advance(&mut self, target: u64) -> SegmentResult<Option<Posting>> {
        self.advance_with(target, &NeverCancel)
    }

    /// Advance with cooperative cancellation polling at each posting boundary.
    pub fn advance_with(
        &mut self,
        target: u64,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<Posting>> {
        if let Some(current) = &self.current {
            if target <= current.doc_id {
                return Ok(Some(current.clone()));
            }
        }
        loop {
            match self.next_with(cancel)? {
                Some(posting) if posting.doc_id >= target => return Ok(Some(posting)),
                Some(_) => continue,
                None => return Ok(None),
            }
        }
    }
}

fn cancel_result(cancel: &dyn Cancellation) -> SegmentResult<()> {
    if cancel.is_cancelled() {
        Err(SegmentError::Cancelled)
    } else {
        Ok(())
    }
}

impl DocFreqPostingsReader<'_> {
    /// Number of documents containing the term.
    #[must_use]
    pub(super) const fn posting_doc_count(&self) -> u64 {
        self.inner.posting_doc_count
    }

    /// PERF-07-F: whether this cursor is frozen in certified document/frequency
    /// mode over an unread, uninterrupted history.
    ///
    /// True exactly for `detail == DecodeDetail::CertifiedDocFreq`, a clean
    /// history, no decoded row yet and no terminal validation. The access mode is
    /// frozen at conversion, so a later cache publication is never picked up and a
    /// cursor interrupted by an error or cancellation never qualifies. This
    /// performs no cache lookup, no mode upgrade and no cancellation poll.
    pub(crate) fn is_certified_for_streaming(&self) -> bool {
        self.detail == DecodeDetail::CertifiedDocFreq
            && self.inner.validation_clean
            && self.inner.docs_read == 0
            && !self.inner.finished
    }

    /// Exact logical length of an eligible unit-frequency posting list. The
    /// frozen, completed validation belongs to these immutable bytes and these
    /// segment limits, including the stream ends and the positive frequencies.
    /// Their sum can equal the posting count only if every frequency is one.
    /// Require the effective-live view to describe this exact physical domain.
    pub(crate) fn certified_unit_frequency_count(&self, physical_docs: usize) -> Option<u64> {
        const MIN_ORDERED_POSTINGS: u64 = 4096;
        let count = self.inner.posting_doc_count;
        (count >= MIN_ORDERED_POSTINGS
            && self.is_certified_for_streaming()
            && self.inner.segment_doc_count == u64::try_from(physical_docs).ok()?
            && self.inner.freq_total == count)
            .then_some(count)
    }

    /// Return the next `(doc_id, freq)` pair without materializing occurrences.
    ///
    /// Ordinary traversal parses and validates all positional fields before
    /// returning the record. An eligible owner-bound cursor may instead reuse a
    /// completed validation of the same immutable extent and omit positional
    /// payload reads. Document/frequency checks and applicable limits are unchanged.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> SegmentResult<Option<DocFreqPosting>> {
        self.next_with(&NeverCancel)
    }

    /// Return the next `(doc_id, freq)` pair, polling `cancel` at each posting
    /// boundary.
    pub fn next_with(
        &mut self,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<DocFreqPosting>> {
        self.read_lean(cancel, None)
    }

    /// Advance to the first posting whose physical document id is `>= target`.
    ///
    /// Forward-only and physical: effective visibility, query filters, query work
    /// budgets and candidate accounting are **not** applied here.
    ///
    /// A target at or below the cached current id returns that pair without an
    /// extra poll, directory probe or decode. A clean cursor already frozen in
    /// certified document/frequency mode over positional split framing may reach a
    /// later physical block through the existing validated block directory instead
    /// of decoding the skipped prefix; every other legal cursor state, and any
    /// history interrupted by an error, cancellation or unwind, continues by
    /// checked sequential decoding. Skipping is bounded: one binary search over
    /// the borrowed directory and at most 129 decoded document/frequency pairs per
    /// admitted call.
    ///
    /// # Errors
    ///
    /// The same typed decode, limit and cancellation errors as [`Self::next`]. A
    /// cancelled call keeps the last successfully decoded pair (if any); any other
    /// failure clears it, and the caller should reopen a fresh cursor to recover.
    pub fn advance(&mut self, target: u64) -> SegmentResult<Option<DocFreqPosting>> {
        self.advance_with(target, &NeverCancel)
    }

    /// Advance with cooperative cancellation polling, otherwise identical to
    /// [`Self::advance`].
    ///
    /// # Errors
    ///
    /// The same typed decode, limit and cancellation errors as [`Self::next`].
    pub fn advance_with(
        &mut self,
        target: u64,
        cancel: &dyn Cancellation,
    ) -> SegmentResult<Option<DocFreqPosting>> {
        if let Some(current) = self.current {
            if target <= current.doc_id {
                return Ok(Some(current));
            }
        }
        // Exactly one binary search per advance call: only the first actual read
        // offers the target, and every later read in this call is sequential.
        let mut seek_target = Some(target);
        loop {
            match self.read_lean(cancel, seek_target)? {
                Some(pair) if pair.doc_id >= target => return Ok(Some(pair)),
                Some(_) => seek_target = None,
                None => return Ok(None),
            }
        }
    }

    /// The single lean read path shared by `next_with` and `advance_with`.
    ///
    /// Keeps the lean `current` exactly as the fixed state table prescribes: a
    /// successful pair becomes current, a successful EOF clears it, a cancellation
    /// keeps the last successfully decoded pair, and any other error clears it. An
    /// unwind runs none of this code, so the previous pair remains visible.
    fn read_lean(
        &mut self,
        cancel: &dyn Cancellation,
        seek_target: Option<u64>,
    ) -> SegmentResult<Option<DocFreqPosting>> {
        match self
            .inner
            .read_one_with_seek_target(cancel, self.detail, seek_target)
        {
            Ok(Some((head, occurrences))) => {
                debug_assert!(occurrences.is_empty());
                self.current = Some(head);
                Ok(Some(head))
            }
            Ok(None) => {
                self.current = None;
                Ok(None)
            }
            Err(error) => {
                if !matches!(error, SegmentError::Cancelled) {
                    self.current = None;
                }
                Err(error)
            }
        }
    }
}

/// Test-only witnesses counting the two full-mode occurrence-materialization
/// sites (positional vector reserve, cached full-posting clone).
///
/// These exist so unit tests can prove the doc/freq view performs neither. There
/// is no production counter, metric, tracing hook or allocator instrumentation.
#[cfg(test)]
pub(crate) mod decode_observation {
    use std::cell::Cell;

    thread_local! {
        static POSITIONAL_VECTOR_RESERVES: Cell<u64> = const { Cell::new(0) };
        static CACHED_POSTING_CLONES: Cell<u64> = const { Cell::new(0) };
    }

    /// Reset both witnesses to zero for the current thread.
    pub(crate) fn reset() {
        POSITIONAL_VECTOR_RESERVES.with(|cell| cell.set(0));
        CACHED_POSTING_CLONES.with(|cell| cell.set(0));
    }

    /// `(positional_vector_reserves, cached_posting_clones)` for this thread.
    pub(crate) fn counts() -> (u64, u64) {
        (
            POSITIONAL_VECTOR_RESERVES.with(Cell::get),
            CACHED_POSTING_CLONES.with(Cell::get),
        )
    }

    pub(super) fn record_positional_vector_reserve() {
        POSITIONAL_VECTOR_RESERVES.with(|cell| cell.set(cell.get() + 1));
    }

    pub(super) fn record_cached_posting_clone() {
        CACHED_POSTING_CLONES.with(|cell| cell.set(cell.get() + 1));
    }
}

/// Test-only witnesses for PERF-07-G certified block seeking.
///
/// Every counter is recorded at the actual production site it names, never from a
/// predicted work model. State is thread-local and is reset/restored by an RAII
/// scope so a panicking body cannot leak armed observations into another test.
/// There is no production counter, metric or tracing hook.
#[cfg(test)]
pub(crate) mod perf07g_observation {
    use std::cell::Cell;
    use std::marker::PhantomData;
    use std::rc::Rc;

    /// Observed seek work and decode sites for the current thread.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// `block_entry` probes issued by the new floor binary search.
        pub seek_directory_probes: u64,
        /// Entries into the shared document-id reader.
        pub doc_id_calls: u64,
        /// Successfully validated `(doc_id, freq)` pairs returned by the body.
        pub successful_pairs: u64,
        /// Committed forward split jumps.
        pub committed_jumps: u64,
        /// Physical rows omitted by committed jumps.
        pub skipped_physical_rows: u64,
        /// Successful first finish transitions (never repeated EOF reads).
        pub terminal_finishes: u64,
    }

    impl Counts {
        const ZERO: Self = Self {
            seek_directory_probes: 0,
            doc_id_calls: 0,
            successful_pairs: 0,
            committed_jumps: 0,
            skipped_physical_rows: 0,
            terminal_finishes: 0,
        };
    }

    thread_local! {
        static COUNTS: Cell<Counts> = const { Cell::new(Counts::ZERO) };
    }

    /// Counters for the current thread.
    pub(crate) fn counts() -> Counts {
        COUNTS.with(Cell::get)
    }

    fn bump(update: impl FnOnce(&mut Counts)) {
        COUNTS.with(|cell| {
            let mut counts = cell.get();
            update(&mut counts);
            cell.set(counts);
        });
    }

    pub(super) fn record_seek_directory_probe() {
        bump(|counts| counts.seek_directory_probes += 1);
    }

    pub(super) fn record_doc_id_call() {
        bump(|counts| counts.doc_id_calls += 1);
    }

    pub(super) fn record_successful_pair() {
        bump(|counts| counts.successful_pairs += 1);
    }

    pub(super) fn record_committed_jump(skipped: u64) {
        bump(|counts| {
            counts.committed_jumps += 1;
            counts.skipped_physical_rows += skipped;
        });
    }

    pub(super) fn record_terminal_finish() {
        bump(|counts| counts.terminal_finishes += 1);
    }

    /// Thread-bound RAII arm: zeroes the counters and restores the previous counts
    /// on drop, including while unwinding.
    #[derive(Debug)]
    pub(crate) struct Scope {
        previous: Counts,
        _thread_bound: PhantomData<Rc<()>>,
    }

    impl Scope {
        /// Arm observations for the current thread from a zero baseline.
        pub(crate) fn arm() -> Self {
            let previous = COUNTS.with(|cell| cell.replace(Counts::ZERO));
            Self {
                previous,
                _thread_bound: PhantomData,
            }
        }
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            let previous = self.previous;
            COUNTS.with(|cell| cell.set(previous));
        }
    }
}

/// Test-only witnesses for PERF-07-B postings-validation reuse.
///
/// The counters exist so the tests can prove, at the actual read sites, that a
/// certified document/frequency traversal performs no positional payload reads
/// and that validation/publication happens only on a complete clean traversal.
/// They are compiled out of every non-test build: there is no production
/// counter, metric or tracing hook.
#[cfg(test)]
pub(crate) mod perf07b_observation {
    use std::cell::Cell;

    thread_local! {
        static COUNTS: Cell<Counts> = const { Cell::new(Counts::ZERO) };
        static FORCE_VALIDATION: Cell<bool> = const { Cell::new(false) };
        static FAULT: Cell<Option<(FaultPoint, FaultAction)>> = const { Cell::new(None) };
    }

    /// Observed positional payload work, cache activity and publication events.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// Positional component varint attempts (including failing attempts).
        pub position_varints: u64,
        /// Positional payload bytes consumed, including partial error advancement.
        pub position_bytes: u64,
        /// Conversions that actually selected certified doc/frequency detail.
        pub cache_hits: u64,
        /// Ordinary cursors that first finished with a clean history.
        pub fully_validated_finishes: u64,
        /// Keys inserted into a resident table (duplicates excluded).
        pub inserted_keys: u64,
        /// First-time fixed-table admissions.
        pub cache_admissions: u64,
        /// Sticky optional capacity/accounting refusals.
        pub cache_refusals: u64,
        /// FIFO replacements of an occupied slot.
        pub cache_evictions: u64,
    }

    impl Counts {
        const ZERO: Self = Self {
            position_varints: 0,
            position_bytes: 0,
            cache_hits: 0,
            fully_validated_finishes: 0,
            inserted_keys: 0,
            cache_admissions: 0,
            cache_refusals: 0,
            cache_evictions: 0,
        };
    }

    /// The three authorized one-shot fault points of this feature.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum FaultPoint {
        /// After the table reservation and charge, before the allocation.
        TableAllocate,
        /// After the real bounded allocation, before the meter reconciliation.
        TableFinalize,
        /// At the start of one shared decoder body.
        ReadBody,
    }

    /// What an armed fault point does when it fires.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum FaultAction {
        /// Return the optional-table refusal path.
        Refuse,
        /// Panic (the tests catch it to prove cleanup).
        Panic,
    }

    /// Clear every counter for the current thread.
    ///
    /// This never clears a retained proof, an owner or an armed guard.
    pub(crate) fn reset() {
        COUNTS.with(|cell| cell.set(Counts::ZERO));
    }

    /// Counters for the current thread.
    pub(crate) fn counts() -> Counts {
        COUNTS.with(Cell::get)
    }

    fn bump(update: impl FnOnce(&mut Counts)) {
        COUNTS.with(|cell| {
            let mut counts = cell.get();
            update(&mut counts);
            cell.set(counts);
        });
    }

    pub(super) fn record_position_varint() {
        bump(|counts| counts.position_varints += 1);
    }

    pub(super) fn record_position_bytes(bytes: u64) {
        bump(|counts| counts.position_bytes += bytes);
    }

    pub(super) fn record_cache_hit() {
        bump(|counts| counts.cache_hits += 1);
    }

    pub(super) fn record_fully_validated_finish() {
        bump(|counts| counts.fully_validated_finishes += 1);
    }

    pub(super) fn record_inserted_key() {
        bump(|counts| counts.inserted_keys += 1);
    }

    pub(super) fn record_cache_admission() {
        bump(|counts| counts.cache_admissions += 1);
    }

    pub(super) fn record_cache_refusal() {
        bump(|counts| counts.cache_refusals += 1);
    }

    pub(super) fn record_cache_eviction() {
        bump(|counts| counts.cache_evictions += 1);
    }

    /// Whether the differential oracle seam currently forces ordinary
    /// doc/frequency validation. Only conversion consults it.
    pub(super) fn force_validation_armed() -> bool {
        FORCE_VALIDATION.with(Cell::get)
    }

    /// Fire the armed one-shot fault for `point`, returning whether an optional
    /// refusal was requested. Panic faults unwind from here.
    pub(super) fn fire_fault(point: FaultPoint) -> bool {
        let armed = FAULT.with(|cell| match cell.get() {
            Some((armed, action)) if armed == point => {
                cell.set(None);
                Some(action)
            }
            _ => None,
        });
        match armed {
            None => false,
            Some(FaultAction::Panic) => panic!("PERF07B injected panic at {point:?}"),
            Some(FaultAction::Refuse) => true,
        }
    }

    /// RAII arm that restores the previous force-validation setting.
    #[derive(Debug)]
    pub(crate) struct ForceValidationGuard {
        previous: bool,
    }

    impl ForceValidationGuard {
        /// Force ordinary doc/frequency validation until the guard drops.
        pub(crate) fn arm() -> Self {
            let previous = FORCE_VALIDATION.with(|cell| cell.replace(true));
            Self { previous }
        }
    }

    impl Drop for ForceValidationGuard {
        fn drop(&mut self) {
            FORCE_VALIDATION.with(|cell| cell.set(self.previous));
        }
    }

    /// RAII arm that restores the previous fault setting.
    #[derive(Debug)]
    pub(crate) struct FaultGuard {
        previous: Option<(FaultPoint, FaultAction)>,
    }

    impl FaultGuard {
        fn arm(point: FaultPoint, action: FaultAction) -> Self {
            let previous = FAULT.with(|cell| cell.replace(Some((point, action))));
            Self { previous }
        }

        /// Refuse the optional table after its reservation and charge.
        pub(crate) fn refuse_before_table_allocate() -> Self {
            Self::arm(FaultPoint::TableAllocate, FaultAction::Refuse)
        }

        /// Panic after the table reservation and charge.
        pub(crate) fn panic_before_table_allocate() -> Self {
            Self::arm(FaultPoint::TableAllocate, FaultAction::Panic)
        }

        /// Refuse publication through the real meter reconciliation.
        pub(crate) fn refuse_before_table_finalize() -> Self {
            Self::arm(FaultPoint::TableFinalize, FaultAction::Refuse)
        }

        /// Panic while the publication lock is held, after the allocation.
        pub(crate) fn panic_before_table_finalize() -> Self {
            Self::arm(FaultPoint::TableFinalize, FaultAction::Panic)
        }

        /// Panic at the start of one shared decoder body.
        pub(crate) fn panic_before_read_body() -> Self {
            Self::arm(FaultPoint::ReadBody, FaultAction::Panic)
        }
    }

    impl Drop for FaultGuard {
        fn drop(&mut self) {
            let previous = self.previous;
            FAULT.with(|cell| cell.set(previous));
        }
    }
}

/// Test-only witnesses for the adaptive compact encoder's structural cost
/// contract: one source validation, one enabled (measuring) validation, width
/// accounting calls, and exactly one admitted output buffer that never grows.
///
/// These prove named control-flow/allocation sites; they are not a heap
/// profiler and make no claim about total allocator activity. No production
/// counter, metric or tracing hook exists.
#[cfg(test)]
pub(crate) mod encode_observation {
    use std::cell::Cell;

    thread_local! {
        static STATE: Cell<Counts> = const { Cell::new(Counts {
            validation_calls: 0,
            compact_validation_calls: 0,
            width_calls: 0,
            compact_output_buffers: 0,
            initial_capacity: 0,
            final_capacity: 0,
        }) };
    }

    /// Accumulated encoder witnesses for the current thread.
    #[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// Entries into the shared source validator (both specializations).
        pub validation_calls: u64,
        /// Entries into the measuring specialization of the source validator.
        pub compact_validation_calls: u64,
        /// Calls to the private compact varint-width helper.
        pub width_calls: u64,
        /// Successful compact output-buffer admissions.
        pub compact_output_buffers: u64,
        /// Capacity after the single reservation.
        pub initial_capacity: usize,
        /// Capacity at the end of compact emission.
        pub final_capacity: usize,
    }

    /// Reset every witness to zero for the current thread.
    pub(crate) fn reset() {
        STATE.with(|cell| cell.set(Counts::default()));
    }

    /// Current witnesses for this thread.
    pub(crate) fn counts() -> Counts {
        STATE.with(Cell::get)
    }

    pub(super) fn record_validation_call() {
        STATE.with(|cell| {
            let mut counts = cell.get();
            counts.validation_calls += 1;
            cell.set(counts);
        });
    }

    pub(super) fn record_compact_validation_call() {
        STATE.with(|cell| {
            let mut counts = cell.get();
            counts.compact_validation_calls += 1;
            cell.set(counts);
        });
    }

    pub(super) fn record_width_call() {
        STATE.with(|cell| {
            let mut counts = cell.get();
            counts.width_calls += 1;
            cell.set(counts);
        });
    }

    pub(super) fn record_compact_output_buffer(capacity: usize) {
        STATE.with(|cell| {
            let mut counts = cell.get();
            counts.compact_output_buffers += 1;
            counts.initial_capacity = capacity;
            cell.set(counts);
        });
    }

    pub(super) fn record_final_capacity(capacity: usize) {
        STATE.with(|cell| {
            let mut counts = cell.get();
            counts.final_capacity = capacity;
            cell.set(counts);
        });
    }

    /// Test-only access to the private varint-width helper.
    pub(crate) fn test_varint_len(value: u64) -> u64 {
        super::compact_varint_len(value)
    }

    /// Test-only access to the private checked-total helper.
    pub(crate) fn test_total_len(
        header: u64,
        docs: u64,
        freqs: u64,
        positions: u64,
    ) -> super::SegmentResult<u64> {
        super::compact_total_len(
            header,
            super::CompactLengths {
                docs,
                freqs,
                positions,
            },
        )
    }
}

#[cfg(test)]
mod perf07g_tests;
