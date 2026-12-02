//! Immutable versioned segment and manifest codecs (PR 5).
//!
//! This module owns byte-level encoding/decoding for immutable segments,
//! manifests, positional postings, typed columns, stored source, conservative
//! bounds and sorted doc-id remapping. It deliberately does **not** implement a
//! production writer, commit/publication protocol, reader generation, refresh,
//! recovery, PIT, query execution, remote ObjectStore/RustFS bootstrap, or
//! distributed/vector functionality.

pub mod bounds;
pub mod build;
pub mod column;
mod decode_budget;
pub mod dictionary;
pub(crate) mod docs_postings;
pub mod error;
pub mod format;
pub(crate) mod json_paths;
pub mod limits;
pub(crate) mod live_docs;
pub mod manifest;
pub(crate) mod metadata;
pub mod model;
pub mod norms;
pub mod postings;
pub mod reader;
pub mod remap;
pub mod schema;
pub mod spatial;
pub mod stored;
pub(crate) mod stored_blocks;
pub mod value;

#[cfg(test)]
mod perf07e_tests;
#[cfg(test)]
mod tests;

pub use bounds::{GeoBounds, TimeBounds};
pub use build::{BuiltSegment, Layout, SegmentBuilder};
pub use column::{
    ColumnReader, GROUP_STATE_MISSING, GROUP_STATE_NULL, GROUP_STATE_VALUE, GroupComponent,
    encode_group_key,
};
pub use dictionary::{DictionaryEntry, DictionaryReader};
pub use error::{SegmentError, SegmentResult};
pub use format::{
    ContainerBuilder, ContainerKind, ContainerView, SectionEntry, SectionInput, SectionKind,
    parse_container,
};
pub(crate) use json_paths::JsonNode;
pub(crate) use json_paths::{
    JsonFieldOccurrences, JsonOccurrence, JsonPathsReader, JsonScalar, MAX_JSON_PATH_DEPTH,
    MAX_JSON_PATH_MEMBER_BYTES, ScratchCharge, encode_json_paths, extract_field_paths,
    extract_field_paths_charged, node_is_array, node_is_null, node_matches_scalar,
    node_to_field_value, occurrence_is_immediate_index_child, occurrence_matches_range,
    path_equals, path_matches, push_occurrence,
};
pub use limits::SegmentLimits;
pub use manifest::{Manifest, ManifestSegmentRef, MutationStateRef};
pub use model::SegmentDocument;
pub use norms::{
    FIELD_NORMS_PAYLOAD_VERSION, FieldNorms, FieldNormsReader, encode_field_norms,
    scoring_field_ids,
};
pub use postings::{DocIdPosting, DocIdPostingsReader, Occurrence, Posting, PostingsReader};
pub use reader::{SegmentReader, verify_bytes};
pub use remap::DocRemap;
pub use schema::{CodecField, CodecSchema, FieldBinding};
pub use spatial::{
    ABSENT_INDEX, SPATIAL_NODE_BYTES, SPATIAL_POINTS_VERSION, SpatialField, SpatialFieldInput,
    SpatialIndex, SpatialNode, SpatialPoint, encode_spatial,
};
pub use stored::StoredRecord;
pub use value::{STATE_ABSENT, STATE_EMPTY_MULTI, STATE_EXPLICIT_NULL, STATE_MULTI, STATE_SINGLE};
