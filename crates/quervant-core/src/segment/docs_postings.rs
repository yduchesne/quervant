//! True document-ID-only postings (PERF-07-E v1).
//!
//! A `Docs`-detail field retains exactly the documents that contain the term.
//! There is no frequency total, no frequency stream, no positional stream and no
//! hidden occurrence array: the capability is physically absent from the bytes,
//! so a reader can never fabricate a frequency or a position.
//!
//! ## Wire layout (all v1)
//!
//! Little-endian fixed integers; unsigned LEB128 varints via the shared
//! canonical writer/reader.
//!
//! | Count | Marker | Header before the document stream |
//! | ---: | ---: | --- |
//! | 1 | `8` | `marker:u8, version:u8=1, doc_stream_len:varint` |
//! | 2-128 | `9` | `marker:u8, version:u8=1, posting_doc_count:varint, doc_stream_len:varint` |
//! | >128 | `10` | 32-byte blocked header |
//!
//! The blocked header is `marker:u8, version:u8=1, flags:u16=0,
//! block_docs:u32=128, block_count:u32=ceil(count/128), reserved:u32=0,
//! posting_doc_count:u64, doc_stream_len:u64`. After the document stream follow
//! exactly `block_count` 24-byte directory entries
//! `(first_doc_id:u64, first_posting_ordinal:u64, document_stream_offset:u64)`
//! whose offsets are relative to the document stream.
//!
//! A singleton or short list starts with an absolute document id and continues
//! with strictly positive deltas. A blocked list starts each 128-document block
//! with an absolute id and continues with strictly positive deltas inside the
//! block; global order stays strictly increasing across block boundaries.

use super::error::{SegmentError, SegmentResult};
use super::format::{ByteReader, ByteWriter, count_min_bytes};
use super::limits::SegmentLimits;
use super::postings::compact_varint_len;

/// Bounded error context for every document-only structural failure.
const DOCS_CONTEXT: &str = "document-only postings";

/// Document-only payload version. Exactly one version exists.
const DOCS_PAYLOAD_VERSION: u8 = 1;
/// True document-only singleton marker.
const DOCS_SINGLETON: u8 = 8;
/// True document-only short (2..=128 documents) marker.
const DOCS_SHORT: u8 = 9;
/// True document-only blocked marker.
const DOCS_BLOCKED: u8 = 10;
/// Documents per blocked directory entry.
pub(super) const DOCS_BLOCK_DOCS: u32 = 128;
/// Documents per blocked directory entry as `u64`.
const DOCS_BLOCK_DOCS_U64: u64 = DOCS_BLOCK_DOCS as u64;
/// Largest document count encoded by the short representation.
const DOCS_SHORT_MAX: u64 = 128;
/// Exact blocked header length.
const DOCS_BLOCKED_HEADER_BYTES: usize = 32;
/// Exact blocked directory entry length.
const DOCS_DIRECTORY_ENTRY_BYTES: usize = 24;

fn docs_corrupt(detail: &'static str) -> SegmentError {
    SegmentError::Corrupt {
        context: DOCS_CONTEXT,
        detail: detail.to_owned(),
    }
}

/// Whether `marker` belongs to the true document-only family.
#[must_use]
pub(crate) const fn is_doc_id_marker(marker: u8) -> bool {
    marker == DOCS_SINGLETON || marker == DOCS_SHORT || marker == DOCS_BLOCKED
}

