//! PERF-07-E index-level bodies: compaction liveness, no-term generations and
//! partial-deletion output representation (M06 and the three M06-PD fixtures).

use std::sync::Arc;

use crate::analysis::{AnalyzerRegistry, NeverCancel};
use crate::contract::TopK;
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::query::Query;
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::contract::{Budgets, Projection, QueryDemand, Sort, SortDirection, SortField};
use crate::index::{Index, IndexWriter};
use crate::search::SearchLimits;
use crate::search::{UnifiedRequest, UnifiedResponse, UnifiedSearcher};
use crate::segment::format::{SectionKind, parse_container};
use crate::segment::{SegmentLimits, SegmentReader};
use crate::storage::{Directory, MemoryDirectory, StorageKey};

/// The one-field `title` schema used by both bodies.
fn title_schema(detail: PostingsDetail) -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "title",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(detail),
        ],
        None,
    )
    .expect("title schema")
}

fn registry() -> AnalyzerRegistry {
    AnalyzerRegistry::builtin()
}

fn key(value: &str) -> DocumentKey {
    DocumentKey::new(value).expect("key")
}

/// A document with a single literal title value.
fn text_document(value: &str, title: &str) -> Document {
    let mut document = Document::new(key(value));
    document
        .insert(
            "title",
            FieldValues::Single(FieldValue::Text(title.to_owned())),
        )
        .expect("title");
    document
}

/// A document with no fields at all.
fn empty_document(value: &str) -> Document {
    Document::new(key(value))
}

/// Compact with a fresh cancellation flag. The public `compact()` helper shares a
/// process-wide `static` flag that the test stage hook permanently sets, so the E
/// bodies always pass their own flag.
fn compact_now(writer: &mut IndexWriter) -> crate::index::IndexResult<super::merge::MergeOutcome> {
    let flag = std::sync::atomic::AtomicBool::new(false);
    writer.compact_with_cancel(&flag)
}

fn memory_writer(schema: Schema) -> (Arc<dyn Directory>, IndexWriter) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index = Index::create(Arc::clone(&directory), schema, registry()).expect("create index");
    let writer = index.writer().expect("writer");
    (directory, writer)
}

/// Complete canonical CountOnly assertion: generation, totals, empty payload and
/// response metadata all come from literal expectations, never from the response.
fn assert_count_only(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    query: Query,
    expected_generation: u64,
    expected_total: u64,
    label: &str,
) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest::count_only(query),
            &crate::contract::Budgets::new(),
            &NeverCancel,
        )
        .unwrap_or_else(|error| panic!("{label}: count query failed: {error:?}"));
    assert_eq!(
        response.total_hits, expected_total,
        "{label}: literal total"
    );
    assert!(response.hits.is_empty(), "{label}: CountOnly has no hits");
    assert!(
        response.next_cursor.is_none(),
        "{label}: CountOnly has no cursor"
    );
    assert!(
        response.aggregation.is_none(),
        "{label}: no aggregation requested"
    );
    assert_eq!(
        response.generation,
        Some(expected_generation),
        "{label}: response generation"
    );
    assert_eq!(response.view_ordinal, 0, "{label}: response view");
    assert_eq!(
        snapshot.generation(),
        Some(expected_generation),
        "{label}: snapshot generation"
    );
    assert_eq!(snapshot.view_ordinal(), 0, "{label}: snapshot view");
}

fn match_all_count_at(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    generation: u64,
    total: u64,
    label: &str,
) {
    assert_count_only(snapshot, schema, Query::MatchAll, generation, total, label);
}

fn alpha_count_in_at(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    field: &str,
    generation: u64,
    total: u64,
    label: &str,
) {
    assert_count_only(
        snapshot,
        schema,
        Query::Term {
            field: field.to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        },
        generation,
        total,
        label,
    );
}

/// Physical document count and effective document count are intentionally distinct
/// after deletion.
fn visibility(snapshot: &crate::index::ReaderSnapshot) -> (u64, u64, u64) {
    let physical: u64 = snapshot.segments().iter().map(|s| s.doc_count()).sum();
    (
        snapshot.segment_count() as u64,
        physical,
        snapshot.document_count(),
    )
}

/// Read the authoritative `CURRENT` bytes through the bounded verified seam.
fn current_bytes(directory: &dyn Directory) -> Vec<u8> {
    let storage_key = StorageKey::parse(crate::index::CURRENT_KEY).expect("current key");
    super::support::read_bounded(
        directory,
        &storage_key,
        crate::index::CURRENT_MAX_BYTES as u64,
    )
    .expect("bounded CURRENT read")
}

/// Literal key, optional score, and complete ordered projection for one hit.
type ExpectedHit<'a> = (&'a str, Option<f64>, Vec<(String, FieldValues)>);

/// A complete unpaged response oracle, with independent metadata and payloads.
fn assert_unpaged_response(
    response: &UnifiedResponse,
    generation: Option<u64>,
    view: u64,
    expected: &[ExpectedHit<'_>],
    label: &str,
) {
    assert_eq!(response.generation, generation, "{label}: generation");
    assert_eq!(response.view_ordinal, view, "{label}: view");
    assert_eq!(response.total_hits, expected.len() as u64, "{label}: total");
    assert_eq!(response.hits.len(), expected.len(), "{label}: hit count");
    assert!(response.next_cursor.is_none(), "{label}: no cursor");
    assert!(response.aggregation.is_none(), "{label}: no aggregation");
    for (hit, (expected_key, score, fields)) in response.hits.iter().zip(expected) {
        assert_eq!(hit.key, key(expected_key), "{label}: key");
        assert_eq!(
            hit.score.map(f64::to_bits),
            score.map(f64::to_bits),
            "{label}: score bits"
        );
        assert_eq!(&hit.fields, fields, "{label}: full projection");
    }
}

fn assert_detail_error(
    result: crate::search::SearchResult<UnifiedResponse>,
    field: &str,
    required: PostingsDetail,
    available: PostingsDetail,
    label: &str,
) {
    match result {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                    field: actual,
                    required: actual_required,
                    available: actual_available,
                },
            ),
        )) => {
            assert_eq!(actual, field, "{label}: field");
            assert_eq!(actual_required, required, "{label}: required detail");
            assert_eq!(actual_available, available, "{label}: available detail");
        }
        other => panic!("{label}: expected exact detail rejection, got {other:?}"),
    }
}

/// Verify the bytes still stored at each original immutable object key.
fn assert_stored_segments_unchanged(
    directory: &dyn Directory,
    originals: &[(crate::index::SegmentMeta, Vec<u8>)],
) {
    for (meta, bytes) in originals {
        let actual = super::support::read_verified(
            directory,
            &StorageKey::parse(meta.object_key()).expect("segment key"),
            meta.descriptor(),
            bytes.len() as u64,
        )
        .expect("read original immutable segment");
        assert_eq!(&actual, bytes, "original object {}", meta.object_key());
    }
}

/// Exact raw required-feature list including the existing baseline multiplicity.
fn raw_required_features(detail: PostingsDetail) -> Vec<(u16, u16)> {
    let mut features = vec![
        (crate::segment::format::FEATURE_BASELINE, 1),
        (crate::segment::format::FEATURE_BASELINE, 1),
        (crate::segment::format::FEATURE_STORED, 1),
        (crate::segment::format::FEATURE_FIELD_NORMS, 1),
        (crate::segment::format::FEATURE_STORED_BLOCKS, 1),
    ];
    if detail != PostingsDetail::Positions {
        features.push((crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1));
    }
    features.sort_unstable();
    features
}

/// All literal persisted-representation assertions for one actual segment reader.
fn assert_representation(reader: &SegmentReader, detail: PostingsDetail) {
    assert_eq!(reader.doc_count(), 1, "{detail:?} physical document");
    assert_eq!(
        reader.doc_key(0).expect("doc key"),
        key("b"),
        "{detail:?} key"
    );
    assert_eq!(*reader.live_docs().expect("live"), vec![true]);
    assert_eq!(reader.schema().field_id("title"), Some(0));
    assert_eq!(
        reader.schema().field(0).expect("field").postings_detail,
        detail
    );
    assert_eq!(
        reader
            .field_norms()
            .expect("norms")
            .field(0)
            .expect("title norms")
            .lengths(),
        &[0],
        "{detail:?} real norm"
    );
    let stored = reader.stored_doc(0).expect("stored");
    assert_eq!(stored.key, key("b"));
    assert_eq!(stored.get(0), FieldValues::Absent);
    assert!(stored.fields.is_empty(), "{detail:?} empty stored map");
    assert!(reader.dictionary().is_none(), "{detail:?} no dictionary");
    // Exact raw required-feature list, including the existing baseline duplicate.
    let mut actual = reader.required_features().to_vec();
    actual.sort_unstable();
    assert_eq!(
        actual,
        raw_required_features(detail),
        "{detail:?} raw features"
    );
    assert_eq!(
        actual
            .iter()
            .filter(|(id, _)| *id == crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL)
            .count(),
        usize::from(detail != PostingsDetail::Positions),
        "{detail:?} exactly one E tuple iff reduced"
    );
    assert!(reader.optional_features().is_empty(), "{detail:?} optional");
    let mut kinds: Vec<SectionKind> = reader.sections().iter().map(|s| s.kind).collect();
    kinds.sort_unstable();
    assert_eq!(
        kinds,
        vec![
            SectionKind::Schema,
            SectionKind::DocKeys,
            SectionKind::VersionRefs,
            SectionKind::LiveDocs,
            SectionKind::Stored,
            SectionKind::FieldNorms,
        ],
        "{detail:?} sections"
    );
    // Descriptor version read from the actual Schema-section bytes.
    let schema_section = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Schema)
        .expect("schema section");
    let start = schema_section.offset as usize;
    let version = u16::from_le_bytes([reader.bytes()[start], reader.bytes()[start + 1]]);
    assert_eq!(
        version,
        if detail == PostingsDetail::Positions {
            1
        } else {
            2
        },
        "{detail:?} descriptor version"
    );
    // Capability behaviour survives the empty dictionary.
    assert!(reader.doc_ids(0, "alpha").expect("doc ids").is_none());
    assert!(reader.doc_ids(0, "beta").expect("doc ids").is_none());
    match reader.postings(0, "alpha") {
        Err(crate::segment::SegmentError::PostingsCapabilityUnavailable {
            required,
            available,
        }) if detail == PostingsDetail::Docs => {
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
        }
        Ok(None) if detail != PostingsDetail::Docs => {}
        other => panic!("{detail:?} unexpected full access {other:?}"),
    }
    assert_no_dictionary_sections(reader);
}

/// The actual section list already proves absence; this also re-checks bodies.
fn assert_no_dictionary_sections(reader: &SegmentReader) {
    let limits = SegmentLimits::default();
    let view = parse_container(reader.bytes(), &limits).expect("parse");
    assert!(view.body(SectionKind::Dictionary).is_none());
    assert!(view.body(SectionKind::Postings).is_none());
}

// ---------------------------------------------------------------------------
// M06 — persisted manifest reads
// ---------------------------------------------------------------------------

/// Decode the persisted manifest for `expected_generation` and assert the embedded
/// schema, E tuples and reference list against literal expectations.
fn assert_persisted_manifest(
    directory: &dyn Directory,
    schema: &Schema,
    expected_generation: u64,
    expected_segment_count: usize,
    expected_descriptor_version: u16,
    reduced: bool,
) -> crate::segment::Manifest {
    let limits = crate::index::IndexLimits::default();
    let pointer = super::support::read_current(directory)
        .expect("read CURRENT")
        .expect("committed CURRENT");
    assert_eq!(pointer.generation(), expected_generation);
    let bytes = super::support::read_verified(
        directory,
        pointer.manifest_key(),
        quervant_objectstore::ContentDescriptor::new(
            pointer.manifest_length(),
            pointer.manifest_digest(),
        ),
        limits.max_manifest_bytes(),
    )
    .expect("verified persisted manifest");
    let container = crate::segment::format::parse_container(&bytes, limits.segment_limits())
        .expect("manifest container");
    let mut payload = crate::segment::format::ByteReader::new(
        container
            .body(crate::segment::format::SectionKind::Manifest)
            .expect("Manifest section"),
    );
    assert_eq!(
        payload.u16("manifest payload version").expect("version"),
        2,
        "manifest payload version"
    );
    let schema_len = usize::try_from(
        payload
            .u32("manifest schema length")
            .expect("manifest schema length"),
    )
    .expect("usize length");
    let schema_bytes = payload
        .bytes(schema_len, "manifest schema bytes")
        .expect("embedded schema bytes");
    let mut descriptor = crate::segment::format::ByteReader::new(schema_bytes);
    assert_eq!(
        descriptor
            .u16("schema descriptor version")
            .expect("schema version"),
        expected_descriptor_version,
        "embedded schema descriptor version"
    );
    let embedded_schema =
        crate::segment::CodecSchema::decode(schema_bytes, limits.segment_limits())
            .expect("embedded schema");
    let manifest =
        crate::segment::Manifest::decode(&bytes, limits.segment_limits()).expect("manifest");
    let expected_schema = super::support::expected_codec_schema(schema, &registry())
        .expect("canonical expected schema");
    assert_eq!(manifest.schema, embedded_schema);
    assert_eq!(manifest.schema, expected_schema);
    assert_eq!(manifest.segments.len(), expected_segment_count);
    // Exact filtered E tuples, preserving version and multiplicity, on all three
    // feature copies.
    let e_tuples = |features: &[(u16, u16)]| -> Vec<(u16, u16)> {
        features
            .iter()
            .copied()
            .filter(|(id, _)| *id == crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL)
            .collect()
    };
    let expected_e: Vec<(u16, u16)> = if reduced {
        vec![(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1)]
    } else {
        Vec::new()
    };
    assert_eq!(e_tuples(container.required_features()), expected_e);
    assert_eq!(e_tuples(&manifest.required_features), expected_e);
    for reference in &manifest.segments {
        assert_eq!(e_tuples(&reference.required_features), expected_e);
    }
    if expected_segment_count == 0 {
        assert!(manifest.segments.is_empty());
    }
    manifest
}

