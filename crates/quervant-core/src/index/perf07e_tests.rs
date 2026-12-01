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
use crate::search::{UnifiedRequest, UnifiedResponse, UnifiedSearcher};
use crate::segment::format::{ContainerView, SectionKind, parse_container};
use crate::segment::{CodecSchema, SegmentLimits, SegmentReader};
use crate::storage::{Directory, MemoryDirectory, ReadHandle, StorageKey};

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

fn count(snapshot: &crate::index::ReaderSnapshot, schema: &Schema, query: Query) -> u64 {
    let registry = registry();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let response = searcher
        .search(
            &UnifiedRequest::count_only(query),
            &crate::contract::Budgets::new(),
            &crate::analysis::NeverCancel,
        )
        .expect("count query");
    response.total_hits
}

fn match_all_count(snapshot: &crate::index::ReaderSnapshot, schema: &Schema) -> u64 {
    count(snapshot, schema, Query::MatchAll)
}

fn alpha_count_in(snapshot: &crate::index::ReaderSnapshot, schema: &Schema, field: &str) -> u64 {
    count(
        snapshot,
        schema,
        Query::Term {
            field: field.to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        },
    )
}

fn alpha_count(snapshot: &crate::index::ReaderSnapshot, schema: &Schema) -> u64 {
    alpha_count_in(snapshot, schema, "title")
}

/// Read the authoritative `CURRENT` bytes through the public `Directory` seam.
fn current_bytes(directory: &dyn Directory) -> Vec<u8> {
    let storage_key = StorageKey::parse("index/CURRENT").expect("current key");
    let handle: Box<dyn ReadHandle> = directory.open_read(&storage_key).expect("open CURRENT");
    let mut buffer = vec![0u8; handle.len() as usize];
    let mut read = 0usize;
    while read < buffer.len() {
        let n = handle
            .read_at(read as u64, &mut buffer[read..])
            .expect("read CURRENT");
        if n == 0 {
            break;
        }
        read += n;
    }
    buffer.truncate(read);
    buffer
}

/// The single committed segment of a snapshot, as verified bytes.
fn segment_bytes(snapshot: &crate::index::ReaderSnapshot) -> Vec<u8> {
    assert_eq!(snapshot.segment_count(), 1, "one segment");
    let guard = snapshot.open_segment_reader(0).expect("segment reader");
    guard.reader().bytes().to_vec()
}

fn assert_sections_and_features(
    bytes: &[u8],
    detail: PostingsDetail,
    expected_norms: &[u64],
) -> SegmentReader {
    let reader = SegmentReader::open(bytes.to_vec(), SegmentLimits::default()).expect("open");
    let limits = SegmentLimits::default();
    let view = parse_container(bytes, &limits).expect("parse");
    assert_no_dictionary(&view);
    // Exact sorted required-feature list.
    let mut expected = vec![
        (crate::segment::format::FEATURE_BASELINE, 1),
        (crate::segment::format::FEATURE_STORED, 1),
        (crate::segment::format::FEATURE_FIELD_NORMS, 1),
        (crate::segment::format::FEATURE_STORED_BLOCKS, 1),
    ];
    if detail != PostingsDetail::Positions {
        expected.push((crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1));
    }
    expected.sort_unstable();
    let mut actual = reader.required_features().to_vec();
    actual.sort_unstable();
    actual.dedup();
    let mut expected_dedup = expected.clone();
    expected_dedup.dedup();
    assert_eq!(actual, expected_dedup, "{detail:?} required features");
    for feature in [
        crate::segment::format::FEATURE_POSITIONAL,
        crate::segment::format::FEATURE_SPLIT_POSTINGS,
        crate::segment::format::FEATURE_ADAPTIVE_POSTINGS,
    ] {
        assert!(
            !reader.required_features().contains(&(feature, 1)),
            "{detail:?} must not declare {feature:#06x}"
        );
    }
    assert!(reader.optional_features().is_empty(), "{detail:?} optional");
    // Exact sorted section-kind list.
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
    // Descriptor version from the actual Schema section bytes.
    let schema_section = reader
        .sections()
        .iter()
        .find(|section| section.kind == SectionKind::Schema)
        .expect("schema section");
    let start = schema_section.offset as usize;
    let version = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
    assert_eq!(
        version,
        if detail == PostingsDetail::Positions {
            1
        } else {
            2
        },
        "{detail:?} descriptor version"
    );
    // Real persisted norms for the surviving document.
    let norms = reader.field_norms().expect("norms");
    assert_eq!(
        norms.field(0).expect("title norms").lengths(),
        expected_norms,
        "{detail:?} norms"
    );
    assert_eq!(reader.schema().field_id("title"), Some(0));
    assert_eq!(
        reader.schema().field(0).expect("field").postings_detail,
        detail
    );
    reader
}