/// Encode one term's true document-ID-only payload (version 1).
///
/// The exact output length is computed and admitted before the single output
/// buffer is reserved, so an oversized term fails with
/// [`SegmentError::LimitExceeded`] instead of attempting the allocation. Input is
/// validated, never sorted or repaired.
pub(crate) fn encode_doc_id_postings_block(
    segment_doc_count: u64,
    doc_ids: &[u64],
    limits: &SegmentLimits,
) -> SegmentResult<Vec<u8>> {
    let posting_doc_count = doc_ids.len() as u64;
    if posting_doc_count > limits.max_postings_per_term() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.max_postings_per_term(),
            requested: posting_doc_count,
        });
    }
    if posting_doc_count == 0 {
        return Err(docs_corrupt("empty term postings"));
    }
    if posting_doc_count > segment_doc_count {
        return Err(docs_corrupt("posting count exceeds segment doc count"));
    }
    let blocked = posting_doc_count > DOCS_SHORT_MAX;
    // Validate ordering/range and measure the document stream in one walk. A
    // blocked list restarts with an absolute id at every 128-document boundary,
    // so the measured width must follow the same rule as the emitter.
    let mut doc_stream_len = 0u64;
    let mut previous: Option<u64> = None;
    for (index, &doc_id) in doc_ids.iter().enumerate() {
        if doc_id >= segment_doc_count {
            return Err(docs_corrupt("doc id out of range"));
        }
        // Global strict ordering is independent of the encoding width. A block
        // restart re-encodes an absolute id but must still be strictly greater
        // than its predecessor, so the guard applies at every non-first ordinal.
        if let Some(previous) = previous {
            if doc_id <= previous {
                return Err(SegmentError::NonMonotoneDocId {
                    previous,
                    next: doc_id,
                });
            }
        }
        let at_block_start = blocked && (index as u64) % DOCS_BLOCK_DOCS_U64 == 0;
        let encoded_value = match previous {
            None => doc_id,
            Some(_) if at_block_start => doc_id,
            Some(previous) => doc_id - previous,
        };
        doc_stream_len = doc_stream_len
            .checked_add(compact_varint_len(encoded_value))
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        previous = Some(doc_id);
    }

    let block_count = if blocked {
        posting_doc_count.div_ceil(DOCS_BLOCK_DOCS_U64)
    } else {
        0
    };
    let header_len = if blocked {
        DOCS_BLOCKED_HEADER_BYTES as u64
    } else if posting_doc_count == 1 {
        2 + compact_varint_len(doc_stream_len)
    } else {
        2 + compact_varint_len(posting_doc_count) + compact_varint_len(doc_stream_len)
    };
    let directory_len = block_count
        .checked_mul(DOCS_DIRECTORY_ENTRY_BYTES as u64)
        .ok_or_else(|| docs_corrupt("length overflow"))?;
    let mut total = header_len;
    for part in [doc_stream_len, directory_len] {
        total = total
            .checked_add(part)
            .ok_or_else(|| docs_corrupt("length overflow"))?;
    }
    if total > limits.max_single_allocation() {
        return Err(SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total,
        });
    }
    let total_bytes = usize::try_from(total).map_err(|_| docs_corrupt("length overflow"))?;
    let mut writer =
        ByteWriter::try_with_capacity(total_bytes).map_err(|_| SegmentError::LimitExceeded {
            limit: limits.max_single_allocation(),
            requested: total,
        })?;

    if blocked {
        writer.u8(DOCS_BLOCKED);
        writer.u8(DOCS_PAYLOAD_VERSION);
        writer.u16(0); // flags
        writer.u32(DOCS_BLOCK_DOCS);
        writer.u32(
            u32::try_from(block_count).map_err(|_| SegmentError::LimitExceeded {
                limit: u64::from(u32::MAX),
                requested: block_count,
            })?,
        );
        writer.u32(0); // reserved
        writer.u64(posting_doc_count);
        writer.u64(doc_stream_len);
    } else if posting_doc_count == 1 {
        writer.u8(DOCS_SINGLETON);
        writer.u8(DOCS_PAYLOAD_VERSION);
        writer.varint(doc_stream_len);
    } else {
        writer.u8(DOCS_SHORT);
        writer.u8(DOCS_PAYLOAD_VERSION);
        writer.varint(posting_doc_count);
        writer.varint(doc_stream_len);
    }

    previous = None;
    for (index, &doc_id) in doc_ids.iter().enumerate() {
        let at_block_start = blocked && (index as u64) % DOCS_BLOCK_DOCS_U64 == 0;
        match (at_block_start, previous) {
            (false, Some(previous)) => writer.varint(doc_id - previous),
            _ => writer.varint(doc_id),
        }
        previous = Some(doc_id);
    }
    debug_assert_eq!(
        writer.len(),
        usize::try_from(header_len + doc_stream_len).unwrap_or(usize::MAX)
    );

    if blocked {
        // Bounded second scan: emit the directory without a scratch vector.
        let mut offset = 0u64;
        for entry_index in 0..block_count {
            let ordinal = entry_index * DOCS_BLOCK_DOCS_U64;
            let first_doc_id = doc_ids[ordinal as usize];
            writer.u64(first_doc_id);
            writer.u64(ordinal);
            writer.u64(offset);
            let block_end = (ordinal + DOCS_BLOCK_DOCS_U64).min(posting_doc_count);
            // Each block begins with the absolute id; later ids are deltas.
            offset = offset
                .checked_add(compact_varint_len(first_doc_id))
                .ok_or_else(|| docs_corrupt("length overflow"))?;
            let mut inner_previous = first_doc_id;
            for index in (ordinal + 1)..block_end {
                let doc_id = doc_ids[index as usize];
                offset = offset
                    .checked_add(compact_varint_len(doc_id - inner_previous))
                    .ok_or_else(|| docs_corrupt("length overflow"))?;
                inner_previous = doc_id;
            }
        }
        debug_assert_eq!(offset, doc_stream_len);
    }
    debug_assert_eq!(writer.len(), total_bytes);
    Ok(writer.into_vec())
}