fn assert_pd_reference(
    snapshot: &crate::index::ReaderSnapshot,
    manifest: &crate::segment::Manifest,
) {
    assert_eq!(
        (snapshot.generation(), snapshot.view_ordinal()),
        (Some(3), 0)
    );
    assert_eq!(visibility(snapshot), (1, 1, 1));
    assert_eq!(manifest.segments.len(), 1);
    let segment = &snapshot.segments()[0];
    let meta = segment.meta();
    let reference = &manifest.segments[0];
    assert_eq!(reference.segment_id, meta.segment_id());
    assert_eq!(reference.object_key, meta.object_key());
    assert_eq!(reference.content_algorithm, 0, "sha256-v1");
    assert_eq!(reference.content_length, meta.descriptor().length);
    assert_eq!(
        reference.content_digest,
        *meta.descriptor().digest.as_bytes()
    );
    assert_eq!(reference.time_bounds, meta.time_bounds().cloned());
    assert_eq!(reference.required_features, meta.required_features());
    assert_eq!(reference.optional_features, meta.optional_features());
    assert!(meta.descriptor().matches(segment.bytes()));
    let guard = snapshot
        .open_segment_reader(0)
        .expect("actual snapshot guard");
    assert_eq!(&manifest.schema, guard.reader().schema());
}

/// The original mixed reduced-schema g1..g4 empty/deleted/no-op schedule.
fn assert_reduced_empty_deleted_generations() {
    let schema = Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("reduced schema");
    let (directory, mut writer) = memory_writer(schema.clone());

    // g1: a with all lexical fields Absent and n1.
    let mut a = Document::new(key("a"));
    a.insert("n", FieldValues::Single(FieldValue::I64(1)))
        .expect("n");
    writer.insert(a).expect("insert a");
    let g1 = writer.commit().expect("commit g1");
    assert_eq!(
        (g1.generation, g1.documents, g1.segments_added, g1.no_op),
        (1, 1, 1, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (1, 1, 1));
    match_all_count_at(&snapshot, &schema, 1, 1, "g1 match-all");
    alpha_count_in_at(&snapshot, &schema, "p", 1, 0, "g1 alpha");
    drop(snapshot);
    let g1_current = current_bytes(directory.as_ref());
    let manifest = assert_persisted_manifest(directory.as_ref(), &schema, 1, 1, 2, true);
    assert_eq!(
        manifest,
        writer
            .committed_manifest()
            .expect("committed manifest")
            .clone()
    );

    let first_merge = compact_now(&mut writer).expect("first compact");
    assert_eq!(
        (
            first_merge.generation,
            first_merge.documents,
            first_merge.segments_merged,
            first_merge.no_op
        ),
        (1, 0, 1, true)
    );
    assert_eq!(
        current_bytes(directory.as_ref()),
        g1_current,
        "no-op compact does not publish"
    );
    assert_eq!(visibility(&writer.reader()), (1, 1, 1));

    // g2: b with literal empty strings in each lexical field and n2.
    let mut b = Document::new(key("b"));
    for field in ["d", "f", "p"] {
        b.insert(field, FieldValues::Single(FieldValue::Text(String::new())))
            .expect("empty lexical");
    }
    b.insert("n", FieldValues::Single(FieldValue::I64(2)))
        .expect("n");
    writer.insert(b).expect("insert b");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!(
        (g2.generation, g2.documents, g2.segments_added, g2.no_op),
        (2, 1, 1, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (2, 2, 2));
    match_all_count_at(&snapshot, &schema, 2, 2, "g2 match-all");
    alpha_count_in_at(&snapshot, &schema, "p", 2, 0, "g2 alpha");
    drop(snapshot);
    let manifest = assert_persisted_manifest(directory.as_ref(), &schema, 2, 2, 2, true);
    assert_eq!(
        &manifest,
        writer.committed_manifest().expect("committed manifest")
    );

    // g3: delete both and commit; both physical segments remain referenced.
    writer
        .delete_keys_for_retention(&[key("a"), key("b")], "perf07e-m06")
        .expect("delete all");
    let g3 = writer.commit().expect("commit g3");
    assert_eq!(
        (g3.generation, g3.documents, g3.segments_added, g3.no_op),
        (3, 0, 0, false)
    );
    let snapshot = writer.reader();
    assert_eq!(
        visibility(&snapshot),
        (2, 2, 0),
        "physical segments retained"
    );
    match_all_count_at(&snapshot, &schema, 3, 0, "g3 match-all");
    alpha_count_in_at(&snapshot, &schema, "p", 3, 0, "g3 alpha");
    drop(snapshot);
    let manifest = assert_persisted_manifest(directory.as_ref(), &schema, 3, 2, 2, true);
    assert_eq!(
        &manifest,
        writer.committed_manifest().expect("committed manifest")
    );

    // g4: compact to zero segments.
    let merged = compact_now(&mut writer).expect("compact all deleted");
    assert_eq!(
        (
            merged.generation,
            merged.documents,
            merged.segments_merged,
            merged.no_op
        ),
        (4, 0, 2, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (0, 0, 0), "no segments remain");
    match_all_count_at(&snapshot, &schema, 4, 0, "g4 match-all");
    alpha_count_in_at(&snapshot, &schema, "p", 4, 0, "g4 alpha");
    drop(snapshot);
    let manifest = assert_persisted_manifest(directory.as_ref(), &schema, 4, 0, 2, true);
    assert_eq!(
        &manifest,
        writer.committed_manifest().expect("committed manifest")
    );
    assert!(manifest.segments.is_empty());
    let g4_current = current_bytes(directory.as_ref());
    let repeated = compact_now(&mut writer).expect("repeat compact");
    assert_eq!(
        (
            repeated.generation,
            repeated.documents,
            repeated.segments_merged,
            repeated.no_op
        ),
        (4, 0, 0, true)
    );
    assert_eq!(
        current_bytes(directory.as_ref()),
        g4_current,
        "repeat no-op does not publish"
    );

    // Schema v2 + E survive a zero-segment generation.
    let manifest = writer.committed_manifest().expect("manifest");
    assert!(manifest.schema.has_reduced_postings_detail());
    assert!(
        manifest
            .required_features
            .contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1))
    );

    // Fresh g4 reopen.
    let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
        .expect("reopen g4");
    let reopened_snapshot = reopened.snapshot();
    assert_eq!(reopened_snapshot.generation(), Some(4));
    assert_eq!(visibility(&reopened_snapshot), (0, 0, 0));
    match_all_count_at(&reopened_snapshot, &schema, 4, 0, "reopen match-all");
    alpha_count_in_at(&reopened_snapshot, &schema, "p", 4, 0, "reopen alpha");
    assert_persisted_manifest(directory.as_ref(), &schema, 4, 0, 2, true);

    // Capability rejection stays declaration-based at zero documents.
    let registry = registry();
    let searcher = UnifiedSearcher::new(
        &reopened_snapshot,
        &schema,
        &registry,
        SearchLimits::default(),
    );
    let legacy = UnifiedRequest::new(
        Query::Term {
            field: "d".to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        },
        TopK { limit: 10 },
    );
    match searcher.search(&legacy, &crate::contract::Budgets::new(), &NeverCancel) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                    field,
                    required,
                    available,
                },
            ),
        )) => {
            assert_eq!(field, "d");
            assert_eq!(required, PostingsDetail::DocsAndFreqs);
            assert_eq!(available, PostingsDetail::Docs);
        }
        other => panic!("expected the Docs capability error, got {other:?}"),
    }
    let phrase = UnifiedRequest {
        demand: crate::contract::QueryDemand::NoScores,
        projection: Projection::Source,
        sort: crate::contract::Sort::new(vec![crate::contract::SortField::new(
            "n",
            crate::contract::SortDirection::Asc,
        )]),
        ..UnifiedRequest::new(
            Query::Phrase {
                field: "f".to_owned(),
                terms: vec!["alpha".to_owned(), "beta".to_owned()],
            },
            TopK { limit: 10 },
        )
    };
    match searcher.search(&phrase, &crate::contract::Budgets::new(), &NeverCancel) {
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail {
                    field,
                    required,
                    available,
                },
            ),
        )) => {
            assert_eq!(field, "f");
            assert_eq!(required, PostingsDetail::Positions);
            assert_eq!(available, PostingsDetail::DocsAndFreqs);
        }
        other => panic!("expected the Phrase capability error, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// M06 — the single canonical body: original schedule, then the PD fixtures
// ---------------------------------------------------------------------------

#[test]
fn perf07e_m06_empty_deleted_and_noop_generations() {
    assert_reduced_empty_deleted_generations();

    for detail in [
        PostingsDetail::Positions,
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
    ] {
        let schema = title_schema(detail);
        let (directory, mut writer) = memory_writer(schema.clone());

        // PD1: one segment, two visible documents.
        writer
            .insert(text_document("a", "alpha alpha beta"))
            .expect("insert a");
        writer.insert(empty_document("b")).expect("insert b");
        let g1 = writer.commit().expect("commit g1");
        assert_eq!(
            (g1.generation, g1.documents, g1.segments_added, g1.no_op),
            (1, 2, 1, false),
            "{detail:?} PD1"
        );
        let snapshot = writer.reader();
        assert_eq!(visibility(&snapshot), (1, 2, 2));
        match_all_count_at(&snapshot, &schema, 1, 2, "PD1 match-all");
        alpha_count_in_at(&snapshot, &schema, "title", 1, 1, "PD1 alpha");
        let original_meta = snapshot.segments()[0].meta().clone();
        let original_bytes = snapshot.segments()[0].bytes().to_vec();
        let original_current = current_bytes(directory.as_ref());
        let pit = writer.pin().expect("pin g1");
        drop(snapshot);

        // PD2: delete a, commit; the physical segment is unchanged.
        let retention = writer
            .delete_keys_for_retention(&[key("a")], "perf07e-partial-delete")
            .expect("delete a");
        assert_eq!(retention.reason, "perf07e-partial-delete");
        assert_eq!(retention.deleted, vec![key("a")]);
        let g2 = writer.commit().expect("commit g2");
        assert_eq!(
            (g2.generation, g2.documents, g2.segments_added, g2.no_op),
            (2, 0, 0, false),
            "{detail:?} PD2"
        );
        let snapshot = writer.reader();
        assert_eq!(
            visibility(&snapshot),
            (1, 2, 1),
            "{detail:?} PD2 visibility"
        );
        match_all_count_at(&snapshot, &schema, 2, 1, "PD2 match-all");
        alpha_count_in_at(&snapshot, &schema, "title", 2, 0, "PD2 alpha");
        assert_eq!(snapshot.segments()[0].meta(), &original_meta);
        assert_eq!(snapshot.segments()[0].bytes(), original_bytes);
        drop(snapshot);

        // PD3: compact to one segment holding only the absent-title document.
        let merged = compact_now(&mut writer).expect("compact");
        assert_eq!(
            (
                merged.generation,
                merged.documents,
                merged.segments_merged,
                merged.no_op
            ),
            (3, 1, 1, false),
            "{detail:?} PD3"
        );
        let snapshot = writer.reader();
        assert_eq!(
            visibility(&snapshot),
            (1, 1, 1),
            "{detail:?} PD3 visibility"
        );
        let compacted_meta = snapshot.segments()[0].meta().clone();
        let compacted_bytes = snapshot.segments()[0].bytes().to_vec();
        {
            let guard = snapshot.open_segment_reader(0).expect("guard");
            assert_representation(guard.reader(), detail);
        }
        match_all_count_at(&snapshot, &schema, 3, 1, "PD3 match-all");
        alpha_count_in_at(&snapshot, &schema, "title", 3, 0, "PD3 alpha");
        drop(snapshot);
        let manifest = assert_persisted_manifest(
            directory.as_ref(),
            &schema,
            3,
            1,
            if detail == PostingsDetail::Positions {
                1
            } else {
                2
            },
            detail != PostingsDetail::Positions,
        );
        assert_eq!(
            &manifest,
            writer.committed_manifest().expect("committed manifest")
        );
        assert_pd_reference(&writer.reader(), &manifest);
        let compacted_current = current_bytes(directory.as_ref());

        // PD4: a repeated compact is a typed no-op with no new generation.
        let repeated = compact_now(&mut writer).expect("repeat compact");
        assert_eq!(
            (
                repeated.generation,
                repeated.documents,
                repeated.segments_merged,
                repeated.no_op
            ),
            (3, 0, 1, true),
            "{detail:?} PD4"
        );
        assert_eq!(current_bytes(directory.as_ref()), compacted_current);
        let snapshot = writer.reader();
        assert_eq!(
            (snapshot.generation(), snapshot.view_ordinal()),
            (Some(3), 0)
        );
        assert_eq!(visibility(&snapshot), (1, 1, 1));
        assert_eq!(snapshot.segments()[0].meta(), &compacted_meta);
        assert_eq!(snapshot.segments()[0].bytes(), compacted_bytes);
        drop(snapshot);

        // PD5: fresh reopen observes the same generation and empty output through
        // the actual reopened snapshot reader.
        let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
            .expect("reopen");
        let reopened_snapshot = reopened.snapshot();
        assert_eq!(reopened_snapshot.generation(), Some(3));
        assert_eq!(visibility(&reopened_snapshot), (1, 1, 1));
        assert_eq!(reopened_snapshot.segments()[0].meta(), &compacted_meta);
        assert_eq!(reopened_snapshot.segments()[0].bytes(), compacted_bytes);
        let reopened_manifest = assert_persisted_manifest(
            directory.as_ref(),
            &schema,
            3,
            1,
            if detail == PostingsDetail::Positions {
                1
            } else {
                2
            },
            detail != PostingsDetail::Positions,
        );
        assert_eq!(reopened_manifest, manifest);
        assert_pd_reference(&reopened_snapshot, &reopened_manifest);
        {
            let guard = reopened_snapshot.open_segment_reader(0).expect("guard");
            assert_representation(guard.reader(), detail);
        }
        match_all_count_at(&reopened_snapshot, &schema, 3, 1, "PD5 match-all");
        alpha_count_in_at(&reopened_snapshot, &schema, "title", 3, 0, "PD5 alpha");
        drop(reopened_snapshot);

        // PD6: the held g1 PIT is unchanged.
        let held = pit.snapshot();
        assert_eq!(held.generation(), Some(1));
        assert_eq!(visibility(held), (1, 2, 2));
        match_all_count_at(held, &schema, 1, 2, "PD6 match-all");
        alpha_count_in_at(held, &schema, "title", 1, 1, "PD6 alpha");
        assert_eq!(held.segments()[0].meta(), &original_meta);
        assert_eq!(held.segments()[0].bytes(), original_bytes);
        assert_ne!(current_bytes(directory.as_ref()), original_current);
        drop(pit);

        // Byte-for-byte producer differential.
        let mut builder = crate::segment::SegmentBuilder::new(schema.clone(), registry())
            .expect("builder")
            .with_layout(crate::segment::Layout::Insertion);
        builder
            .add_document(crate::segment::SegmentDocument::new(key("b")).with_revision(1))
            .expect("add");
        let expected = builder.build().expect("build").bytes;
        assert_eq!(
            expected, compacted_bytes,
            "{detail:?} producer differential"
        );
    }
}

// ---------------------------------------------------------------------------
// M04 — an existing index cannot change a field's postings detail
// ---------------------------------------------------------------------------

/// Commit one document into a fresh in-memory index and return its directory.
fn committed_directory(detail: PostingsDetail) -> Arc<dyn Directory> {
    let (directory, mut writer) = memory_writer(title_schema(detail));
    writer
        .insert(text_document("a", "alpha beta"))
        .expect("insert");
    let outcome = writer.commit().expect("commit");
    assert_eq!(outcome.generation, 1);
    assert_eq!(outcome.segments_added, 1);
    drop(writer);
    directory
}

fn assert_schema_reopen_mismatch(error: crate::index::IndexError) {
    match error {
        crate::index::IndexError::SchemaMismatch { detail } => assert_eq!(
            detail,
            "committed schema/analyzer bindings differ from the supplied schema and registry",
        ),
        other => panic!("expected exact schema mismatch, got {other:?}"),
    }
}

fn historical_schema(title_detail: PostingsDetail) -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "title",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("english")
            .with_postings_detail(title_detail),
            FieldDefinition::new(
                "body",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::indexed_stored(),
            )
            .with_analyzer("standard_folded"),
            FieldDefinition::new(
                "host",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            )
            .with_normalizer("keyword"),
            FieldDefinition::new(
                "tags",
                FieldType::Keyword,
                Cardinality::Multi,
                FieldOptions::indexed_stored(),
            ),
            FieldDefinition::new(
                "raw",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::indexed_stored(),
            ),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("historical fixture schema")
}

