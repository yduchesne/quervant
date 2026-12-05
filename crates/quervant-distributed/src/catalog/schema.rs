//! Canonical core schema descriptors for the catalog (D02 §4.3).
//!
//! The catalog does **not** define a schema format. It persists the core
//! crate's own canonical [`CodecSchema`] bytes plus their SHA-256 fingerprint,
//! and it re-derives those bytes on every read to prove they are canonical and
//! compatible with the pinned built-in analyzer registry. A structurally valid
//! descriptor that does not round-trip byte-for-byte is rejected, never
//! silently reinterpreted.

use std::fmt;

use quervant_core::analysis::AnalyzerRegistry;
use quervant_core::analysis::registry::SchemaAnalyzerBindings;
use quervant_core::contract::document::Cardinality;
use quervant_core::contract::schema::{FieldDefinition, PostingsDetail, Schema};
use quervant_core::contract::value::FieldType;
use quervant_core::segment::limits::SegmentLimits;
use quervant_core::segment::schema::{CodecSchema, FieldBinding};
use sha2::{Digest, Sha256};

use super::types::{CatalogError, CatalogResult};

/// Maximum admitted fields per schema.
pub const MAX_FIELDS: usize = 128;
/// Maximum admitted field-name length in bytes.
pub const MAX_FIELD_NAME_BYTES: usize = 128;
/// Maximum admitted analyzer/normalizer id length in bytes.
pub const MAX_ANALYZER_ID_BYTES: usize = 64;
/// Maximum admitted canonical descriptor length in bytes.
pub const MAX_DESCRIPTOR_BYTES: usize = 32_768;

/// The exact bounded decoder policy used for catalog schema descriptors.
#[must_use]
pub fn catalog_segment_limits() -> SegmentLimits {
    SegmentLimits::new()
        .with_max_decoded_entries(MAX_FIELDS as u64)
        .with_max_single_allocation(1_048_576)
        .with_max_section_decode_bytes(1_048_576)
}

/// A validated, canonical core schema descriptor.
#[derive(Clone)]
pub struct SchemaDescriptor {
    bytes: Vec<u8>,
    sha: [u8; 32],
}