fn assert_no_dictionary(view: &ContainerView<'_>) {
    assert!(
        view.body(SectionKind::Dictionary).is_none(),
        "no empty dictionary object"
    );
    assert!(view.body(SectionKind::Postings).is_none(), "no postings");
}

// ---------------------------------------------------------------------------
// M06-PD — three isolated partial-deletion fixtures
// ---------------------------------------------------------------------------

#[test]
fn perf07e_m06_empty_deleted_and_noop_generations() {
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
        assert_eq!(snapshot.generation(), Some(1));
        assert_eq!(snapshot.segment_count(), 1);
        assert_eq!(match_all_count(&snapshot, &schema), 2);
        assert_eq!(alpha_count(&snapshot, &schema), 1);
        let original_bytes = segment_bytes(&snapshot);
        let original_current = current_bytes(directory.as_ref());
        let pit = writer.pin().expect("pin g1");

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
        assert_eq!(snapshot.segment_count(), 1);
        assert_eq!(match_all_count(&snapshot, &schema), 1);
        assert_eq!(alpha_count(&snapshot, &schema), 0);
        assert_eq!(
            segment_bytes(&snapshot),
            original_bytes,
            "{detail:?} pristine"
        );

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
        assert_eq!(snapshot.generation(), Some(3));
        let compacted_bytes = segment_bytes(&snapshot);
        let reader = assert_sections_and_features(&compacted_bytes, detail, &[0]);
        assert_eq!(reader.doc_count(), 1);
        assert_eq!(reader.doc_key(0).expect("key"), key("b"));
        assert_eq!(*reader.live_docs().expect("live"), vec![true]);
        let stored = reader.stored_doc(0).expect("stored");
        assert_eq!(stored.key, key("b"));
        assert_eq!(stored.get(0), FieldValues::Absent);
        assert!(reader.dictionary().is_none());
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
        assert_eq!(match_all_count(&snapshot, &schema), 1);
        assert_eq!(alpha_count(&snapshot, &schema), 0);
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
        assert_eq!(segment_bytes(&writer.reader()), compacted_bytes);

        // PD5: fresh reopen observes the same generation and empty output.
        drop(snapshot);
        let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
            .expect("reopen");
        let reopened_snapshot = reopened.snapshot();
        assert_eq!(reopened_snapshot.generation(), Some(3));
        assert_eq!(reopened_snapshot.segment_count(), 1);
        assert_eq!(segment_bytes(&reopened_snapshot), compacted_bytes);
        assert_eq!(match_all_count(&reopened_snapshot, &schema), 1);
        assert_eq!(alpha_count(&reopened_snapshot, &schema), 0);

        // PD6: the held g1 PIT is unchanged.
        let held_snapshot = pit.snapshot();
        assert_eq!(held_snapshot.generation(), Some(1));
        assert_eq!(match_all_count(held_snapshot, &schema), 2);
        assert_eq!(alpha_count(held_snapshot, &schema), 1);
        assert_eq!(segment_bytes(held_snapshot), original_bytes);
        assert_ne!(current_bytes(directory.as_ref()), original_current);
        drop(held_snapshot);
        drop(reopened_snapshot);
        drop(pit);

        // Byte-for-byte producer differential: the ordinary builder emits the same
        // no-term output for the surviving document.
        let mut builder = crate::segment::SegmentBuilder::new(schema.clone(), registry())
            .expect("builder")
            .with_layout(crate::segment::Layout::Insertion);
        let mut document = crate::segment::SegmentDocument::new(key("b")).with_revision(1);
        let _ = &mut document;
        builder.add_document(document).expect("add");
        let expected = builder.build().expect("build").bytes;
        assert_eq!(
            expected, compacted_bytes,
            "{detail:?} producer differential"
        );
    }
}