#[test]
fn perf07e_m04_existing_index_detail_change_rejected() {
    let details = [
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Positions,
    ];
    for committed in details {
        let directory = committed_directory(committed);
        let before = current_bytes(directory.as_ref());
        let before_manifest = persisted_manifest_bytes(directory.as_ref());
        let original =
            Index::open_existing(Arc::clone(&directory), title_schema(committed), registry())
                .expect("original schema");
        let originals: Vec<_> = original
            .snapshot()
            .segments()
            .iter()
            .map(|segment| (segment.meta().clone(), segment.bytes().to_vec()))
            .collect();
        assert_eq!(originals.len(), 1);
        for requested in details {
            if requested == committed {
                continue;
            }
            let error =
                Index::open_existing(Arc::clone(&directory), title_schema(requested), registry())
                    .expect_err("distinct-detail reopen must fail");
            assert_schema_reopen_mismatch(error);
            assert_eq!(current_bytes(directory.as_ref()), before);
            assert_eq!(
                persisted_manifest_bytes(directory.as_ref()),
                before_manifest
            );
            assert_stored_segments_unchanged(directory.as_ref(), &originals);
            let reopened =
                Index::open_existing(Arc::clone(&directory), title_schema(committed), registry())
                    .expect("original schema recovery");
            let snapshot = reopened.snapshot();
            assert_eq!(visibility(&snapshot), (1, 1, 1));
            match_all_count_at(
                &snapshot,
                &title_schema(committed),
                1,
                1,
                "M04 original reopen",
            );
        }
    }

    // Stage the unchanged pre-norms fixture through the ordinary Directory seam.
    // These are historical bytes, never rebuilt by the current segment writer.
    let objects: [(&str, &[u8], usize, &str); 4] = [
        (
            "index/CURRENT",
            include_bytes!("../../tests/fixtures/index/pr07_pre_norms_v1/index/CURRENT"),
            183,
            "56067c79491360ac0db145387aa15dc6156bac3217c5261507e34954bcebea88",
        ),
        (
            "index/manifests/g-0000000000000001.manifest",
            include_bytes!(
                "../../tests/fixtures/index/pr07_pre_norms_v1/index/manifests/g-0000000000000001.manifest"
            ),
            880,
            "276d8025485f0e2ce9fe02a4f9eb7536a433cd28b2ae911a0b5a382b160f91d1",
        ),
        (
            "index/segments/da391e76a490450b371d3ea963dd06e4a58d269974d52d1460b26c0083faf558.seg",
            include_bytes!(
                "../../tests/fixtures/index/pr07_pre_norms_v1/index/segments/da391e76a490450b371d3ea963dd06e4a58d269974d52d1460b26c0083faf558.seg"
            ),
            2064,
            "da391e76a490450b371d3ea963dd06e4a58d269974d52d1460b26c0083faf558",
        ),
        (
            "index/segments/0508682861380e974057c33f1f702713f0d38643ebd55eee12edeeedb3b94b4e.seg",
            include_bytes!(
                "../../tests/fixtures/index/pr07_pre_norms_v1/index/segments/0508682861380e974057c33f1f702713f0d38643ebd55eee12edeeedb3b94b4e.seg"
            ),
            2354,
            "0508682861380e974057c33f1f702713f0d38643ebd55eee12edeeedb3b94b4e",
        ),
    ];
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    for prefix in ["index", "index/manifests", "index/segments"] {
        directory.create_dir_all(prefix).expect("fixture directory");
    }
    for (object_key, bytes, length, digest) in objects {
        assert_eq!(bytes.len(), length);
        assert_eq!(
            quervant_objectstore::ContentDigest::sha256_v1(bytes).to_hex(),
            digest
        );
        directory
            .atomic_write(&StorageKey::parse(object_key).expect("key"), bytes)
            .expect("stage historical bytes");
    }
    directory.sync().expect("sync historical fixture");
    for reduced in [PostingsDetail::Docs, PostingsDetail::DocsAndFreqs] {
        let error = Index::open_existing(
            Arc::clone(&directory),
            historical_schema(reduced),
            registry(),
        )
        .expect_err("historical detail change must fail");
        assert_schema_reopen_mismatch(error);
        for (object_key, bytes, length, _) in objects {
            let actual = super::support::read_bounded(
                directory.as_ref(),
                &StorageKey::parse(object_key).expect("key"),
                length as u64,
            )
            .expect("reread historical object");
            assert_eq!(actual, bytes, "historical object {object_key} is unchanged");
        }
        let schema = historical_schema(PostingsDetail::Positions);
        let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
            .expect("historical recovery");
        let snapshot = reopened.snapshot();
        assert_eq!(
            (snapshot.generation(), snapshot.view_ordinal()),
            (Some(1), 0)
        );
        assert_eq!(visibility(&snapshot), (2, 8, 8));
        for segment in 0..2 {
            let guard = snapshot
                .open_segment_reader(segment)
                .expect("historical reader");
            assert!(guard.reader().field_norms().is_none());
            assert!(!guard.reader().schema().has_reduced_postings_detail());
            let container = parse_container(guard.reader().bytes(), &SegmentLimits::default())
                .expect("historical container");
            assert!(
                container
                    .required_features()
                    .iter()
                    .all(|(id, _)| *id != crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL)
            );
        }
        match_all_count_at(&snapshot, &schema, 1, 8, "M04 historical MatchAll");
        assert_count_only(
            &snapshot,
            &schema,
            v_term("title", "Rust"),
            1,
            4,
            "M04 historical Rust",
        );
    }
}

// ---------------------------------------------------------------------------
// M01 — compaction preserves detail, norms and occurrences (lifecycle V)
// ---------------------------------------------------------------------------

/// Lifecycle fixture V: d/f/p Single Text indexed+stored with Docs/DF/Positions,
/// and a stored+columnar `n` used for explicit numeric ordering.
fn v_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("V schema")
}

/// One fixture-V document with identical text in d/f/p and a numeric value.
fn v_document(key_value: &str, text: &str, n: i64) -> Document {
    let mut document = Document::new(key(key_value));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Single(FieldValue::Text(text.to_owned())),
            )
            .expect("lexical");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
}

fn v_numeric_sort() -> crate::contract::Sort {
    crate::contract::Sort::new(vec![crate::contract::SortField::new(
        "n",
        crate::contract::SortDirection::Asc,
    )])
}