/// A borrowed document-only directory entry, parsed on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DocBlockEntry {
    first_doc_id: u64,
    first_posting_ordinal: u64,
    doc_stream_offset: u64,
}

/// A borrowed, validated document-ID-only cursor.
///
/// Every field borrows the verified owner's immutable bytes. No allocation is
/// proportional to a declared count; constructing this type parses only the
/// bounded header and (for blocked payloads) validates the fixed-size directory.
#[derive(Debug)]
pub(super) struct DocIdPostingsDecoder<'a> {
    docs: ByteReader<'a>,
    directory: &'a [u8],
    block_count: u32,
    posting_doc_count: u64,
    segment_doc_count: u64,
    docs_read: u64,
    previous_doc: Option<u64>,
    finished: bool,
    /// Latched by every non-cancellation traversal, limit or terminal error.
    failed: bool,
    limits: SegmentLimits,
    doc_stream_len: u64,
    /// Exact byte position where the document stream starts.
    stream_start: u64,
    blocked: bool,
}

impl<'a> DocIdPostingsDecoder<'a> {
    /// Parse and validate a document-only payload against its exact supplied
    /// slice.
    pub(super) fn new(
        bytes: &'a [u8],
        segment_doc_count: u64,
        limits: &SegmentLimits,
    ) -> SegmentResult<Self> {
        let mut reader = ByteReader::new(bytes);
        let marker = reader.u8("document-only marker")?;
        if !is_doc_id_marker(marker) {
            return Err(docs_corrupt("invalid occurrence marker"));
        }
        let version = reader.u8("document-only version")?;
        if version != DOCS_PAYLOAD_VERSION {
            return Err(docs_corrupt("unsupported payload version"));
        }
        let blocked = marker == DOCS_BLOCKED;
        // The byte layout decides when a field can be read; the semantic checks on
        // the values already in locals follow the documented capability order:
        // canonical count, fixed per-term maximum, segment count, then the blocked
        // header fields, then geometry, extent and minimum stream length.
        let mut block_count = 0u32;
        let mut flags = 0u16;
        let mut block_docs = 0u32;
        let mut reserved = 0u32;
        let posting_doc_count = match marker {
            DOCS_SINGLETON => 1,
            DOCS_SHORT => {
                let declared = reader.varint("document-only count")?;
                if !(2..=DOCS_SHORT_MAX).contains(&declared) {
                    return Err(docs_corrupt("noncanonical compact posting count"));
                }
                declared
            }
            _ => {
                flags = reader.u16("document-only header")?;
                block_docs = reader.u32("document-only header")?;
                let declared_blocks = reader.u32("document-only header")?;
                reserved = reader.u32("document-only header")?;
                let declared = reader.u64("document-only count")?;
                if declared <= DOCS_SHORT_MAX {
                    return Err(docs_corrupt("noncanonical blocked posting count"));
                }
                block_count = declared_blocks;
                declared
            }
        };
        if posting_doc_count > limits.max_postings_per_term() {
            return Err(SegmentError::LimitExceeded {
                limit: limits.max_postings_per_term(),
                requested: posting_doc_count,
            });
        }
        if posting_doc_count > segment_doc_count {
            return Err(docs_corrupt("posting count exceeds segment doc count"));
        }
        if blocked {
            if flags != 0 {
                return Err(SegmentError::UnknownFlags {
                    context: DOCS_CONTEXT,
                    flags: u64::from(flags),
                });
            }
            if reserved != 0 {
                return Err(docs_corrupt("reserved field nonzero"));
            }
            if block_docs != DOCS_BLOCK_DOCS {
                return Err(docs_corrupt("invalid block_docs"));
            }
            let expected_blocks = posting_doc_count.div_ceil(DOCS_BLOCK_DOCS_U64);
            if u64::from(block_count) != expected_blocks {
                return Err(docs_corrupt("block count mismatch"));
            }
        }
        let doc_stream_len = if blocked {
            reader.u64("document-only stream length")?
        } else {
            reader.varint("document-only stream length")?
        };
        let header_end =
            u64::try_from(reader.position()).map_err(|_| docs_corrupt("length overflow"))?;
        let directory_len = u64::from(block_count)
            .checked_mul(DOCS_DIRECTORY_ENTRY_BYTES as u64)
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        let mut declared_total = header_end;
        for part in [doc_stream_len, directory_len] {
            declared_total = declared_total
                .checked_add(part)
                .ok_or_else(|| docs_corrupt("length overflow"))?;
        }
        if declared_total != bytes.len() as u64 {
            return Err(docs_corrupt("extent length mismatch"));
        }
        let stream_start =
            usize::try_from(header_end).map_err(|_| docs_corrupt("length overflow"))?;
        let stream_end = stream_start
            .checked_add(
                usize::try_from(doc_stream_len).map_err(|_| docs_corrupt("length overflow"))?,
            )
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        let directory_end = stream_end
            .checked_add(
                usize::try_from(directory_len).map_err(|_| docs_corrupt("length overflow"))?,
            )
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        if directory_end != bytes.len() {
            return Err(docs_corrupt("extent length mismatch"));
        }
        // Minimum one encoded byte per posting; reached only once the declared
        // extent exactly matches the supplied slice.
        if doc_stream_len < posting_doc_count {
            return Err(docs_corrupt("doc stream too short"));
        }
        let directory = &bytes[stream_end..directory_end];
        let decoder = Self {
            docs: ByteReader::new(&bytes[stream_start..stream_end]),
            directory,
            block_count,
            posting_doc_count,
            segment_doc_count,
            docs_read: 0,
            previous_doc: None,
            finished: false,
            failed: false,
            limits: *limits,
            doc_stream_len,
            stream_start: header_end,
            blocked,
        };
        decoder.validate_directory()?;
        Ok(decoder)
    }

