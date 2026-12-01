//! PERF-07-E index-level bodies: compaction liveness, no-term generations and
//! partial-deletion output representation (M06 and the three M06-PD fixtures).

use std::sync::Arc;

use crate::analysis::AnalyzerRegistry;
use crate::contract::Projection;
use crate::contract::TopK;
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::query::Query;
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::index::{Index, IndexWriter};
use crate::search::SearchLimits;
use crate::search::{UnifiedRequest, UnifiedSearcher};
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
            &crate::analysis::NeverCancel,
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

    let first_merge = writer.compact().expect("first compact");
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
    assert_persisted_manifest(directory.as_ref(), &schema, 2, 2, 2, true);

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
    assert_persisted_manifest(directory.as_ref(), &schema, 3, 2, 2, true);

    // g4: compact to zero segments.
    let merged = writer.compact().expect("compact all deleted");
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
    assert!(manifest.segments.is_empty());
    let g4_current = current_bytes(directory.as_ref());
    let repeated = writer.compact().expect("repeat compact");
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
    match searcher.search(
        &legacy,
        &crate::contract::Budgets::new(),
        &crate::analysis::NeverCancel,
    ) {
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
    match searcher.search(
        &phrase,
        &crate::contract::Budgets::new(),
        &crate::analysis::NeverCancel,
    ) {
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
        let merged = writer.compact().expect("compact");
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
        // Reference identity against the actual snapshot metadata.
        let manifest_ref = &manifest.segments[0];
        assert_eq!(manifest_ref.segment_id, compacted_meta.segment_id());
        assert_eq!(manifest_ref.object_key, compacted_meta.object_key());
        assert_eq!(manifest_ref.content_algorithm, 0, "sha256-v1");
        assert_eq!(
            manifest_ref.content_length,
            compacted_meta.descriptor().length
        );
        assert_eq!(
            manifest_ref.content_digest,
            *compacted_meta.descriptor().digest.as_bytes()
        );
        assert_eq!(
            manifest_ref.time_bounds,
            compacted_meta.time_bounds().cloned()
        );
        assert_eq!(
            manifest_ref.required_features,
            compacted_meta.required_features().to_vec()
        );
        assert_eq!(
            manifest_ref.optional_features,
            compacted_meta.optional_features().to_vec()
        );
        let verified = SegmentReader::open(compacted_bytes.clone(), SegmentLimits::default())
            .expect("verify reference");
        assert_eq!(
            manifest_ref.content_length,
            verified.bytes().len() as u64,
            "reference length matches bytes"
        );
        assert_eq!(
            manifest.schema,
            verified.schema().clone(),
            "manifest schema equals actual segment schema"
        );
        let compacted_current = current_bytes(directory.as_ref());

        // PD4: a repeated compact is a typed no-op with no new generation.
        let repeated = writer.compact().expect("repeat compact");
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
        assert_eq!(reopened_snapshot.segments()[0].bytes(), compacted_bytes);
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

#[test]
fn perf07e_m04_existing_index_detail_change_rejected() {
    let details = [
        PostingsDetail::Docs,
        PostingsDetail::DocsAndFreqs,
        PostingsDetail::Positions,
    ];
    // Six ordered distinct-detail transitions.
    for committed in details {
        let directory = committed_directory(committed);
        let before = current_bytes(directory.as_ref());
        for requested in details {
            if requested == committed {
                continue;
            }
            let error =
                Index::open_existing(Arc::clone(&directory), title_schema(requested), registry())
                    .err()
                    .unwrap_or_else(|| {
                        panic!("{committed:?} -> {requested:?} must be rejected on reopen")
                    });
            match error {
                crate::index::IndexError::SchemaMismatch { detail } => {
                    assert!(
                        detail.contains("differ from the supplied schema"),
                        "{committed:?} -> {requested:?}: {detail}"
                    );
                }
                other => {
                    panic!("{committed:?} -> {requested:?}: expected SchemaMismatch, got {other:?}")
                }
            }
            // The committed objects are untouched by a rejected open.
            assert_eq!(current_bytes(directory.as_ref()), before);
        }
        // The original schema still opens and serves the same state.
        let reopened =
            Index::open_existing(Arc::clone(&directory), title_schema(committed), registry())
                .expect("original schema reopens");
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.generation(), Some(1));
        assert_eq!(visibility(&snapshot), (1, 1, 1));
        match_all_count_at(
            &snapshot,
            &title_schema(committed),
            1,
            1,
            "M04 original reopen",
        );
    }

    // A genuine default (v1, all-Positions) index rejects a reduced reopen without
    // rewriting the historical default schema or its bytes.
    let default_directory = committed_directory(PostingsDetail::Positions);
    let default_current = current_bytes(default_directory.as_ref());
    for reduced in [PostingsDetail::Docs, PostingsDetail::DocsAndFreqs] {
        assert!(matches!(
            Index::open_existing(
                Arc::clone(&default_directory),
                title_schema(reduced),
                registry(),
            ),
            Err(crate::index::IndexError::SchemaMismatch { .. })
        ));
        assert_eq!(
            current_bytes(default_directory.as_ref()),
            default_current,
            "rejected reopen leaves CURRENT untouched"
        );
    }
    let reopened = Index::open_existing(
        Arc::clone(&default_directory),
        title_schema(PostingsDetail::Positions),
        registry(),
    )
    .expect("default schema still opens");
    assert_eq!(reopened.snapshot().generation(), Some(1));
}