/// Complete fixture-V response; no metadata or projected value is discarded.
fn v_run(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    query: Query,
    demand: QueryDemand,
) -> UnifiedResponse {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    searcher
        .search(
            &UnifiedRequest {
                demand,
                sort: v_numeric_sort(),
                projection: Projection::Fields(vec![
                    "d".into(),
                    "f".into(),
                    "p".into(),
                    "n".into(),
                ]),
                ..UnifiedRequest::new(query, TopK { limit: 10 })
            },
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("V request")
}

fn v_fields(case: VCase, document_key: &str) -> Vec<(String, FieldValues)> {
    let (text, n) = match (case, document_key) {
        (VCase::G1, "a") => ("alpha beta", 10),
        (VCase::G1, "b") => ("alpha alpha", 20),
        (_, "c") => ("beta gamma", 30),
        (VCase::EffectiveG2, "b") => ("gamma beta", 5),
        (VCase::EffectiveG2, "d") => ("alpha beta alpha", 15),
        _ => panic!("unexpected V oracle key {case:?}/{document_key}"),
    };
    let mut fields: Vec<_> = ["d", "f", "p"]
        .into_iter()
        .map(|name| {
            (
                name.to_owned(),
                FieldValues::Single(FieldValue::Text(text.to_owned())),
            )
        })
        .collect();
    fields.push(("n".to_owned(), FieldValues::Single(FieldValue::I64(n))));
    fields
}

/// Independent scalar arithmetic over literal fixture statistics.
fn v_bm25(tf: u64, dl: u64, df: u64, n: u64, total_length: u64) -> f64 {
    let avgdl = total_length as f64 / n as f64;
    let idf = (1.0_f64 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let tf = tf as f64;
    let dl = dl as f64;
    0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
}

fn v_term(field: &str, value: &str) -> Query {
    Query::Term {
        field: field.to_owned(),
        value: FieldValue::Text(value.to_owned()),
    }
}

/// The literal per-view V oracle, including every returned field and score.
fn assert_v_view(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    case: VCase,
    generation: u64,
) {
    assert_eq!(
        (snapshot.generation(), snapshot.view_ordinal()),
        (Some(generation), 0)
    );
    let (alpha, beta, phrase, expected_df): (&[&str], &[&str], &[&str], u64) = match case {
        VCase::G1 => (&["a", "b"], &["a", "c"], &["a"], 2),
        VCase::EffectiveG2 => (&["d"], &["b", "d", "c"], &["d"], 1),
    };
    for (query, expected_keys, label) in [
        (v_term("d", "alpha"), alpha, "V alpha"),
        (v_term("d", "beta"), beta, "V beta"),
        (
            Query::Phrase {
                field: "p".into(),
                terms: vec!["alpha".into(), "beta".into()],
            },
            phrase,
            "V phrase",
        ),
    ] {
        let response = v_run(snapshot, schema, query, QueryDemand::NoScores);
        let expected: Vec<_> = expected_keys
            .iter()
            .map(|key| (*key, None, v_fields(case, key)))
            .collect();
        assert_unpaged_response(&response, Some(generation), 0, &expected, label);
    }
    assert_count_only(
        snapshot,
        schema,
        v_term("d", "alpha"),
        generation,
        alpha.len() as u64,
        "V alpha count",
    );
    for field in ["f", "p"] {
        let expected: Vec<_> = match case {
            VCase::G1 => vec![
                ("a", Some(v_bm25(1, 2, 2, 3, 6)), v_fields(case, "a")),
                ("b", Some(v_bm25(2, 2, 2, 3, 6)), v_fields(case, "b")),
            ],
            VCase::EffectiveG2 => vec![("d", Some(v_bm25(2, 3, 1, 3, 7)), v_fields(case, "d"))],
        };
        let response = v_run(
            snapshot,
            schema,
            v_term(field, "alpha"),
            QueryDemand::Legacy,
        );
        assert_unpaged_response(&response, Some(generation), 0, &expected, "V scored alpha");
    }
    if snapshot.segment_count() == 1 {
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        let entry = reader
            .dictionary()
            .expect("dictionary")
            .lookup(reader.schema().field_id("d").expect("d"), "alpha")
            .expect("alpha");
        assert_eq!(
            entry.doc_freq, expected_df,
            "literal single-segment alpha document frequency"
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VCase {
    G1,
    EffectiveG2,
}

#[test]
fn perf07e_m01_compact_detail_and_norms() {
    let schema = v_schema();
    let (directory, mut writer) = memory_writer(schema.clone());

    // g1: three documents in one commit.
    for (value, text, n) in [
        ("a", "alpha beta", 10),
        ("b", "alpha alpha", 20),
        ("c", "beta gamma", 30),
    ] {
        writer.insert(v_document(value, text, n)).expect("insert");
    }
    let g1 = writer.commit().expect("commit g1");
    assert_eq!(
        (g1.generation, g1.documents, g1.segments_added, g1.no_op),
        (1, 3, 1, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (1, 3, 3));
    assert_eq!(v_norms(&snapshot, 0), vec![2, 2, 2]);
    assert_v_view(&snapshot, &schema, VCase::G1, 1);
    let g1_meta = snapshot.segments()[0].meta().clone();
    let g1_bytes = snapshot.segments()[0].bytes().to_vec();
    let g1_pit = writer.pin().expect("pin g1");
    drop(snapshot);

    // g2: upsert b, delete a, insert d in one commit.
    writer
        .apply(crate::contract::MutationRequest::upsert(v_document(
            "b",
            "gamma beta",
            5,
        )))
        .expect("upsert b");
    writer
        .delete_keys_for_retention(&[key("a")], "perf07e-m01")
        .expect("delete a");
    writer
        .insert(v_document("d", "alpha beta alpha", 15))
        .expect("insert d");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!(
        (g2.generation, g2.documents, g2.segments_added, g2.no_op),
        (2, 2, 1, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (2, 5, 3), "two physical segments");
    assert_v_view(&snapshot, &schema, VCase::EffectiveG2, 2);
    let originals: Vec<_> = snapshot
        .segments()
        .iter()
        .map(|segment| (segment.meta().clone(), segment.bytes().to_vec()))
        .collect();
    assert_eq!(originals.len(), 2);
    // Compact to one output segment with three live documents.
    let merged = compact_now(&mut writer).expect("compact");
    assert_eq!(
        (
            merged.generation,
            merged.documents,
            merged.segments_merged,
            merged.no_op
        ),
        (3, 3, 2, false)
    );
    let snapshot = writer.reader();
    assert_eq!(visibility(&snapshot), (1, 3, 3), "one compacted segment");
    assert_v_view(&snapshot, &schema, VCase::EffectiveG2, 3);
    // All detail declarations and norms belong to the actual compacted reader.
    {
        let guard = snapshot.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        for (field, detail) in [
            ("d", PostingsDetail::Docs),
            ("f", PostingsDetail::DocsAndFreqs),
            ("p", PostingsDetail::Positions),
        ] {
            let field_id = reader.schema().field_id(field).expect("field");
            assert_eq!(
                reader
                    .schema()
                    .field(field_id)
                    .expect("definition")
                    .postings_detail,
                detail
            );
            let lengths = reader
                .field_norms()
                .expect("norms")
                .field(field_id)
                .expect("field norms")
                .lengths();
            let mut by_key: Vec<_> = (0..reader.doc_count())
                .map(|doc| {
                    (
                        reader.doc_key(doc).expect("key").as_str().to_owned(),
                        lengths[doc as usize],
                    )
                })
                .collect();
            by_key.sort();
            assert_eq!(
                by_key,
                vec![("b".into(), 2), ("c".into(), 2), ("d".into(), 3)],
                "{field} norms"
            );
            assert_eq!(lengths.iter().sum::<u64>(), 7, "{field} total length");
        }
        for (term, expected_keys) in [
            ("alpha", vec!["d"]),
            ("beta", vec!["b", "c", "d"]),
            ("gamma", vec!["b", "c"]),
        ] {
            let mut cursor = reader
                .doc_ids(reader.schema().field_id("d").expect("d"), term)
                .expect("doc ids")
                .expect("term");
            let mut keys = Vec::new();
            while let Some(posting) = cursor.next().expect("next") {
                keys.push(
                    reader
                        .doc_key(posting.doc_id)
                        .expect("key")
                        .as_str()
                        .to_owned(),
                );
            }
            keys.sort();
            assert_eq!(keys, expected_keys, "Docs {term}");
        }
    }
    for (term, expected) in [
        ("alpha", vec![("d".to_owned(), 2, vec![])]),
        (
            "beta",
            vec![
                ("b".to_owned(), 1, vec![]),
                ("c".to_owned(), 1, vec![]),
                ("d".to_owned(), 1, vec![]),
            ],
        ),
        (
            "gamma",
            vec![("b".to_owned(), 1, vec![]), ("c".to_owned(), 1, vec![])],
        ),
    ] {
        assert_eq!(posting_rows(&snapshot, 0, "f", term), expected, "DF {term}");
    }
    for (term, expected) in [
        (
            "alpha",
            vec![("d".to_owned(), 2, vec![(0, 1, 0, 0, 5), (2, 1, 0, 11, 16)])],
        ),
        (
            "beta",
            vec![
                ("b".to_owned(), 1, vec![(1, 1, 0, 6, 10)]),
                ("c".to_owned(), 1, vec![(0, 1, 0, 0, 4)]),
                ("d".to_owned(), 1, vec![(1, 1, 0, 6, 10)]),
            ],
        ),
        (
            "gamma",
            vec![
                ("b".to_owned(), 1, vec![(0, 1, 0, 0, 5)]),
                ("c".to_owned(), 1, vec![(1, 1, 0, 5, 10)]),
            ],
        ),
    ] {
        assert_eq!(
            posting_rows(&snapshot, 0, "p", term),
            expected,
            "Positions {term}"
        );
    }
    assert_stored_segments_unchanged(directory.as_ref(), &originals);
    drop(snapshot);

    // The original g1 objects are immutable and the old PIT still answers.
    let held = g1_pit.snapshot();
    assert_eq!(held.generation(), Some(1));
    assert_eq!(held.segments()[0].meta(), &g1_meta);
    assert_eq!(held.segments()[0].bytes(), g1_bytes);
    assert_v_view(held, &schema, VCase::G1, 1);
    drop(g1_pit);
    drop(writer);
    drop(directory);
}

/// The `p`-field norm vector of the single-segment snapshot.
fn v_norms(snapshot: &crate::index::ReaderSnapshot, segment: usize) -> Vec<u64> {
    let guard = snapshot.open_segment_reader(segment).expect("guard");
    let reader = guard.reader();
    let p_id = reader.schema().field_id("p").expect("p");
    reader
        .field_norms()
        .expect("norms")
        .field(p_id)
        .expect("p norms")
        .lengths()
        .to_vec()
}

// ---------------------------------------------------------------------------
// M02 — compaction of indexed-only lexical values (no STORED source)
// ---------------------------------------------------------------------------

/// Indexed-but-not-stored lexical schema; only `n` is stored/columnar.
fn indexed_only_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, false, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, false, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, false, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("indexed-only schema")
}

fn multi_document(key_value: &str, values: &[&str], n: i64) -> Document {
    let mut document = Document::new(key(key_value));
    for field in ["d", "f", "p"] {
        document
            .insert(
                field,
                FieldValues::Multi(
                    values
                        .iter()
                        .map(|value| FieldValue::Text((*value).to_owned()))
                        .collect(),
                ),
            )
            .expect("lexical");
    }
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
}

/// `(key, freq, occurrence tuples)` rows for one term on one field.
#[allow(clippy::type_complexity)]
fn posting_rows(
    snapshot: &crate::index::ReaderSnapshot,
    segment: usize,
    field: &str,
    term: &str,
) -> Vec<(String, u64, Vec<(u64, u64, u64, u64, u64)>)> {
    let guard = snapshot.open_segment_reader(segment).expect("guard");
    let reader = guard.reader();
    let field_id = reader.schema().field_id(field).expect("field id");
    let mut rows = Vec::new();
    let Some(mut cursor) = reader.postings(field_id, term).expect("postings") else {
        return rows;
    };
    while let Some(posting) = cursor.next().expect("next") {
        rows.push((
            reader
                .doc_key(posting.doc_id)
                .expect("key")
                .as_str()
                .to_owned(),
            posting.freq,
            posting
                .occurrences
                .iter()
                .map(|occurrence| {
                    (
                        occurrence.position,
                        occurrence.position_length,
                        occurrence.value_index,
                        occurrence.start_offset,
                        occurrence.end_offset,
                    )
                })
                .collect(),
        ));
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows
}

fn assert_m02_view(snapshot: &crate::index::ReaderSnapshot, schema: &Schema, generation: u64) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let phrase = |field: &str| Query::Phrase {
        field: field.to_owned(),
        terms: vec!["alpha".into(), "beta".into()],
    };
    for (query, expected) in [
        (
            v_term("d", "alpha"),
            vec![
                (
                    "b",
                    None,
                    vec![("n".into(), FieldValues::Single(FieldValue::I64(1)))],
                ),
                (
                    "a",
                    None,
                    vec![("n".into(), FieldValues::Single(FieldValue::I64(2)))],
                ),
            ],
        ),
        (
            phrase("p"),
            vec![(
                "b",
                None,
                vec![("n".into(), FieldValues::Single(FieldValue::I64(1)))],
            )],
        ),
    ] {
        let request = UnifiedRequest {
            demand: QueryDemand::NoScores,
            sort: v_numeric_sort(),
            projection: Projection::Source,
            ..UnifiedRequest::new(query, TopK { limit: 10 })
        };
        let response = searcher
            .search(&request, &Budgets::new(), &NeverCancel)
            .expect("M02 supported");
        assert_unpaged_response(&response, Some(generation), 0, &expected, "M02 supported");
    }
    for (query, demand, field, required, available) in [
        (
            v_term("d", "alpha"),
            QueryDemand::Legacy,
            "d",
            PostingsDetail::DocsAndFreqs,
            PostingsDetail::Docs,
        ),
        (
            phrase("d"),
            QueryDemand::NoScores,
            "d",
            PostingsDetail::Positions,
            PostingsDetail::Docs,
        ),
        (
            phrase("f"),
            QueryDemand::NoScores,
            "f",
            PostingsDetail::Positions,
            PostingsDetail::DocsAndFreqs,
        ),
    ] {
        let request = UnifiedRequest {
            demand,
            sort: v_numeric_sort(),
            ..UnifiedRequest::new(query, TopK { limit: 10 })
        };
        assert_detail_error(
            searcher.search(&request, &Budgets::new(), &NeverCancel),
            field,
            required,
            available,
            "M02 capability",
        );
    }
    for segment in 0..snapshot.segment_count() {
        let guard = snapshot.open_segment_reader(segment).expect("M02 guard");
        let reader = guard.reader();
        for (field, detail) in [
            ("d", PostingsDetail::Docs),
            ("f", PostingsDetail::DocsAndFreqs),
            ("p", PostingsDetail::Positions),
        ] {
            let field_id = reader.schema().field_id(field).expect("field");
            let definition = reader.schema().field(field_id).expect("definition");
            assert_eq!(definition.postings_detail, detail);
            assert!(!definition.is_stored());
            assert!(!definition.is_columnar());
            let lengths = reader
                .field_norms()
                .expect("norms")
                .field(field_id)
                .expect("field norms")
                .lengths();
            for doc in 0..reader.doc_count() {
                let expected = match reader.doc_key(doc).expect("key").as_str() {
                    "a" => 3,
                    "b" => 2,
                    other => panic!("unexpected key {other}"),
                };
                assert_eq!(lengths[doc as usize], expected, "{field} real norm");
            }
        }
    }
}

#[test]
fn perf07e_m02_compact_without_stored_lexical_values() {
    let schema = indexed_only_schema();
    let (directory, mut writer) = memory_writer(schema.clone());

    writer
        .insert(multi_document("a", &["alpha alpha", "beta"], 2))
        .expect("insert a");
    let first = writer.commit().expect("commit a");
    assert_eq!((first.generation, first.documents), (1, 1));
    writer
        .insert(multi_document("b", &["alpha beta"], 1))
        .expect("insert b");
    let second = writer.commit().expect("commit b");
    assert_eq!((second.generation, second.documents), (2, 1));

    let before = writer.reader();
    assert_eq!(visibility(&before), (2, 2, 2), "two committed segments");
    // Indexed-only means neither stored nor columnar for d/f/p.
    {
        let guard = before.open_segment_reader(0).expect("guard");
        let reader = guard.reader();
        for name in ["d", "f", "p"] {
            let field_id = reader.schema().field_id(name).expect("field id");
            let field = reader.schema().field(field_id).expect("field");
            assert!(!field.is_stored(), "{name} is indexed-only");
            assert!(!field.is_columnar(), "{name} is indexed-only");
        }
    }
    // Pre-compaction oracle, per segment.
    let a_alpha = posting_rows(&before, 0, "p", "alpha");
    let a_beta = posting_rows(&before, 0, "p", "beta");
    let b_alpha = posting_rows(&before, 1, "p", "alpha");
    let b_beta = posting_rows(&before, 1, "p", "beta");
    assert_eq!(
        a_alpha,
        vec![("a".to_owned(), 2, vec![(0, 1, 0, 0, 5), (1, 1, 0, 6, 11)])]
    );
    assert_eq!(a_beta, vec![("a".to_owned(), 1, vec![(101, 1, 1, 0, 4)])]);
    assert_eq!(b_alpha, vec![("b".to_owned(), 1, vec![(0, 1, 0, 0, 5)])]);
    assert_eq!(b_beta, vec![("b".to_owned(), 1, vec![(1, 1, 0, 6, 10)])]);
    // Public membership, phrase, capabilities and all detail/norm siblings.
    assert_m02_view(&before, &schema, 2);
    drop(before);

    let merged = compact_now(&mut writer).expect("compact");
    assert_eq!(
        (
            merged.generation,
            merged.documents,
            merged.segments_merged,
            merged.no_op
        ),
        (3, 2, 2, false)
    );
    let after = writer.reader();
    assert_eq!(visibility(&after), (1, 2, 2));
    // Frequencies survive from the encoded index rather than reanalysed STORED.
    let rows = |field: &str, term: &str| posting_rows(&after, 0, field, term);
    assert_eq!(
        rows("f", "alpha"),
        vec![("a".to_owned(), 2, vec![]), ("b".to_owned(), 1, vec![])]
    );
    assert_eq!(
        rows("f", "beta"),
        vec![("a".to_owned(), 1, vec![]), ("b".to_owned(), 1, vec![])]
    );
    assert_eq!(
        rows("p", "alpha"),
        vec![
            ("a".to_owned(), 2, vec![(0, 1, 0, 0, 5), (1, 1, 0, 6, 11)]),
            ("b".to_owned(), 1, vec![(0, 1, 0, 0, 5)]),
        ]
    );
    assert_eq!(
        rows("p", "beta"),
        vec![
            ("a".to_owned(), 1, vec![(101, 1, 1, 0, 4)]),
            ("b".to_owned(), 1, vec![(1, 1, 0, 6, 10)]),
        ]
    );
    assert_m02_view(&after, &schema, 3);
    drop(after);
    drop(writer);
    drop(directory);
}

// ---------------------------------------------------------------------------
// M03 — compaction cancellation preserves the committed generation
// ---------------------------------------------------------------------------

/// Restore the merge cancellation hooks even if an assertion unwinds.
struct MergeHookGuard;

impl MergeHookGuard {
    fn arm(stage: super::merge::MergeStage, occurrence: u64) -> Self {
        super::merge::set_stage_hook(stage, occurrence);
        Self
    }
}

impl Drop for MergeHookGuard {
    fn drop(&mut self) {
        super::merge::clear_cancel_hooks();
    }
}

fn two_segment_writer(schema: Schema) -> (Arc<dyn Directory>, IndexWriter) {
    let (directory, mut writer) = memory_writer(schema);
    writer
        .insert(text_document("a", "alpha beta"))
        .expect("insert a");
    let first = writer.commit().expect("commit a");
    assert_eq!(first.generation, 1);
    writer
        .insert(text_document("b", "beta gamma"))
        .expect("insert b");
    let second = writer.commit().expect("commit b");
    assert_eq!(second.generation, 2);
    (directory, writer)
}

fn assert_m03_view(snapshot: &crate::index::ReaderSnapshot, schema: &Schema, generation: u64) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest {
                projection: Projection::Source,
                ..UnifiedRequest::new(Query::MatchAll, TopK { limit: 10 })
            },
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("M03 MatchAll");
    let expected = vec![
        (
            "a",
            None,
            vec![(
                "title".into(),
                FieldValues::Single(FieldValue::Text("alpha beta".into())),
            )],
        ),
        (
            "b",
            None,
            vec![(
                "title".into(),
                FieldValues::Single(FieldValue::Text("beta gamma".into())),
            )],
        ),
    ];
    assert_unpaged_response(&response, Some(generation), 0, &expected, "M03 full view");
    for (term, total) in [("alpha", 1), ("beta", 2), ("gamma", 1)] {
        assert_count_only(
            snapshot,
            schema,
            v_term("title", term),
            generation,
            total,
            "M03 term",
        );
    }
    assert_count_only(
        snapshot,
        schema,
        Query::Phrase {
            field: "title".into(),
            terms: vec!["alpha".into(), "beta".into()],
        },
        generation,
        1,
        "M03 phrase",
    );
}

#[test]
fn perf07e_m03_compaction_cancel_and_retry() {
    let stages = [
        super::merge::MergeStage::DuringPostings,
        super::merge::MergeStage::BeforeEncode,
        super::merge::MergeStage::BeforePublish,
    ];
    for stage in stages {
        let schema = title_schema(PostingsDetail::Positions);
        let (directory, mut writer) = two_segment_writer(schema.clone());
        let snapshot = writer.reader();
        assert_eq!(visibility(&snapshot), (2, 2, 2));
        assert_m03_view(&snapshot, &schema, 2);
        let before_current = current_bytes(directory.as_ref());
        let before_generation = snapshot.generation();
        let pit = writer.pin().expect("pin");
        drop(snapshot);

        {
            let _hook = MergeHookGuard::arm(stage, 1);
            let flag = std::sync::atomic::AtomicBool::new(false);
            match writer.compact_with_cancel(&flag) {
                Err(crate::index::IndexError::Cancelled) => {}
                other => panic!("{stage:?}: expected Cancelled, got {other:?}"),
            }
        }

        // Nothing is published and the old view still answers.
        assert_eq!(current_bytes(directory.as_ref()), before_current);
        let snapshot = writer.reader();
        assert_eq!(snapshot.generation(), before_generation);
        assert_eq!(visibility(&snapshot), (2, 2, 2));
        assert_m03_view(&snapshot, &schema, 2);
        drop(snapshot);
        let held = pit.snapshot();
        assert_eq!(held.generation(), before_generation);
        assert_m03_view(held, &schema, 2);

        // One ordinary retry with the hook cleared succeeds.
        let merged = compact_now(&mut writer).expect("retry compact");
        assert_eq!(
            (
                merged.generation,
                merged.documents,
                merged.segments_merged,
                merged.no_op
            ),
            (3, 2, 2, false),
            "{stage:?} retry"
        );
        let snapshot = writer.reader();
        assert_eq!(
            visibility(&snapshot),
            (1, 2, 2),
            "{stage:?} retry visibility"
        );
        assert_m03_view(&snapshot, &schema, 3);
        assert_m03_view(pit.snapshot(), &schema, 2);
        drop(snapshot);
        drop(pit);
        drop(writer);
        drop(directory);
    }
}

// ---------------------------------------------------------------------------
// P01 — patches and reconstruction preserve the declared detail
// ---------------------------------------------------------------------------

fn patch_schema(stored: bool, detail: PostingsDetail) -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "text",
                FieldType::Text,
                Cardinality::Single,
                FieldOptions::new(true, stored, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(detail),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
        ],
        None,
    )
    .expect("patch schema")
}

fn patch_document(text_value: &str, n: i64) -> Document {
    let mut document = Document::new(key("a"));
    document
        .insert(
            "text",
            FieldValues::Single(FieldValue::Text(text_value.to_owned())),
        )
        .expect("text");
    document
        .insert("n", FieldValues::Single(FieldValue::I64(n)))
        .expect("n");
    document
}

fn set_n(value: i64) -> crate::contract::mutation::DocumentPatch {
    crate::contract::mutation::DocumentPatch {
        operations: vec![crate::contract::mutation::PatchOperation::Set {
            field: "n".to_owned(),
            values: FieldValues::Single(FieldValue::I64(value)),
        }],
    }
}

fn patch_key(writer: &mut IndexWriter, patch: crate::contract::mutation::DocumentPatch) {
    use crate::contract::mutation::{
        MutationAction, MutationBatch, MutationBatchResponse, MutationCommand,
        MutationCommandOutcome, MutationKeyOutcome, MutationTarget,
    };
    let batch = MutationBatch::new(vec![MutationCommand::new(
        MutationTarget::Key(key("a")),
        MutationAction::Update(patch),
    )]);
    let response = writer
        .apply_batch(&batch, &NeverCancel)
        .expect("patch by key");
    assert_eq!(
        response,
        MutationBatchResponse {
            outcomes: vec![MutationCommandOutcome {
                command_index: 0,
                matched: 1,
                keys: vec![MutationKeyOutcome {
                    key: key("a"),
                    intent: crate::contract::MutationIntent::Upsert,
                    revision: Some(2),
                    replayed: false
                }],
            }],
            replayed: false,
        }
    );
}

fn assert_patch_view(
    snapshot: &crate::index::ReaderSnapshot,
    schema: &Schema,
    detail: PostingsDetail,
    stored: bool,
    generation: Option<u64>,
    view: u64,
) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest {
                projection: Projection::Source,
                ..UnifiedRequest::new(Query::MatchAll, TopK { limit: 10 })
            },
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("patched live query");
    let mut fields = vec![("n".into(), FieldValues::Single(FieldValue::I64(2)))];
    if stored {
        fields.push((
            "text".into(),
            FieldValues::Single(FieldValue::Text("alpha alpha beta".into())),
        ));
    }
    assert_unpaged_response(
        &response,
        generation,
        view,
        &[("a", None, fields)],
        "P01 live source",
    );
    assert_eq!(
        (snapshot.generation(), snapshot.view_ordinal()),
        (generation, view)
    );
    let mut live_matches = 0;
    for segment in 0..snapshot.segment_count() {
        let guard = snapshot.open_segment_reader(segment).expect("P01 guard");
        let reader = guard.reader();
        let live = snapshot
            .effective_live_docs(segment, reader)
            .expect("effective live");
        let text_id = reader.schema().field_id("text").expect("text");
        assert_eq!(
            reader
                .schema()
                .field(text_id)
                .expect("definition")
                .postings_detail,
            detail
        );
        for doc in 0..reader.doc_count() {
            if !live[doc as usize] {
                continue;
            }
            assert_eq!(reader.doc_key(doc).expect("key"), key("a"));
            live_matches += 1;
            assert_eq!(
                reader
                    .field_norms()
                    .expect("norms")
                    .field(text_id)
                    .expect("text norms")
                    .lengths()[doc as usize],
                3
            );
            for (term, frequency) in [("alpha", 2), ("beta", 1)] {
                if detail == PostingsDetail::Docs {
                    let mut cursor = reader
                        .doc_ids(text_id, term)
                        .expect("doc ids")
                        .expect("term");
                    let mut seen = Vec::new();
                    while let Some(posting) = cursor.next().expect("next") {
                        seen.push(posting.doc_id);
                    }
                    assert!(seen.contains(&doc), "{term} contains effective winner");
                } else {
                    let mut cursor = reader
                        .postings(text_id, term)
                        .expect("postings")
                        .expect("term");
                    let mut winner = None;
                    while let Some(posting) = cursor.next().expect("next") {
                        assert!(posting.occurrences.is_empty());
                        if posting.doc_id == doc {
                            winner = Some(posting.freq);
                        }
                    }
                    assert_eq!(winner, Some(frequency), "{term} winner frequency");
                }
            }
        }
    }
    assert_eq!(live_matches, 1, "one actual effective-live a");
}

fn assert_flushed_patch_physical(snapshot: &crate::index::ReaderSnapshot, detail: PostingsDetail) {
    assert_eq!(visibility(snapshot), (1, 2, 1));
    let guard = snapshot.open_segment_reader(0).expect("flushed guard");
    let reader = guard.reader();
    assert_eq!(
        snapshot
            .effective_live_docs(0, reader)
            .expect("live")
            .as_slice(),
        &[false, true]
    );
    let text_id = reader.schema().field_id("text").expect("text");
    assert_eq!(
        reader
            .schema()
            .field(text_id)
            .expect("definition")
            .postings_detail,
        detail
    );
    assert_eq!(
        reader
            .field_norms()
            .expect("norms")
            .field(text_id)
            .expect("text norms")
            .lengths(),
        &[3, 3]
    );
    for (term, frequency) in [("alpha", 2), ("beta", 1)] {
        let mut cursor = reader
            .doc_ids(text_id, term)
            .expect("doc ids")
            .expect("term");
        let mut ids = Vec::new();
        while let Some(posting) = cursor.next().expect("next") {
            ids.push(posting.doc_id);
        }
        assert_eq!(ids, vec![0, 1], "{term} all physical IDs");
        if detail == PostingsDetail::DocsAndFreqs {
            let mut cursor = reader
                .postings(text_id, term)
                .expect("postings")
                .expect("term");
            let mut rows = Vec::new();
            while let Some(posting) = cursor.next().expect("next") {
                assert!(posting.occurrences.is_empty());
                rows.push((posting.doc_id, posting.freq));
            }
            assert_eq!(
                rows,
                vec![(0, frequency), (1, frequency)],
                "{term} physical frequencies"
            );
        }
    }
}

fn assert_patch_rejection(
    result: crate::index::IndexResult<crate::contract::mutation::MutationBatchResponse>,
) {
    match result {
        Err(crate::index::IndexError::MutationRejected {
            rejection:
                crate::contract::mutation::MutationRejection::ReconstructionUnavailable {
                    key: rejected,
                    field,
                    reason,
                },
        }) => {
            assert_eq!(rejected, key("a"));
            assert_eq!(field.as_deref(), Some("text"));
            assert_eq!(
                reason,
                crate::contract::ReconstructionFailure::UnrecoverableField
            );
        }
        other => panic!("expected exact unrecoverable-field rejection, got {other:?}"),
    }
}

#[test]
fn perf07e_p01_patch_reconstruction_preserves_detail() {
    use crate::contract::mutation::{
        MutationAction, MutationBatch, MutationCommand, MutationPrecondition, MutationRejection,
        MutationTarget,
    };
    for detail in [PostingsDetail::Docs, PostingsDetail::DocsAndFreqs] {
        // Stored originals survive the committed winner and a genuine reopen.
        let schema = patch_schema(true, detail);
        let (directory, mut writer) = memory_writer(schema.clone());
        writer
            .insert(patch_document("alpha alpha beta", 1))
            .expect("insert");
        let first = writer.commit().expect("commit");
        assert_eq!(
            (
                first.generation,
                first.documents,
                first.segments_added,
                first.no_op
            ),
            (1, 1, 1, false)
        );
        patch_key(&mut writer, set_n(2));
        let second = writer.commit().expect("commit patch");
        assert_eq!(
            (
                second.generation,
                second.documents,
                second.segments_added,
                second.no_op
            ),
            (2, 1, 1, false)
        );
        assert_eq!(
            writer
                .committed_state_arc()
                .expect("state")
                .revision(&key("a")),
            2
        );
        assert_patch_view(&writer.reader(), &schema, detail, true, Some(2), 0);
        let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
            .expect("reopen");
        assert_patch_view(&reopened.snapshot(), &schema, detail, true, Some(2), 0);
        drop(reopened);
        drop(writer);
        drop(directory);

        // Pending originals are available; after explicit flush the source is
        // indexed-only and reconstruction must refuse before any revision moves.
        let schema = patch_schema(false, detail);
        let (directory, mut writer) = memory_writer(schema.clone());
        let inserted = writer
            .apply(crate::contract::MutationRequest::insert(patch_document(
                "alpha alpha beta",
                1,
            )))
            .expect("insert");
        assert_eq!(
            inserted,
            crate::contract::document::MutationResponse {
                key: key("a"),
                intent: crate::contract::MutationIntent::Insert,
                revision: Some(1),
                replayed: false,
            }
        );
        patch_key(&mut writer, set_n(2));
        assert_eq!(
            (writer.pending_documents(), writer.pending_mutations()),
            (2, 2)
        );
        let flushed = writer.flush().expect("flush originals");
        assert_eq!((flushed.segments_flushed, flushed.documents), (1, 2));
        let published = writer.refresh().expect("refresh flushed source");
        assert_patch_view(&published, &schema, detail, false, None, 0);
        assert_flushed_patch_physical(&published, detail);
        let current_key = StorageKey::parse(crate::index::CURRENT_KEY).expect("CURRENT key");
        assert!(!directory.exists(&current_key).expect("CURRENT absent"));
        assert_eq!(
            (
                writer.pending_documents(),
                writer.flushed_segments(),
                writer.pending_mutations()
            ),
            (0, 1, 2)
        );
        let binding = published.binding_id();
        let segment_meta = published.segments()[0].meta().clone();
        let segment_bytes = published.segments()[0].bytes().to_vec();
        let before = writer.state_snapshot();
        for precondition in [
            MutationPrecondition::None,
            MutationPrecondition::ExpectedRevision(2),
        ] {
            let batch = MutationBatch::new(vec![
                MutationCommand::new(
                    MutationTarget::Key(key("a")),
                    MutationAction::Update(set_n(3)),
                )
                .with_precondition(precondition),
            ]);
            assert_patch_rejection(writer.apply_batch(&batch, &NeverCancel));
            assert_eq!(writer.state_snapshot(), before, "flushed refusal is atomic");
            assert_eq!(
                (
                    writer.pending_documents(),
                    writer.flushed_segments(),
                    writer.pending_mutations()
                ),
                (0, 1, 2)
            );
            assert_eq!(writer.generation(), None);
            assert!(
                !directory
                    .exists(&current_key)
                    .expect("CURRENT stays absent")
            );
            let after = writer.reader();
            assert_eq!(after.binding_id(), binding, "refusal does not republish");
            assert_eq!(after.segments()[0].meta(), &segment_meta);
            assert_eq!(after.segments()[0].bytes(), segment_bytes);
            assert_patch_view(&after, &schema, detail, false, None, 0);
            assert_flushed_patch_physical(&after, detail);
        }
        let committed = writer.commit().expect("commit unchanged accepted work");
        assert_eq!(
            (
                committed.generation,
                committed.documents,
                committed.segments_added,
                committed.no_op
            ),
            (1, 2, 1, false)
        );
        let state = writer.committed_state_arc().expect("state");
        assert_eq!(state.revision(&key("a")), 2);
        assert_eq!(
            state.row(&key("a")).expect("row").status,
            super::mutation_state::KeyStatus::Live
        );
        assert_patch_view(&writer.reader(), &schema, detail, false, Some(1), 1);
        assert_flushed_patch_physical(&writer.reader(), detail);

        // Preserve the committed-source rejection sibling, with full state and
        // durable revision checks in addition to CURRENT equality.
        let before = writer.state_snapshot();
        let before_current = current_bytes(directory.as_ref());
        let before_manifest = persisted_manifest_bytes(directory.as_ref());
        let batch = MutationBatch::new(vec![
            MutationCommand::new(
                MutationTarget::Key(key("a")),
                MutationAction::Update(set_n(3)),
            )
            .with_precondition(MutationPrecondition::ExpectedRevision(2)),
        ]);
        assert_patch_rejection(writer.apply_batch(&batch, &NeverCancel));
        assert_eq!(writer.state_snapshot(), before);
        assert_eq!(current_bytes(directory.as_ref()), before_current);
        assert_eq!(
            persisted_manifest_bytes(directory.as_ref()),
            before_manifest
        );
        assert_eq!(
            writer
                .committed_state_arc()
                .expect("state")
                .revision(&key("a")),
            2
        );
        assert_patch_view(&writer.reader(), &schema, detail, false, Some(1), 1);
        let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
            .expect("indexed-only reopen");
        assert_patch_view(&reopened.snapshot(), &schema, detail, false, Some(1), 0);
        drop(reopened);
        drop(published);
        drop(writer);
        drop(directory);
    }

    // A contract schema differing only in detail is a SourceMismatch before any
    // unrecoverable-field check.
    let schema = patch_schema(false, PostingsDetail::Docs);
    let (directory, mut writer) = memory_writer(schema.clone());
    writer
        .insert(patch_document("alpha alpha beta", 1))
        .expect("insert");
    writer.commit().expect("commit");
    let snapshot = writer.reader();
    let guard = snapshot.open_segment_reader(0).expect("guard");
    let mismatched = patch_schema(false, PostingsDetail::DocsAndFreqs);
    match super::reconstruct::reconstruct_from_segment(
        guard.reader(),
        &mismatched,
        0,
        &key("a"),
        &crate::contract::Budgets::new(),
    ) {
        Err(crate::index::IndexError::MutationRejected {
            rejection:
                MutationRejection::ReconstructionUnavailable {
                    key: rejected,
                    field,
                    reason,
                },
        }) => {
            assert_eq!(rejected, key("a"));
            assert_eq!(field, None);
            assert_eq!(
                reason,
                crate::contract::ReconstructionFailure::SourceMismatch
            );
        }
        other => panic!("expected SourceMismatch, got {other:?}"),
    }
    drop(guard);
    drop(snapshot);
    drop(writer);
    drop(directory);
}

// ---------------------------------------------------------------------------
// M05 — committed segment/schema/feature disagreements
// ---------------------------------------------------------------------------

/// Read the persisted manifest bytes of the current generation.
fn persisted_manifest_bytes(directory: &dyn Directory) -> Vec<u8> {
    let limits = crate::index::IndexLimits::default();
    let pointer = super::support::read_current(directory)
        .expect("read CURRENT")
        .expect("committed CURRENT");
    super::support::read_verified(
        directory,
        pointer.manifest_key(),
        quervant_objectstore::ContentDescriptor::new(
            pointer.manifest_length(),
            pointer.manifest_digest(),
        ),
        limits.max_manifest_bytes(),
    )
    .expect("verified manifest bytes")
}

/// The single committed segment bytes of a fresh one-document index.
fn single_segment_bytes(detail: PostingsDetail) -> Vec<u8> {
    let (_directory, mut writer) = memory_writer(title_schema(detail));
    writer
        .insert(text_document("a", "alpha beta"))
        .expect("insert");
    writer.commit().expect("commit");
    let snapshot = writer.reader();
    assert_eq!(snapshot.segment_count(), 1);
    snapshot.segments()[0].bytes().to_vec()
}

/// Publish a replacement manifest (and CURRENT) that references `bytes`.
fn publish_manifest_referencing(
    directory: &dyn Directory,
    schema: &Schema,
    base: &crate::segment::Manifest,
    bytes: &[u8],
    force_detail_feature: bool,
) -> crate::segment::CodecSchema {
    let limits = SegmentLimits::default();
    let mut reference = base
        .segments
        .first()
        .expect("base manifest has one reference")
        .clone();
    // Point the reference at the replacement bytes.
    let digest = quervant_objectstore::ContentDigest::sha256_v1(bytes);
    reference.object_key = format!("segments/replacement-{}.qseg", digest.to_hex());
    reference.content_length = bytes.len() as u64;
    reference.content_digest = *digest.as_bytes();
    reference.time_bounds = None;
    if force_detail_feature
        && !reference
            .required_features
            .contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1))
    {
        reference
            .required_features
            .push((crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1));
        reference.required_features.sort_unstable();
    }
    // Install the replacement segment under its content-addressed key.
    let key = StorageKey::parse(&reference.object_key).expect("replacement key");
    super::support::install_immutable(directory, &key, bytes).expect("install replacement");
    let manifest = crate::segment::Manifest {
        schema: base.schema.clone(),
        segments: vec![reference],
        required_features: base.required_features.clone(),
        optional_features: base.optional_features.clone(),
        mutation_state: base.mutation_state.clone(),
    };
    let encoded = manifest.encode().expect("encode replacement manifest");
    // The replacement must itself be a valid manifest container.
    crate::segment::Manifest::decode(&encoded, &limits).expect("replacement decodes");
    let pointer = super::support::read_current(directory)
        .expect("read CURRENT")
        .expect("committed CURRENT");
    let next = crate::index::CurrentPointer::new(
        pointer.generation() + 1,
        encoded.len() as u64,
        quervant_objectstore::ContentDigest::sha256_v1(&encoded),
    )
    .expect("pointer");
    // The generation-derived manifest key is authoritative.
    super::support::install_immutable(directory, next.manifest_key(), &encoded)
        .expect("install manifest");
    let current_key = StorageKey::parse(crate::index::CURRENT_KEY).expect("current key");
    directory
        .atomic_write(&current_key, &next.encode().expect("pointer bytes"))
        .expect("write CURRENT");
    directory.sync().expect("sync directory");
    super::support::expected_codec_schema(schema, &registry()).expect("canonical schema")
}