// ---------------------------------------------------------------------------
// M06 — original empty/deleted/no-op generation schedule
// ---------------------------------------------------------------------------

#[test]
fn perf07e_m06_reduced_empty_deleted_generations() {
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

    let lexical = |value: &str, text: &str| {
        let mut document = Document::new(key(value));
        for field in ["d", "f", "p"] {
            document
                .insert(
                    field,
                    FieldValues::Single(FieldValue::Text(text.to_owned())),
                )
                .expect("lexical");
        }
        document
    };

    // g1: a with all lexical fields Absent and n1.
    let mut a = Document::new(key("a"));
    a.insert("n", FieldValues::Single(FieldValue::I64(1)))
        .expect("n");
    writer.insert(a).expect("insert a");
    let g1 = writer.commit().expect("commit g1");
    assert_eq!((g1.generation, g1.documents, g1.segments_added), (1, 1, 1));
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
    let snapshot = writer.reader();
    assert_eq!(match_all_count(&snapshot, &schema), 1);
    assert_eq!(alpha_count_in(&snapshot, &schema, "p"), 0);
    drop(snapshot);

    // g2: b with literal empty strings in each lexical field and n2.
    let mut b = lexical("b", "");
    b.insert("n", FieldValues::Single(FieldValue::I64(2)))
        .expect("n");
    writer.insert(b).expect("insert b");
    let g2 = writer.commit().expect("commit g2");
    assert_eq!((g2.generation, g2.documents, g2.segments_added), (2, 1, 1));
    let snapshot = writer.reader();
    assert_eq!(snapshot.segment_count(), 2);
    assert_eq!(match_all_count(&snapshot, &schema), 2);
    assert_eq!(alpha_count_in(&snapshot, &schema, "p"), 0);
    drop(snapshot);

    // g3: delete both and commit; both physical segments remain referenced.
    writer
        .delete_keys_for_retention(&[key("a"), key("b")], "perf07e-m06")
        .expect("delete all");
    let g3 = writer.commit().expect("commit g3");
    assert_eq!((g3.generation, g3.documents, g3.segments_added), (3, 0, 0));
    let snapshot = writer.reader();
    assert_eq!(snapshot.segment_count(), 2, "physical segments retained");
    assert_eq!(match_all_count(&snapshot, &schema), 0);
    assert_eq!(alpha_count_in(&snapshot, &schema, "p"), 0);
    drop(snapshot);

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
    assert_eq!(snapshot.segment_count(), 0, "no segments remain");
    assert_eq!(match_all_count(&snapshot, &schema), 0);
    assert_eq!(alpha_count_in(&snapshot, &schema, "p"), 0);
    drop(snapshot);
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

    // Schema v2 + E survive a zero-segment generation, and capability rejection
    // remains declaration-based.
    let manifest = writer.committed_manifest().expect("manifest");
    assert!(manifest.schema.has_reduced_postings_detail());
    assert!(
        manifest
            .required_features
            .contains(&(crate::segment::format::FEATURE_FIELD_POSTINGS_DETAIL, 1))
    );
    let reopened = Index::open_existing(Arc::clone(&directory), schema.clone(), registry())
        .expect("reopen g4");
    let reopened_snapshot = reopened.snapshot();
    assert_eq!(reopened_snapshot.generation(), Some(4));
    assert_eq!(reopened_snapshot.segment_count(), 0);
    assert_eq!(match_all_count(&reopened_snapshot, &schema), 0);
    assert_eq!(alpha_count_in(&reopened_snapshot, &schema, "p"), 0);
    // Positive Docs scoring and reduced phrases still reject at zero documents.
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
    assert!(matches!(
        searcher.search(
            &legacy,
            &crate::contract::Budgets::new(),
            &crate::analysis::NeverCancel
        ),
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. }
            )
        ))
    ));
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
    assert!(matches!(
        searcher.search(
            &phrase,
            &crate::contract::Budgets::new(),
            &crate::analysis::NeverCancel
        ),
        Err(crate::search::SearchError::Query(
            crate::contract::error::QueryError::InvalidQuery(
                crate::contract::error::InvalidQueryReason::UnsupportedPostingsDetail { .. }
            )
        ))
    ));
    let _: Option<UnifiedResponse> = None;
    let _: Option<CodecSchema> = None;
}