impl PartialEq for SchemaDescriptor {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl Eq for SchemaDescriptor {}

impl fmt::Debug for SchemaDescriptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SchemaDescriptor")
            .field("len", &self.bytes.len())
            .field("sha", &hex(&self.sha))
            .finish()
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn map_segment_error(error: quervant_core::segment::error::SegmentError) -> CatalogError {
    use quervant_core::segment::error::SegmentError;
    match error {
        SegmentError::LimitExceeded { .. } => CatalogError::LimitExceeded,
        _ => CatalogError::InvalidInput,
    }
}

impl SchemaDescriptor {
    /// Build the canonical descriptor from a validated core schema.
    ///
    /// This enforces the catalog admission bounds and the conservative D02
    /// rule that an *indexed* text field must name an explicit analyzer and an
    /// *indexed* keyword field must name an explicit normalizer.
    pub fn from_schema(schema: &Schema) -> CatalogResult<Self> {
        Self::validate_admission(schema)?;
        let registry = AnalyzerRegistry::builtin();
        let bindings = SchemaAnalyzerBindings::resolve(schema, &registry)
            .map_err(|_| CatalogError::InvalidInput)?;
        let codec = CodecSchema::from_contract(schema, &bindings).map_err(map_segment_error)?;
        let bytes = codec.encode().map_err(map_segment_error)?;
        if bytes.is_empty() || bytes.len() > MAX_DESCRIPTOR_BYTES {
            return Err(CatalogError::LimitExceeded);
        }
        // Prove the fresh canonical bytes round-trip and reconstruct exactly.
        let descriptor = Self::decode_checked(&bytes, None)?;
        let reconstructed = descriptor.to_schema()?;
        if &reconstructed != schema || descriptor.bytes() != bytes.as_slice() {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(descriptor)
    }

    fn validate_admission(schema: &Schema) -> CatalogResult<()> {
        if schema.field_count() == 0 {
            return Err(CatalogError::InvalidInput);
        }
        if schema.field_count() > MAX_FIELDS {
            return Err(CatalogError::LimitExceeded);
        }
        for field in schema.fields() {
            let name = field.name.as_bytes();
            if name.is_empty() {
                return Err(CatalogError::InvalidInput);
            }
            if name.len() > MAX_FIELD_NAME_BYTES {
                return Err(CatalogError::LimitExceeded);
            }
            if name.contains(&0) {
                return Err(CatalogError::InvalidInput);
            }
            for binding in [field.analyzer.as_ref(), field.normalizer.as_ref()]
                .into_iter()
                .flatten()
            {
                let bytes = binding.as_bytes();
                if bytes.is_empty() || !bytes.is_ascii() {
                    return Err(CatalogError::InvalidInput);
                }
                if bytes.len() > MAX_ANALYZER_ID_BYTES {
                    return Err(CatalogError::LimitExceeded);
                }
            }
            // D02 conservative admission: no implicit analyzer/normalizer.
            if field.options.indexed
                && field.field_type == FieldType::Text
                && field.analyzer.is_none()
            {
                return Err(CatalogError::InvalidInput);
            }
            if field.options.indexed
                && field.field_type == FieldType::Keyword
                && field.normalizer.is_none()
            {
                return Err(CatalogError::InvalidInput);
            }
        }
        Ok(())
    }

    /// The single bounded persisted-descriptor decoder used by every read path.
    fn decode_checked(bytes: &[u8], expected_sha: Option<&[u8; 32]>) -> CatalogResult<Self> {
        if bytes.len() < 2 || bytes.len() > MAX_DESCRIPTOR_BYTES {
            return Err(CatalogError::CorruptMetadata);
        }
        // Verify the fingerprint BEFORE any parse or field-driven allocation.
        let digest = Sha256::digest(bytes);
        let mut sha = [0u8; 32];
        sha.copy_from_slice(&digest);
        if expected_sha.is_some_and(|expected| expected != &sha) {
            return Err(CatalogError::CorruptMetadata);
        }
        let version = u16::from_le_bytes([bytes[0], bytes[1]]);
        if version != 1 && version != 2 {
            // A recognized envelope with an unsupported descriptor version is
            // not corruption; it must never be reinterpreted.
            return Err(CatalogError::UnsupportedFormat);
        }
        let limits = catalog_segment_limits();
        let codec =
            CodecSchema::decode(bytes, &limits).map_err(|_| CatalogError::CorruptMetadata)?;
        if codec.encode().map_err(|_| CatalogError::CorruptMetadata)? != bytes {
            return Err(CatalogError::CorruptMetadata);
        }
        let schema = rebuild_schema(&codec)?;
        // Persisted descriptors obey the SAME admission rules as creation.
        Self::validate_admission(&schema).map_err(|_| CatalogError::CorruptMetadata)?;
        let registry = AnalyzerRegistry::builtin();
        let bindings = SchemaAnalyzerBindings::resolve(&schema, &registry)
            .map_err(|_| CatalogError::IncompatibleSchema)?;
        let recanonical = CodecSchema::from_contract(&schema, &bindings)
            .map_err(|_| CatalogError::CorruptMetadata)?;
        // Structural comparison first: noncanonical order/ids is corruption.
        if !structural_eq(&codec, &recanonical) {
            return Err(CatalogError::CorruptMetadata);
        }
        verify_bindings(&codec, &recanonical)?;
        if recanonical
            .encode()
            .map_err(|_| CatalogError::CorruptMetadata)?
            != bytes
        {
            return Err(CatalogError::CorruptMetadata);
        }
        Ok(Self {
            bytes: bytes.to_vec(),
            sha,
        })
    }

    /// Decode and fully validate persisted descriptor bytes.
    pub fn decode(bytes: &[u8]) -> CatalogResult<Self> {
        Self::decode_checked(bytes, None)
    }

    /// Decode persisted bytes and require the stored fingerprint to match.
    pub fn decode_with_sha(bytes: &[u8], expected_sha: &[u8; 32]) -> CatalogResult<Self> {
        Self::decode_checked(bytes, Some(expected_sha))
    }

    /// The canonical core descriptor bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The SHA-256 fingerprint of [`Self::bytes`].
    #[must_use]
    pub const fn sha(&self) -> &[u8; 32] {
        &self.sha
    }

    /// The canonical bytes length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the descriptor is empty (never, for a valid descriptor).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Reconstruct the exact core [`Schema`] this descriptor represents.
    pub fn to_schema(&self) -> CatalogResult<Schema> {
        let limits = catalog_segment_limits();
        let codec =
            CodecSchema::decode(&self.bytes, &limits).map_err(|_| CatalogError::CorruptMetadata)?;
        rebuild_schema(&codec)
    }
}

fn structural_eq(a: &CodecSchema, b: &CodecSchema) -> bool {
    a.primary_timestamp() == b.primary_timestamp()
        && a.fields().len() == b.fields().len()
        && a.fields().iter().zip(b.fields()).all(|(left, right)| {
            left.id == right.id
                && left.name == right.name
                && left.field_type == right.field_type
                && left.cardinality == right.cardinality
                && left.options == right.options
                && left.postings_detail == right.postings_detail
        })
}

fn rebuild_schema(codec: &CodecSchema) -> CatalogResult<Schema> {
    let mut definitions = Vec::with_capacity(codec.fields().len());
    for field in codec.fields() {
        let mut definition = FieldDefinition::new(
            field.name.clone(),
            field.field_type,
            field.cardinality,
            field.options,
        )
        .with_postings_detail(field.postings_detail);
        if let Some(binding) = &field.analyzer {
            definition = definition.with_analyzer(binding.id.clone());
        }
        if let Some(binding) = &field.normalizer {
            definition = definition.with_normalizer(binding.id.clone());
        }
        definitions.push(definition);
    }
    let primary = codec
        .primary_timestamp()
        .and_then(|id| codec.field(id))
        .map(|field| field.name.clone());
    Schema::new(definitions, primary).map_err(|_| CatalogError::CorruptMetadata)
}

fn verify_bindings(persisted: &CodecSchema, resolved: &CodecSchema) -> CatalogResult<()> {
    for (left, right) in persisted.fields().iter().zip(resolved.fields()) {
        compare_binding(left.analyzer.as_ref(), right.analyzer.as_ref())?;
        compare_binding(left.normalizer.as_ref(), right.normalizer.as_ref())?;
    }
    Ok(())
}

fn compare_binding(
    persisted: Option<&FieldBinding>,
    resolved: Option<&FieldBinding>,
) -> CatalogResult<()> {
    match (persisted, resolved) {
        (None, None) => Ok(()),
        (Some(left), Some(right)) => {
            if left.id != right.id || left.version != right.version {
                return Err(CatalogError::IncompatibleSchema);
            }
            if left.fingerprint != right.fingerprint {
                return Err(CatalogError::IncompatibleSchema);
            }
            Ok(())
        }
        // One side resolved an analyzer the other did not.
        _ => Err(CatalogError::IncompatibleSchema),
    }
}

/// Stable tag helper used by tests and the descriptor fixtures.
#[must_use]
pub fn postings_detail_has_positions(detail: PostingsDetail) -> bool {
    detail.has_positions()
}

/// Convenience re-export used by schema fixtures.
#[must_use]
pub fn cardinality_tag(cardinality: Cardinality) -> u8 {
    match cardinality {
        Cardinality::Single => 0,
        Cardinality::Multi => 1,
    }
}