#[test]
fn perf07e_m05_committed_segment_schema_and_feature_mismatch() {
    // Case 1: a valid reduced (E) manifest references a valid reduced segment of a
    // different detail, so both carry E and the schema comparison is reached.
    {
        let (directory, mut writer) = memory_writer(title_schema(PostingsDetail::Docs));
        writer
            .insert(text_document("a", "alpha beta"))
            .expect("insert");
        writer.commit().expect("commit");
        let snapshot = writer.reader();
        let base_bytes = snapshot.segments()[0].bytes().to_vec();
        let base_meta = snapshot.segments()[0].meta().clone();
        drop(snapshot);
        let manifest_bytes = persisted_manifest_bytes(directory.as_ref());
        let base = crate::segment::Manifest::decode(&manifest_bytes, &SegmentLimits::default())
            .expect("base manifest");
        assert!(base.schema.has_reduced_postings_detail());
        let replacement = single_segment_bytes(PostingsDetail::DocsAndFreqs);
        assert_ne!(replacement, base_bytes);
        publish_manifest_referencing(
            directory.as_ref(),
            &title_schema(PostingsDetail::Docs),
            &base,
            &replacement,
            false,
        );
        match Index::open_existing(
            Arc::clone(&directory),
            title_schema(PostingsDetail::Docs),
            registry(),
        ) {
            Err(crate::index::IndexError::SchemaMismatch { detail }) => {
                assert_eq!(
                    detail,
                    "committed segment schema differs from manifest schema"
                );
            }
            other => panic!("case 1: expected SchemaMismatch, got {other:?}"),
        }
        // Corrected fixture recovers: re-publish the original manifest bytes under a
        // fresh generation-derived key and point CURRENT at them.
        let pointer = crate::index::CurrentPointer::new(
            4,
            manifest_bytes.len() as u64,
            quervant_objectstore::ContentDigest::sha256_v1(&manifest_bytes),
        )
        .expect("pointer");
        super::support::install_immutable(
            directory.as_ref(),
            pointer.manifest_key(),
            &manifest_bytes,
        )
        .expect("restore manifest");
        let current_key = StorageKey::parse(crate::index::CURRENT_KEY).expect("current key");
        directory
            .atomic_write(&current_key, &pointer.encode().expect("pointer"))
            .expect("restore CURRENT");
        directory.sync().expect("sync");
        let reopened = Index::open_existing(
            Arc::clone(&directory),
            title_schema(PostingsDetail::Docs),
            registry(),
        )
        .expect("corrected fixture opens");
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.segments()[0].meta(), &base_meta);
        drop(snapshot);
        drop(reopened);
        drop(writer);
        drop(directory);
    }

    // Case 2: a valid reduced manifest reference (carrying E) points at a valid
    // non-E default segment, so the feature comparison fails first.
    {
        let (directory, mut writer) = memory_writer(title_schema(PostingsDetail::DocsAndFreqs));
        writer
            .insert(text_document("a", "alpha beta"))
            .expect("insert");
        writer.commit().expect("commit");
        drop(writer.reader());
        let manifest_bytes = persisted_manifest_bytes(directory.as_ref());
        let base = crate::segment::Manifest::decode(&manifest_bytes, &SegmentLimits::default())
            .expect("base manifest");
        assert!(base.schema.has_reduced_postings_detail());
        let replacement = single_segment_bytes(PostingsDetail::Positions);
        // The reference must *claim* E so the manifest itself encodes; the actual
        // segment declares no E.
        publish_manifest_referencing(
            directory.as_ref(),
            &title_schema(PostingsDetail::DocsAndFreqs),
            &base,
            &replacement,
            true,
        );
        match Index::open_existing(
            Arc::clone(&directory),
            title_schema(PostingsDetail::DocsAndFreqs),
            registry(),
        ) {
            Err(crate::index::IndexError::CorruptCommittedState { detail }) => {
                assert_eq!(
                    detail,
                    "segment postings-detail feature differs from manifest reference"
                );
            }
            other => panic!("case 2: expected CorruptCommittedState, got {other:?}"),
        }
        // Corrected fixture recovers.
        let pointer = crate::index::CurrentPointer::new(
            4,
            manifest_bytes.len() as u64,
            quervant_objectstore::ContentDigest::sha256_v1(&manifest_bytes),
        )
        .expect("pointer");
        super::support::install_immutable(
            directory.as_ref(),
            pointer.manifest_key(),
            &manifest_bytes,
        )
        .expect("restore manifest");
        let current_key = StorageKey::parse(crate::index::CURRENT_KEY).expect("current key");
        directory
            .atomic_write(&current_key, &pointer.encode().expect("pointer"))
            .expect("restore CURRENT");
        directory.sync().expect("sync");
        let reopened = Index::open_existing(
            Arc::clone(&directory),
            title_schema(PostingsDetail::DocsAndFreqs),
            registry(),
        )
        .expect("corrected fixture opens");
        assert_eq!(reopened.snapshot().generation(), Some(4));
        drop(reopened);
        drop(directory);
    }
}