    /// Validate every blocked directory entry using borrowed bytes only.
    fn validate_directory(&self) -> SegmentResult<()> {
        if !self.blocked {
            return Ok(());
        }
        // A blocked payload has at least one entry, so the minimum declared
        // document stream is bounded by the per-posting minimum already checked.
        count_min_bytes(
            "document-only directory",
            u64::from(self.block_count),
            DOCS_DIRECTORY_ENTRY_BYTES as u64,
            self.directory.len() as u64,
        )?;
        let mut previous: Option<DocBlockEntry> = None;
        for index in 0..self.block_count {
            let entry = self.block_entry(index)?;
            let expected_ordinal = u64::from(index)
                .checked_mul(DOCS_BLOCK_DOCS_U64)
                .ok_or_else(|| docs_corrupt("length overflow"))?;
            if entry.first_posting_ordinal != expected_ordinal {
                return Err(docs_corrupt("block ordinal mismatch"));
            }
            if entry.first_doc_id >= self.segment_doc_count {
                return Err(docs_corrupt("block first doc id out of range"));
            }
            match previous {
                None => {
                    if entry.doc_stream_offset != 0 {
                        return Err(docs_corrupt("block doc offset not canonical"));
                    }
                }
                Some(previous) => {
                    if entry.first_doc_id <= previous.first_doc_id {
                        return Err(docs_corrupt("block first doc id not ascending"));
                    }
                    if entry.doc_stream_offset <= previous.doc_stream_offset {
                        return Err(docs_corrupt("block doc offset not ascending"));
                    }
                    if entry.doc_stream_offset >= self.doc_stream_len {
                        return Err(docs_corrupt("block doc offset out of range"));
                    }
                }
            }
            previous = Some(entry);
        }
        Ok(())
    }

