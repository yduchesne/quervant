use super::{UnifiedRequest, UnifiedSearcher};
use crate::analysis::{AnalyzerRegistry, NeverCancel};
use crate::contract::budget::Budgets;
use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
use crate::contract::query::Query;
use crate::contract::result::{Projection, QueryDemand, Sort, SortDirection, SortField, TopK};
use crate::contract::schema::{FieldDefinition, FieldOptions, Schema};
use crate::contract::value::{FieldType, FieldValue};
use crate::index::Index;
use crate::search::SearchLimits;
use crate::search::execute::perf07f_observation as counts;
use crate::storage::{Directory, MemoryDirectory};
use std::sync::Arc;

/// Use the public benchmark request shape. Warm it with that same request so
/// the test also exercises natural publication of the posting and key proofs.
#[test]
fn ordered_prefix_skips_physical_decoding_and_ranking_with_exact_response() {
    let schema = Schema::new(
        vec![
            FieldDefinition::new(
                "doc_id",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            ),
            FieldDefinition::new(
                "key",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, false),
            ),
        ],
        None,
    )
    .expect("schema");
    let registry = AnalyzerRegistry::builtin();
    let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
    let index =
        Index::create(Arc::clone(&directory), schema.clone(), registry.clone()).expect("index");
    let mut writer = index.writer().expect("writer");
    for n in 0..8_200 {
        let key = format!("d{n:08}");
        let mut document = Document::new(DocumentKey::new(key.clone()).expect("document key"));
        document
            .insert("doc_id", FieldValues::Single(FieldValue::Keyword(key)))
            .expect("doc_id");
        let term = if n % 2 == 0 { "common" } else { "other" };
        document
            .insert(
                "key",
                FieldValues::Single(FieldValue::Keyword(term.to_owned())),
            )
            .expect("key");
        writer.insert(document).expect("insert");
    }
    writer.commit().expect("commit");
    drop(writer);
    let snapshot = Index::open_existing(directory, schema.clone(), registry.clone())
        .expect("reopen committed corpus")
        .snapshot();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    let mut req = UnifiedRequest::new(
        Query::Term {
            field: "key".to_owned(),
            value: FieldValue::Keyword("common".to_owned()),
        },
        TopK::new(10).expect("top K"),
    );
    req.sort = Sort::new(vec![SortField::new("doc_id", SortDirection::Asc)]);
    req.projection = Projection::Fields(vec!["doc_id".to_owned()]);
    let run = |r: &UnifiedRequest| {
        searcher
            .search(r, &Budgets::new(), &NeverCancel)
            .expect("search")
    };
    run(&req);
    run(&req);
    for demand in [QueryDemand::Legacy, QueryDemand::NoScores] {
        req.demand = demand;
        counts::reset();
        let optimized = run(&req);
        let observed = counts::snapshot();
        assert_eq!(observed.physical_rows, 128, "{demand:?}");
        assert_eq!(observed.shared_candidate_attempts, 11);
        assert_eq!(optimized.total_hits, 4_100);
        assert!(optimized.next_cursor.is_some());
        let ordinary = {
            let _guard = counts::ForceMaterializedGuard::arm();
            run(&req)
        };
        assert_eq!(
            optimized, ordinary,
            "including projection, scores and cursor"
        );
    }
    req.sort = Sort::new(vec![SortField::new("doc_id", SortDirection::Desc)]);
    counts::reset();
    let desc = run(&req);
    assert_eq!(desc.hits[0].key.as_str(), "d00008198");
    assert_eq!(counts::snapshot().physical_rows, 4_100);
}