// ---------------------------------------------------------------------------
// Q03 — capability validation precedes reader I/O
// ---------------------------------------------------------------------------

/// The six-document unit corpus used by Q03.
fn q03_unit_schema() -> Schema {
    Schema::new(
        vec![
            FieldDefinition::new(
                "d",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Docs),
            FieldDefinition::new(
                "f",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::DocsAndFreqs),
            FieldDefinition::new(
                "n",
                FieldType::I64,
                Cardinality::Single,
                FieldOptions::new(false, true, true),
            ),
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
        ],
        None,
    )
    .expect("unit schema")
}

fn q03_unit_index() -> (Arc<dyn Directory>, IndexWriter) {
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index =
        Index::create(Arc::clone(&directory), q03_unit_schema(), registry()).expect("create");
    let mut writer = index.writer().expect("writer");
    for (value, words, n) in [
        ("a", Some(["alpha alpha beta"].as_slice()), 30i64),
        ("b", Some(["alpha gamma"].as_slice()), 10),
        ("c", Some(["beta gamma gamma"].as_slice()), 20),
        ("d", Some(["alpha beta", "gamma alpha"].as_slice()), 10),
        ("e", None, 40),
        ("f", Some([].as_slice()), 50),
    ] {
        let mut document = Document::new(key(value));
        for field in ["d", "f", "p"] {
            let state = match words {
                None => FieldValues::Absent,
                Some([]) => FieldValues::Empty,
                Some(items) => FieldValues::Multi(
                    items
                        .iter()
                        .map(|item| FieldValue::Text((*item).to_owned()))
                        .collect(),
                ),
            };
            document.insert(field, state).expect("lexical");
        }
        document
            .insert("n", FieldValues::Single(FieldValue::I64(n)))
            .expect("n");
        writer.insert(document).expect("insert");
    }
    writer.commit().expect("commit");
    (directory, writer)
}