    fn block_entry(&self, index: u32) -> SegmentResult<DocBlockEntry> {
        if index >= self.block_count {
            return Err(docs_corrupt("block directory index out of range"));
        }
        let base = (index as usize)
            .checked_mul(DOCS_DIRECTORY_ENTRY_BYTES)
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        let end = base
            .checked_add(DOCS_DIRECTORY_ENTRY_BYTES)
            .ok_or_else(|| docs_corrupt("length overflow"))?;
        let slice = self
            .directory
            .get(base..end)
            .ok_or_else(|| docs_corrupt("block directory truncated"))?;
        let mut reader = ByteReader::new(slice);
        Ok(DocBlockEntry {
            first_doc_id: reader.u64("document-only directory")?,
            first_posting_ordinal: reader.u64("document-only directory")?,
            doc_stream_offset: reader.u64("document-only directory")?,
        })
    }

    /// Number of documents containing the term.
    #[must_use]
    pub(super) const fn posting_doc_count(&self) -> u64 {
        self.posting_doc_count
    }

    /// Decode the next document id.
    ///
    /// Cancellation is polled first, including after EOF. A cancellation consumes
    /// no data and never sets the failure latch. Every other traversal, limit or
    /// terminal error latches this cursor permanently.
    pub(super) fn next_with(
        &mut self,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> SegmentResult<Option<u64>> {
        if cancel.is_cancelled() {
            return Err(SegmentError::Cancelled);
        }
        if self.failed {
            return Err(docs_corrupt("cursor previously failed"));
        }
        let result = self.next_body_with(cancel);
        match &result {
            Ok(_) => {}
            Err(SegmentError::Cancelled) => {}
            Err(_) => {
                self.failed = true;
            }
        }
        result
    }

    fn next_body_with(
        &mut self,
        cancel: &dyn crate::analysis::Cancellation,
    ) -> SegmentResult<Option<u64>> {
        if self.finished {
            return Ok(None);
        }
        if self.docs_read == self.posting_doc_count {
            self.finish()?;
            return Ok(None);
        }
        self.limits.check_entries(self.docs_read + 1)?;
        if cancel.is_cancelled() {
            return Err(SegmentError::Cancelled);
        }
        let at_block_start = self.blocked && self.docs_read % DOCS_BLOCK_DOCS_U64 == 0;
        let doc_id = if at_block_start {
            let block_index = u32::try_from(self.docs_read / DOCS_BLOCK_DOCS_U64)
                .map_err(|_| docs_corrupt("length overflow"))?;
            let entry = self.block_entry(block_index)?;
            let actual = self
                .stream_start
                .checked_add(
                    u64::try_from(self.docs.position())
                        .map_err(|_| docs_corrupt("length overflow"))?,
                )
                .ok_or_else(|| docs_corrupt("length overflow"))?;
            let expected = self
                .stream_start
                .checked_add(entry.doc_stream_offset)
                .ok_or_else(|| docs_corrupt("length overflow"))?;
            if actual != expected {
                return Err(docs_corrupt("block doc offset mismatch"));
            }
            #[cfg(test)]
            perf07e_observation::record_doc_id_varint();
            let absolute = self.docs.varint("document-only doc id")?;
            if absolute != entry.first_doc_id {
                return Err(docs_corrupt("block first doc id mismatch"));
            }
            if let Some(previous) = self.previous_doc {
                if absolute <= previous {
                    return Err(SegmentError::NonMonotoneDocId {
                        previous,
                        next: absolute,
                    });
                }
            }
            absolute
        } else {
            #[cfg(test)]
            perf07e_observation::record_doc_id_varint();
            let delta = self.docs.varint("document-only doc id")?;
            match self.previous_doc {
                None => delta,
                Some(previous) => {
                    if delta == 0 {
                        return Err(SegmentError::NonMonotoneDocId {
                            previous,
                            next: previous,
                        });
                    }
                    previous
                        .checked_add(delta)
                        .ok_or_else(|| docs_corrupt("doc id overflow"))?
                }
            }
        };
        if doc_id >= self.segment_doc_count {
            return Err(docs_corrupt("doc id out of range"));
        }
        if let Some(previous) = self.previous_doc {
            if doc_id <= previous {
                return Err(SegmentError::NonMonotoneDocId {
                    previous,
                    next: doc_id,
                });
            }
        }
        self.docs_read += 1;
        self.previous_doc = Some(doc_id);
        Ok(Some(doc_id))
    }

    /// Require complete stream exhaustion, then publish `finished`.
    fn finish(&mut self) -> SegmentResult<()> {
        if !self.docs.is_empty() {
            return Err(docs_corrupt("doc stream trailing bytes"));
        }
        self.finished = true;
        Ok(())
    }
}

/// Test-only witnesses at the two new document-only decode sites and at the
/// existing shared frequency read.
///
/// These count actual operation entries so the F08 quantitative rows can prove,
/// for example, that a document-ID view performs no frequency read. There is no
/// production counter, metric or tracing hook; the frozen PERF-07-B `Counts`
/// struct is unchanged.
#[cfg(test)]
pub(crate) mod perf07e_observation {
    use std::cell::Cell;

    thread_local! {
        static DOC_ID_VARINTS: Cell<u64> = const { Cell::new(0) };
        static FREQUENCY_CALLS: Cell<u64> = const { Cell::new(0) };
    }

    pub(crate) fn reset() {
        DOC_ID_VARINTS.with(|cell| cell.set(0));
        FREQUENCY_CALLS.with(|cell| cell.set(0));
    }

    /// `(document_id_varints, frequency_calls)` for the current thread.
    pub(crate) fn counts() -> (u64, u64) {
        (
            DOC_ID_VARINTS.with(Cell::get),
            FREQUENCY_CALLS.with(Cell::get),
        )
    }

    pub(crate) fn record_doc_id_varint() {
        DOC_ID_VARINTS.with(|cell| cell.set(cell.get() + 1));
    }

    pub(crate) fn record_frequency_call() {
        FREQUENCY_CALLS.with(|cell| cell.set(cell.get() + 1));
    }
}