/// The actual tested owner is retained until its fault has been cleared.
struct FaultGuard(Arc<crate::index::ReaderSnapshot>);

impl Drop for FaultGuard {
    fn drop(&mut self) {
        self.0
            .set_build_fault(crate::index::snapshot::BuildFault::None);
    }
}

fn cold_snapshot(
    source: &crate::index::ReaderSnapshot,
) -> (Arc<crate::index::ReaderSnapshot>, FaultGuard) {
    let segments = source
        .segments()
        .iter()
        .map(|segment| {
            crate::index::SegmentSnapshot::new(
                segment.meta().clone(),
                Arc::new(segment.bytes().to_vec()),
                segment.doc_count(),
            )
        })
        .collect();
    let snapshot = Arc::new(crate::index::ReaderSnapshot::for_test(
        segments,
        SegmentLimits::default(),
        256 * 1024 * 1024,
        256 * 1024 * 1024,
    ));
    snapshot.set_build_fault(crate::index::snapshot::BuildFault::Panic);
    let guard = FaultGuard(Arc::clone(&snapshot));
    (snapshot, guard)
}

fn assert_no_io(snapshot: &crate::index::ReaderSnapshot, label: &str) {
    for segment in 0..snapshot.segment_count() {
        assert!(!snapshot.slot_is_ready(segment), "{label}: slot stays cold");
    }
    assert_eq!(snapshot.verification_count(), 0, "{label}: no verification");
    assert_eq!(snapshot.reader_copy_used(), 0, "{label}: no reader copy");
    assert_eq!(snapshot.metadata_used(), 0, "{label}: no metadata retained");
}

fn q03_fields(document_key: &str) -> Vec<(String, FieldValues)> {
    let (values, n): (&[&str], i64) = match document_key {
        "a" => (&["alpha alpha beta"], 30),
        "b" => (&["alpha gamma"], 10),
        "d" => (&["alpha beta", "gamma alpha"], 10),
        other => panic!("unexpected Q03 oracle key {other}"),
    };
    let values = FieldValues::Multi(
        values
            .iter()
            .map(|value| FieldValue::Text((*value).into()))
            .collect(),
    );
    vec![
        ("d".into(), values.clone()),
        ("f".into(), values.clone()),
        ("n".into(), FieldValues::Single(FieldValue::I64(n))),
        ("p".into(), values),
    ]
}

fn q03_request(query: Query, demand: QueryDemand) -> UnifiedRequest {
    if demand == QueryDemand::CountOnly {
        UnifiedRequest::count_only(query)
    } else {
        UnifiedRequest {
            demand,
            sort: v_numeric_sort(),
            projection: Projection::Fields(vec!["d".into(), "f".into(), "n".into(), "p".into()]),
            ..UnifiedRequest::new(query, TopK { limit: 10 })
        }
    }
}

fn q03_recover(snapshot: &crate::index::ReaderSnapshot, schema: &Schema, empty: bool) {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &q03_request(v_term("d", "alpha"), QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("same-owner recovery");
    let expected = if empty {
        Vec::new()
    } else {
        ["b", "d", "a"]
            .into_iter()
            .map(|key| (key, None, q03_fields(key)))
            .collect()
    };
    assert_unpaged_response(&response, None, 0, &expected, "Q03 same-owner recovery");
    if empty {
        assert_no_io(snapshot, "empty recovery");
    } else {
        assert!(
            snapshot.slot_is_ready(0),
            "supported recovery opens original rejected owner"
        );
        assert_eq!(snapshot.verification_count(), 1);
        assert_eq!(snapshot.reader_copy_used(), 0);
        assert!(snapshot.metadata_used() > 0);
    }
}

fn q03_snapshot_state(
    snapshot: &crate::index::ReaderSnapshot,
) -> (Option<u64>, u64, u64, u64, u64) {
    (
        snapshot.generation(),
        snapshot.view_ordinal(),
        snapshot.verification_count(),
        snapshot.metadata_used(),
        snapshot.reader_copy_used(),
    )
}

fn q03_page(after: Option<crate::search::UnifiedCursor>, demand: QueryDemand) -> UnifiedRequest {
    UnifiedRequest {
        top_k: TopK { limit: 1 },
        after,
        ..q03_request(v_term("d", "alpha"), demand)
    }
}

fn q03_assert_page(response: &UnifiedResponse, expected_key: &str, binding: u64) {
    assert_eq!(
        (
            response.generation,
            response.view_ordinal,
            response.total_hits
        ),
        (Some(1), 0, 3)
    );
    assert_eq!(response.hits.len(), 1);
    assert!(response.aggregation.is_none());
    assert_eq!(response.hits[0].key, key(expected_key));
    assert_eq!(response.hits[0].score, None);
    assert_eq!(response.hits[0].fields, q03_fields(expected_key));
    let token = response
        .next_cursor
        .as_ref()
        .expect("first/second page token");
    assert_eq!(token.snapshot_binding(), binding);
    assert_eq!(token.last_key(), &key(expected_key));
    assert_eq!(
        token.last_sort_values(),
        &[crate::search::SortValue::Value(FieldValue::I64(10))]
    );
    assert_eq!(token.last_score(), None);
}

/// PERF-07-F: assert the request performed no bounded execution at all.
fn assert_no_bounded_execution(label: &str) {
    use crate::search::perf07f_observation as fobs;
    let observed = fobs::snapshot();
    assert_eq!(observed.count_admissions, 0, "{label}: no count admission");
    assert_eq!(observed.topk_admissions, 0, "{label}: no Top-K admission");
    assert_eq!(observed.key_probe_attempts, 0, "{label}: no key probe");
    assert_eq!(observed.postings_probe_attempts, 0, "{label}");
    assert_eq!(observed.decoder_creations, 0, "{label}: no decoder");
    assert_eq!(observed.decoder_next_calls, 0, "{label}: no next call");
    assert_eq!(observed.physical_rows, 0, "{label}: no rows");
    assert_eq!(observed.terminal_eofs, 0, "{label}: no EOF");
    assert_eq!(observed.primary_barriers, 0, "{label}");
    assert_eq!(observed.completed_segments, 0, "{label}");
}

#[test]
fn perf07e_q03_validation_precedence_before_io() {
    use crate::contract::error::{InvalidQueryReason, QueryError};
    let (directory, writer) = q03_unit_index();
    let source = writer.reader();
    let schema = q03_unit_schema();
    let phrase = |field: &str| Query::Phrase {
        field: field.into(),
        terms: vec!["alpha".into(), "beta".into()],
    };

    // Each earlier error competes with an otherwise unsupported reduced leaf.
    let rows = vec![
        (
            "invalid-sort",
            UnifiedRequest {
                sort: Sort::new(vec![SortField::new("missing_sort", SortDirection::Asc)]),
                ..q03_request(v_term("d", "alpha"), QueryDemand::Legacy)
            },
            Expected::InvalidSortField("missing_sort"),
        ),
        (
            "no-scores-empty-sort",
            UnifiedRequest {
                sort: Sort::default(),
                ..q03_request(v_term("d", "alpha"), QueryDemand::NoScores)
            },
            Expected::InvalidDemand,
        ),
        (
            "malformed-regex",
            q03_request(
                Query::Regex {
                    field: "d".into(),
                    pattern: "[".into(),
                },
                QueryDemand::Legacy,
            ),
            Expected::UnsupportedPattern,
        ),
        (
            "pre-cancelled",
            q03_request(v_term("d", "alpha"), QueryDemand::Legacy),
            Expected::Cancelled,
        ),
        (
            "empty-phrase",
            q03_request(
                Query::Phrase {
                    field: "d".into(),
                    terms: vec![],
                },
                QueryDemand::Legacy,
            ),
            Expected::EmptyInValues("d"),
        ),
        (
            "first-leaf-d",
            q03_request(
                Query::And(vec![phrase("d"), phrase("f")]),
                QueryDemand::NoScores,
            ),
            Expected::Detail("d", PostingsDetail::Positions, PostingsDetail::Docs),
        ),
        (
            "first-leaf-f",
            q03_request(
                Query::And(vec![phrase("f"), phrase("d")]),
                QueryDemand::NoScores,
            ),
            Expected::Detail("f", PostingsDetail::Positions, PostingsDetail::DocsAndFreqs),
        ),
    ];
    struct Cancelled;
    impl crate::analysis::Cancellation for Cancelled {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    for (label, request, expected) in rows {
        let (snapshot, guard) = cold_snapshot(&source);
        assert_no_io(&snapshot, label);
        let registry = registry();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let cancel: &dyn crate::analysis::Cancellation = if label == "pre-cancelled" {
            &Cancelled
        } else {
            &NeverCancel
        };
        // PERF-07-F: a validation precedence rejection performs no bounded work.
        crate::search::perf07f_observation::reset();
        expected.assert(searcher.search(&request, &Budgets::new(), cancel), label);
        assert_no_bounded_execution(label);
        assert_no_io(&snapshot, label);
        drop(guard);
        q03_recover(&snapshot, &schema, false);
    }

    // Five frequency-requiring leaf operators and six reduced phrase/demand
    // cases. Every one has an independent cold owner and same-owner recovery.
    let mut capabilities = vec![
        (
            q03_request(v_term("d", "alpha"), QueryDemand::Legacy),
            Expected::Detail("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
        ),
        (
            q03_request(
                Query::Prefix {
                    field: "d".into(),
                    prefix: "alph".into(),
                },
                QueryDemand::Legacy,
            ),
            Expected::Detail("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
        ),
        (
            q03_request(
                Query::Glob {
                    field: "d".into(),
                    pattern: "alph*".into(),
                },
                QueryDemand::Legacy,
            ),
            Expected::Detail("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
        ),
        (
            q03_request(
                Query::Regex {
                    field: "d".into(),
                    pattern: "alpha".into(),
                },
                QueryDemand::Legacy,
            ),
            Expected::Detail("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
        ),
        (
            q03_request(
                Query::Fuzzy {
                    field: "d".into(),
                    value: "alpha".into(),
                    max_edits: 0,
                    transpositions: false,
                },
                QueryDemand::Legacy,
            ),
            Expected::Detail("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
        ),
    ];
    for (field, available) in [
        ("d", PostingsDetail::Docs),
        ("f", PostingsDetail::DocsAndFreqs),
    ] {
        for demand in [
            QueryDemand::Legacy,
            QueryDemand::NoScores,
            QueryDemand::CountOnly,
        ] {
            capabilities.push((
                q03_request(phrase(field), demand),
                Expected::Detail(field, PostingsDetail::Positions, available),
            ));
        }
    }
    assert_eq!(capabilities.len(), 11);
    for (request, expected) in &capabilities {
        let (snapshot, guard) = cold_snapshot(&source);
        let registry = registry();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        crate::search::perf07f_observation::reset();
        expected.assert(
            searcher.search(request, &Budgets::new(), &NeverCancel),
            "standalone capability",
        );
        assert_no_bounded_execution("standalone capability");
        assert_no_io(&snapshot, "standalone capability");
        drop(guard);
        q03_recover(&snapshot, &schema, false);
    }
    let empty_directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let empty_index =
        Index::create(empty_directory, schema.clone(), registry()).expect("truly empty index");
    let empty = empty_index.snapshot();
    assert_eq!(visibility(&empty), (0, 0, 0));
    empty.set_build_fault(crate::index::snapshot::BuildFault::Panic);
    let empty_guard = FaultGuard(Arc::clone(&empty));
    for (request, expected) in &capabilities {
        let registry = registry();
        let searcher = UnifiedSearcher::new(&empty, &schema, &registry, SearchLimits::default());
        crate::search::perf07f_observation::reset();
        expected.assert(
            searcher.search(request, &Budgets::new(), &NeverCancel),
            "empty capability",
        );
        assert_no_bounded_execution("empty capability");
        assert_no_io(&empty, "empty capability");
    }
    drop(empty_guard);
    q03_recover(&empty, &schema, true);

    // Keyword Phrase compilation still outranks detail validation. The complete
    // blue/red/blue owner is subsequently recovered without replacement.
    {
        let keyword_schema = Schema::new(
            vec![
                FieldDefinition::new(
                    "k",
                    FieldType::Keyword,
                    Cardinality::Single,
                    FieldOptions::new(true, true, true),
                )
                .with_normalizer("keyword")
                .with_postings_detail(PostingsDetail::Docs),
                FieldDefinition::new(
                    "n",
                    FieldType::I64,
                    Cardinality::Single,
                    FieldOptions::new(false, true, true),
                ),
            ],
            None,
        )
        .expect("keyword schema");
        let (k_directory, mut k_writer) = memory_writer(keyword_schema.clone());
        for (document_key, value) in [("a", "blue"), ("b", "red"), ("c", "blue")] {
            let mut document = Document::new(key(document_key));
            document
                .insert("k", FieldValues::Single(FieldValue::Keyword(value.into())))
                .expect("k");
            document
                .insert("n", FieldValues::Single(FieldValue::I64(1)))
                .expect("n");
            k_writer.insert(document).expect("insert");
        }
        k_writer.commit().expect("commit");
        let (snapshot, guard) = cold_snapshot(&k_writer.reader());
        let registry = registry();
        let searcher = UnifiedSearcher::new(
            &snapshot,
            &keyword_schema,
            &registry,
            SearchLimits::default(),
        );
        let request = UnifiedRequest {
            sort: Sort::new(vec![SortField::new("k", SortDirection::Asc)]),
            projection: Projection::Fields(vec!["k".into(), "n".into()]),
            ..UnifiedRequest::new(
                Query::Phrase {
                    field: "k".into(),
                    terms: vec!["blue".into()],
                },
                TopK { limit: 10 },
            )
        };
        match searcher.search(&request, &Budgets::new(), &NeverCancel) {
            Err(crate::search::SearchError::UnsupportedOperator { operator }) => {
                assert_eq!(operator, "phrase_on_non_text_field")
            }
            other => panic!("expected earlier Keyword compile error, got {other:?}"),
        }
        assert_no_io(&snapshot, "keyword phrase");
        drop(guard);
        let recovered = searcher
            .search(
                &UnifiedRequest {
                    demand: QueryDemand::NoScores,
                    query: Query::Term {
                        field: "k".into(),
                        value: FieldValue::Keyword("blue".into()),
                    },
                    ..request
                },
                &Budgets::new(),
                &NeverCancel,
            )
            .expect("same Keyword owner recovery");
        let expected: Vec<_> = ["a", "c"]
            .into_iter()
            .map(|key| {
                (
                    key,
                    None,
                    vec![
                        (
                            "k".into(),
                            FieldValues::Single(FieldValue::Keyword("blue".into())),
                        ),
                        ("n".into(), FieldValues::Single(FieldValue::I64(1))),
                    ],
                )
            })
            .collect();
        assert_unpaged_response(&recovered, None, 0, &expected, "Keyword recovery");
        assert!(snapshot.slot_is_ready(0));
        assert_eq!(snapshot.verification_count(), 1);
        assert_eq!(snapshot.reader_copy_used(), 0);
        drop(k_writer);
        drop(k_directory);
    }

    // Cursor precedence is measured on real committed owners with their own
    // admitted page and unchanged source/memory state around each rejection.
    let healthy = writer.reader();
    let registry = registry();
    let searcher = UnifiedSearcher::new(&healthy, &schema, &registry, SearchLimits::default());
    let first = searcher
        .search(
            &q03_page(None, QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("page1");
    q03_assert_page(&first, "b", healthy.binding_id());
    let token = first.next_cursor.clone().expect("token");
    assert_eq!(healthy.reader_copy_used(), 0);
    let before = q03_snapshot_state(&healthy);
    match searcher.search(
        &q03_page(Some(token.clone()), QueryDemand::Legacy),
        &Budgets::new(),
        &NeverCancel,
    ) {
        Err(crate::search::SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorSortMismatch,
        ))) => {}
        other => panic!("expected demand CursorSortMismatch, got {other:?}"),
    }
    assert_eq!(q03_snapshot_state(&healthy), before);
    assert_eq!(healthy.reader_copy_used(), 0);
    let second = searcher
        .search(
            &q03_page(Some(token.clone()), QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("same-PIT recovery");
    q03_assert_page(&second, "d", healthy.binding_id());

    let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry.clone())
        .expect("public reopen");
    let new_snapshot = reopened.snapshot();
    assert_ne!(new_snapshot.binding_id(), healthy.binding_id());
    let new_searcher =
        UnifiedSearcher::new(&new_snapshot, &schema, &registry, SearchLimits::default());
    let new_first = new_searcher
        .search(
            &q03_page(None, QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("new page1");
    q03_assert_page(&new_first, "b", new_snapshot.binding_id());
    assert_eq!(new_snapshot.reader_copy_used(), 0);
    let before = q03_snapshot_state(&new_snapshot);
    match new_searcher.search(
        &q03_page(Some(token.clone()), QueryDemand::NoScores),
        &Budgets::new(),
        &NeverCancel,
    ) {
        Err(crate::search::SearchError::Query(QueryError::InvalidQuery(
            InvalidQueryReason::CursorPitMismatch,
        ))) => {}
        other => panic!("expected new-PIT CursorPitMismatch, got {other:?}"),
    }
    assert_eq!(q03_snapshot_state(&new_snapshot), before);
    assert_eq!(new_snapshot.reader_copy_used(), 0);
    let recovered = new_searcher
        .search(
            &q03_page(None, QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("new owner recovery");
    q03_assert_page(&recovered, "b", new_snapshot.binding_id());
    let recovered = searcher
        .search(
            &q03_page(Some(token), QueryDemand::NoScores),
            &Budgets::new(),
            &NeverCancel,
        )
        .expect("old owner still recovers");
    q03_assert_page(&recovered, "d", healthy.binding_id());
}

#[derive(Clone, Copy, Debug)]
enum Expected {
    InvalidSortField(&'static str),
    InvalidDemand,
    UnsupportedPattern,
    Cancelled,
    EmptyInValues(&'static str),
    Detail(&'static str, PostingsDetail, PostingsDetail),
}

impl Expected {
    fn assert(self, result: crate::search::SearchResult<UnifiedResponse>, label: &str) {
        use crate::contract::error::{InvalidQueryReason, QueryError};
        match (self, result) {
            (
                Expected::InvalidSortField(field),
                Err(crate::search::SearchError::Query(QueryError::InvalidQuery(
                    InvalidQueryReason::InvalidSortField { field: actual },
                ))),
            ) => assert_eq!(actual, field, "{label}"),
            (
                Expected::InvalidDemand,
                Err(crate::search::SearchError::Query(QueryError::InvalidQuery(
                    InvalidQueryReason::InvalidDemandCombination { reason },
                ))),
            ) => assert_eq!(
                reason, "no-scores requires an explicit sort for positive lexical queries",
                "{label}"
            ),
            (
                Expected::UnsupportedPattern,
                Err(crate::search::SearchError::Analysis(
                    crate::analysis::AnalysisError::UnsupportedPattern { reason },
                )),
            ) => assert!(reason.starts_with("invalid regex:"), "{label}: {reason}"),
            (Expected::Cancelled, Err(crate::search::SearchError::Cancelled)) => {}
            (
                Expected::EmptyInValues(field),
                Err(crate::search::SearchError::Query(QueryError::InvalidQuery(
                    InvalidQueryReason::EmptyInValues { field: actual },
                ))),
            ) => assert_eq!(actual, field, "{label}"),
            (Expected::Detail(field, required, available), other) => {
                assert_detail_error(other, field, required, available, label)
            }
            (expected, other) => panic!("{label}: expected {expected:?}, got {other:?}"),
        }
    }
}
