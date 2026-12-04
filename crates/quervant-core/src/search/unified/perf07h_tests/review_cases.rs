//! Public response oracles and paired controls for H acceptance rows.
use super::*;

fn public(searcher: &UnifiedSearcher<'_>, request: &UnifiedRequest) -> UnifiedResponse {
    searcher
        .search(request, &Budgets::new(), &NeverCancel)
        .expect("public result")
}

fn materialized(searcher: &UnifiedSearcher<'_>, request: &UnifiedRequest) -> UnifiedResponse {
    let _guard = execute::perf07f_observation::ForceMaterializedGuard::arm();
    public(searcher, request)
}

pub(super) fn assert_first_and_next(
    searcher: &UnifiedSearcher<'_>,
    request: &UnifiedRequest,
    first: &str,
    second: &str,
    total: u64,
) {
    let page = public(searcher, request);
    assert_eq!(page, materialized(searcher, request));
    assert_eq!(page.total_hits, total);
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].key.as_str(), first);
    let token = page.next_cursor.expect("another hit");
    assert_eq!(token.last_key().as_str(), first);
    let mut next = request.clone();
    next.after = Some(token);
    let lookahead = public(searcher, &next);
    assert_eq!(lookahead, materialized(searcher, &next));
    assert_eq!(lookahead.total_hits, total);
    assert_eq!(lookahead.hits.len(), 1);
    assert_eq!(lookahead.hits[0].key.as_str(), second);
}

pub(super) fn positive_pages(snapshot: &crate::index::ReaderSnapshot, schema: &Schema) {
    use crate::search::score::c3_score_observation as bm25;
    use crate::segment::column::perf07h_bounds_observation as bounds;
    use crate::segment::postings::perf07b_observation as positions;
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    // Values 0..9 occur twice. Remaining winning ranks occur in the first block.
    let mut order = Vec::new();
    for rank in 0..10 {
        order.extend([127 - rank, 256 + rank]);
    }
    order.extend((0..=117).rev());
    for k in [10usize, 100] {
        for (field, direction) in [
            ("rank", SortDirection::Asc),
            ("rank_rev", SortDirection::Desc),
        ] {
            for demand in [QueryDemand::NoScores, QueryDemand::Legacy] {
                let request = positive_request(field, direction, demand, k);
                let builds = bounds::construction_attempts();
                let allocations = bounds::allocation_attempts();
                let mut reference = None;
                for arm in 0..3 {
                    let _off = (arm == 1).then(perf07h_observation::DisableGuard::arm);
                    let _materialized =
                        (arm == 2).then(execute::perf07f_observation::ForceMaterializedGuard::arm);
                    perf07h_observation::reset();
                    perf07f_observation::reset();
                    positions::reset();
                    bm25::reset();
                    let before_meta = crate::segment::reader::b3_meta_reads();
                    let page = public(&searcher, &request);
                    assert_page(&page, snapshot, snapshot.generation(), 512, &order[..k]);
                    assert_eq!(
                        bm25::calls(),
                        if demand == QueryDemand::Legacy { k } else { 0 }
                    );
                    let token = page.next_cursor.as_ref().expect("K+1");
                    let last = order[k - 1];
                    let rank = h_rank_value(last).expect("single winning rank");
                    let value = if field == "rank" {
                        format!("r{rank:04}")
                    } else {
                        reverse_rank_value(rank)
                    };
                    assert_eq!(
                        token.last_sort_values(),
                        &[crate::search::SortValue::Value(FieldValue::Keyword(value))]
                    );
                    for (hit, &id) in page.hits.iter().zip(&order) {
                        let tf = 1 + (id % 3) as u64;
                        let score = (demand == QueryDemand::Legacy).then(|| {
                            crate::search::perf07f_support::bm25_oracle(tf, tf, 512, 512, 1023)
                                .to_bits()
                        });
                        assert_eq!(hit.score.map(f64::to_bits), score);
                    }
                    let counts = perf07f_observation::snapshot();
                    if arm < 2 {
                        assert_eq!(counts.topk_admissions, 1);
                        assert_eq!(counts.physical_rows, 512);
                        assert_eq!(perf07h_observation::duplicate_checks(), 512);
                        assert_eq!(crate::segment::reader::b3_meta_reads() - before_meta, 512);
                        let reads = positions::counts();
                        assert_eq!((reads.position_bytes, reads.position_varints), (0, 0));
                        assert_eq!(
                            perf07h_observation::ordinary_preparations(),
                            if arm == 0 { 384 } else { 512 }
                        );
                    } else {
                        assert_eq!(counts.topk_admissions, 0);
                        assert_eq!(counts.materialized_leaf_entries, 1);
                    }
                    assert_eq!(
                        perf07h_observation::block_decisions(),
                        if arm == 0 { 4 } else { 0 }
                    );
                    assert_eq!(
                        perf07h_observation::pruned_rows(),
                        if arm == 0 { 128 } else { 0 }
                    );
                    if let Some(expected) = &reference {
                        assert_eq!(&page, expected);
                    } else {
                        reference = Some(page);
                    }
                }
                assert_eq!(bounds::construction_attempts(), builds);
                assert_eq!(bounds::allocation_attempts(), allocations);
                let mut next = request.clone();
                next.after = reference.expect("three arms").next_cursor;
                assert_eq!(paid_ids(&public(&searcher, &next))[0], order[k]);
            }
        }
    }
}

pub(super) fn duplicate_controls(prepared: &PreparedStrict<'_>, limits: SearchLimits, on: &HRun) {
    for force_materialized in [false, true] {
        let _off = perf07h_observation::DisableGuard::arm();
        let _materialized =
            force_materialized.then(execute::perf07f_observation::ForceMaterializedGuard::arm);
        let run = collect_h(prepared, QueryDemand::NoScores, limits, &NeverCancel);
        assert_eq!(duplicate_error(&run), duplicate_error(on));
        assert_eq!(run.h_block_decisions, 0);
        assert_eq!(
            (run.total_hits, run.heap_len, run.retained_global_bytes),
            (on.total_hits, on.heap_len, on.retained_global_bytes)
        );
        if force_materialized {
            assert_eq!(run.observations.topk_admissions, 0);
            assert!(run.observations.materialized_leaf_entries > 0);
        } else {
            assert_eq!((run.work, run.scanned), (on.work, on.scanned));
            assert_eq!(run.ledger_receipts, on.ledger_receipts);
        }
    }
}

pub(super) fn committed_mask(sparse: bool, dead: &[usize]) -> std::sync::Arc<ReaderSnapshot> {
    committed_shaped_mask(sparse, dead, None)
}

pub(super) fn committed_shaped_mask(
    sparse: bool,
    dead: &[usize],
    changed: Option<(usize, RankShape)>,
) -> std::sync::Arc<ReaderSnapshot> {
    use crate::contract::document::MutationRequest;
    use crate::storage::{Directory, MemoryDirectory};
    let directory: std::sync::Arc<dyn Directory> = std::sync::Arc::new(MemoryDirectory::new());
    let index = Index::create_with_limits(
        directory.clone(),
        h_schema(),
        AnalyzerRegistry::builtin(),
        h_limits(),
    )
    .expect("index");
    let mut writer = index.writer().expect("writer");
    for i in 0..512 {
        let mut doc = h_document(i);
        if sparse && i % 2 == 1 {
            let text = FieldValues::Single(FieldValue::Text(vec!["other"; 1 + i % 3].join(" ")));
            for field in ["p", "d", "f"] {
                doc.insert(field, text.clone()).expect("text");
            }
        }
        if let Some((id, shape)) = changed {
            if id == i {
                let rank = match shape {
                    RankShape::Missing => FieldValues::Absent,
                    RankShape::Null => FieldValues::ExplicitNull,
                    RankShape::MultiOne => {
                        FieldValues::Multi(vec![FieldValue::Keyword("r000000".into())])
                    }
                };
                doc.insert("rank", rank).expect("physical sort state");
            }
        }
        writer.insert(doc).expect("physical row");
    }
    // Fresh writes encode width 1024. Compact one masked sentinel out of a
    // single source segment to obtain width 128 and retain the exact row order.
    let sentinel = DocumentKey::new("zz-mask-seed").expect("key");
    writer
        .insert(Document::new(sentinel.clone()))
        .expect("sentinel");
    writer.commit().expect("commit fixture");
    writer
        .apply(MutationRequest::delete(sentinel))
        .expect("mask sentinel");
    writer.commit().expect("commit sentinel mask");
    let merged = writer.compact().expect("compact to width 128");
    assert!(!merged.no_op);
    assert_eq!(merged.documents, 512);
    for id in dead {
        let key = DocumentKey::new(format!("doc-{id:04}")).expect("key");
        writer
            .apply(MutationRequest::delete(key))
            .expect("mask fixture row");
    }
    writer.commit().expect("commit acceptance mask");
    drop(writer);
    let index = Index::open_with_limits(
        directory,
        h_schema(),
        AnalyzerRegistry::builtin(),
        h_limits(),
    )
    .expect("reopen");
    let snapshot = index.snapshot();
    assert_eq!(snapshot.segment_count(), 1);
    let guard = snapshot.open_segment_reader(0).expect("owner");
    let reader = guard.reader();
    assert_eq!(reader.doc_count(), 512);
    for i in 0..512 {
        assert_eq!(
            reader.doc_key(i).expect("physical row").as_str(),
            format!("doc-{i:04}")
        );
    }
    let columns = ColumnAccess::open(reader).expect("columns");
    let rank = reader.schema().field_id("rank").expect("rank");
    let bound = columns
        .bind_keyword_sort_ordinal(rank)
        .expect("bind")
        .expect("ordinal");
    let view = bound.pruning_view().expect("persisted H metadata");
    assert_eq!(view.block_index(127), Some(0));
    assert_eq!(view.block_index(128), Some(1));
    snapshot
}

pub(super) fn mask_accounting(
    prepared: &PreparedStrict<'_>,
    on: &HRun,
    physical: u64,
    matches: u64,
) {
    let max = u64::MAX;
    let entries = 3 * matches;
    let bytes = 128 * matches;
    assert_eq!(on.observations.physical_rows, physical);
    assert_eq!(
        on.observations.primary_preflight_bytes.iter().max(),
        Some(&bytes)
    );
    let exact = pf_limits(entries, bytes, max, max);
    let off = {
        let _off = perf07h_observation::DisableGuard::arm();
        collect_h(prepared, QueryDemand::NoScores, exact, &NeverCancel)
    };
    assert!(off.result.is_ok());
    assert_eq!(
        (off.work, off.scanned, off.total_hits),
        (on.work, on.scanned, on.total_hits)
    );
    assert_eq!(off.ledger_receipts, on.ledger_receipts);
    assert_eq!(off.h_preparations, matches as usize);
    for (entry_cap, byte_cap, peak) in [(entries - 1, max, entries), (max, bytes - 1, bytes)] {
        let run = collect_h(
            prepared,
            QueryDemand::NoScores,
            pf_limits(entry_cap, byte_cap, max, max),
            &NeverCancel,
        );
        expect_resource_limit(&run.result, peak - 1, peak, "effective-live peak");
    }
}

pub(super) fn public_parity(
    searcher: &UnifiedSearcher<'_>,
    request: &UnifiedRequest,
    expected: &UnifiedResponse,
) {
    {
        let _off = perf07h_observation::DisableGuard::arm();
        assert_eq!(&public(searcher, request), expected);
    }
    assert_eq!(&materialized(searcher, request), expected);
}

pub(super) fn losing_decode_errors() {
    use crate::segment::SegmentError;
    let vector_size = std::mem::size_of::<FieldValue>() as u64;
    for (multi, limits, limit, requested) in [
        (
            false,
            segment_limits(128).with_max_section_decode_bytes(79),
            79,
            80,
        ),
        (
            true,
            segment_limits(128).with_max_single_allocation(vector_size - 1),
            vector_size - 1,
            vector_size,
        ),
    ] {
        let mut entries: Vec<_> = (0..128)
            .map(|i| (format!("a-{i:05}"), keyword("a")))
            .collect();
        let value = FieldValue::Keyword("z".repeat(80));
        let long = if multi {
            FieldValues::Multi(vec![value])
        } else {
            FieldValues::Single(value)
        };
        entries.push(("z-00128".into(), long));
        let snapshot = snapshot_of_parts(
            vec![custom_parts(&entries, 128, COMMON)],
            segment_limits(128),
        );
        let request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 1);
        let schema = h_schema();
        let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        with_prepared_strict(&snapshot, &schema, &request, generous, |prepared| {
            let owner = prepared.readers[0];
            let translation = prepared
                .map
                .bind_segment(&prepared.guards[0])
                .expect("translation");
            let identity = owner.ready_key_identity().expect("Ready B3");
            for enabled in [true, false] {
                let columns = ColumnAccess::from_columns_for_test(
                    owner
                        .open_columns()
                        .expect("columns")
                        .expect("present")
                        .with_perf07h_query_limits(limits),
                );
                let bound = columns
                    .bind_keyword_sort_ordinal(prepared.ordinal_field)
                    .expect("bind")
                    .expect("ordinal");
                let view = bound.pruning_view().expect("retained bounds");
                assert!(
                    view.admitted_bound(1).is_none(),
                    "late value declines the optional proof"
                );
                let mut pruner = enabled.then(|| KeywordBlockPruner::new(view));
                let mut heap = BinaryHeap::new();
                let mut budget = CandidateBudget::new(&generous);
                let mut scope = None;
                let mut audit = OrdinalHeapAudit::new();
                let mut hashes = CompactHashAudit::new();
                let mut experiment = d3c::State::for_test(d3c::Kind::Linear, d3c::Profile::P0, 1);
                perf07h_observation::reset();
                for id in 0..=128 {
                    let result = consider_compact_ordinal_candidate::<true>(
                        &columns,
                        owner.schema(),
                        &request,
                        id,
                        0,
                        0.0,
                        false,
                        None,
                        &bound,
                        &translation,
                        &identity,
                        &mut audit,
                        &mut hashes,
                        &mut heap,
                        2,
                        &mut budget,
                        &mut scope,
                        &mut experiment,
                        pruner.as_mut(),
                    );
                    if id < 128 {
                        result.expect("ordinary matched short row");
                    } else {
                        assert_eq!(heap.len(), 2, "long row loses to two retained short values");
                        assert!(
                            matches!(result, Err(SearchError::Segment(SegmentError::LimitExceeded {
                            limit: actual, requested: need })) if (actual, need) == (limit, requested)),
                            "{multi} {enabled}"
                        );
                    }
                }
                assert_eq!(perf07h_observation::pruned_rows(), 0);
            }
        });
    }
}

fn consume_proof(reader: &crate::segment::SegmentReader, field: u32, term: &str) {
    let mut cursor = reader
        .postings(field, term)
        .expect("posting")
        .expect("known term")
        .into_doc_freq();
    while cursor
        .next_with(&NeverCancel)
        .expect("canonical row")
        .is_some()
    {}
}

pub(super) fn proof_refusals() {
    use crate::segment::reader::{
        B3Probe, B3ProbeOutcome, b3_build_attempts, clear_b3_probe, set_b3_probe,
    };
    use execute::perf07f_observation::Refusal;
    let limits = segment_limits(128);
    let part = build_segment_bytes(
        limits,
        |id| {
            let mut row = h_segment_document(id);
            row.insert(
                "p",
                FieldValues::Single(FieldValue::Text(format!("common term{id:04}"))),
            )
            .expect("unique proof extent");
            row
        },
        512,
    );
    let schema = h_schema();
    let registry = AnalyzerRegistry::builtin();
    let mut request = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 10);
    request.projection = Projection::Fields(vec!["rank".into()]);
    for history in ["B3 refused", "B cold", "B evicted", "B contended"] {
        let snapshot = snapshot_of_parts(vec![part.clone()], limits);
        let guard = snapshot.open_segment_reader(0).expect("owner");
        let reader = guard.reader();
        let fid = reader.schema().field_id("p").expect("field");
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        if history == "B3 refused" {
            consume_proof(reader, fid, COMMON);
            assert!(
                reader
                    .prepared_doc_freq_for_streaming(fid, COMMON)
                    .is_some()
            );
            set_b3_probe(B3Probe::BeforeHashAllocation, || {
                Ok(B3ProbeOutcome::RefuseAllocation)
            });
            let identity = reader.bind_key_identity(&NeverCancel);
            clear_b3_probe();
            assert!(identity.expect("real refusal").is_none());
            assert_eq!(reader.shared_state().key_fingerprints_state_code(), 3);
        } else {
            assert!(
                reader
                    .bind_key_identity(&NeverCancel)
                    .expect("binder")
                    .is_some()
            );
            if history != "B cold" {
                consume_proof(reader, fid, COMMON);
                assert!(
                    reader
                        .prepared_doc_freq_for_streaming(fid, COMMON)
                        .is_some()
                );
            }
            if history == "B evicted" {
                for id in 0..64 {
                    consume_proof(reader, fid, &format!("term{id:04}"));
                }
            }
        }
        let before = b3_build_attempts();
        let run = || {
            if history != "B3 refused" {
                assert!(
                    reader
                        .prepared_doc_freq_for_streaming(fid, COMMON)
                        .is_none(),
                    "{history}"
                );
            }
            perf07f_observation::reset();
            perf07h_observation::reset();
            let page = public(&searcher, &request);
            let counts = perf07f_observation::snapshot();
            let reason = if history == "B3 refused" {
                Refusal::KeyIdentity
            } else {
                Refusal::PostingsProof
            };
            assert!(
                counts.topk_refusals.contains(&reason),
                "{history}: {counts:?}"
            );
            assert_eq!(
                (counts.topk_admissions, counts.materialized_leaf_entries),
                (0, 1)
            );
            assert_eq!(perf07h_observation::block_decisions(), 0);
            assert_eq!(b3_build_attempts(), before);
            assert_eq!(page.total_hits, 512);
            assert_eq!(
                paid_ids(&page),
                [127, 256, 126, 257, 125, 258, 124, 259, 123, 260]
            );
            page
        };
        let page = if history == "B contended" {
            reader.with_postings_validation_lock(run)
        } else {
            run()
        };
        assert_eq!(page, materialized(&searcher, &request));
    }
}

pub(super) fn legacy_interleaved() {
    let (snapshot, schema) = super::super::c2_tests::perf07f_legacy_interleaved_snapshot();
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
    let guard = snapshot.open_segment_reader(0).expect("owner");
    let reader = guard.reader();
    assert!(
        reader
            .bind_key_identity(&NeverCancel)
            .expect("B3")
            .is_some()
    );
    let fid = reader.schema().field_id("grp").expect("grp");
    consume_proof(reader, fid, COMMON);
    assert!(
        reader
            .prepared_doc_freq_for_streaming(fid, COMMON)
            .is_none()
    );
    let request = UnifiedRequest {
        demand: QueryDemand::NoScores,
        sort: Sort::new(vec![SortField::new("doc_id", SortDirection::Asc)]),
        projection: Projection::Fields(vec!["doc_id".into()]),
        ..UnifiedRequest::new(
            Query::Term {
                field: "grp".into(),
                value: FieldValue::Keyword(COMMON.into()),
            },
            TopK { limit: 5 },
        )
    };
    perf07h_observation::reset();
    perf07f_observation::reset();
    let response = public(&searcher, &request);
    assert_eq!(response.total_hits, 24);
    assert_eq!(response.hits.len(), 5);
    for (i, hit) in response.hits.iter().enumerate() {
        assert_eq!(hit.key.as_str(), format!("doc{i:06}"));
        assert_eq!(hit.score, None);
    }
    assert_eq!(perf07h_observation::block_decisions(), 0);
    let counts = perf07f_observation::snapshot();
    assert!(
        counts
            .topk_refusals
            .contains(&perf07f_observation::Refusal::PostingsProof)
    );
    assert_eq!(counts.materialized_leaf_entries, 1);
    assert_eq!(response, materialized(&searcher, &request));
}

pub(super) fn demand_and_batch(snapshot: &ReaderSnapshot, schema: &Schema) {
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    let mut bad = positive_request("rank", SortDirection::Asc, QueryDemand::NoScores, 0);
    for reason in [
        "no-scores requires a positive result window",
        "no-scores requires an explicit sort for positive lexical queries",
    ] {
        perf07h_observation::reset();
        assert!(matches!(searcher.search(&bad,&Budgets::new(),&NeverCancel),
            Err(SearchError::Query(QueryError::InvalidQuery(InvalidQueryReason::InvalidDemandCombination { reason: actual }))) if actual == reason));
        assert_eq!(perf07h_observation::block_decisions(), 0);
        bad.top_k = TopK { limit: 10 };
        bad.sort = Sort::default();
    }

    let pages = run_bundle(snapshot, schema, &mut None);
    assert_eq!(pages[7].total_hits, 512);
    verify_lifecycle_siblings(snapshot, schema, &pages);
    super::super::tests::perf07h_typed_geo_controls();
}

pub(super) fn base_only_page(snapshot: &ReaderSnapshot, schema: &Schema, request: &UnifiedRequest) {
    let generous = pf_limits(u64::MAX, u64::MAX, u64::MAX, u64::MAX);
    with_prepared_strict(snapshot, schema, request, generous, |prepared| {
        let columns = ColumnAccess::open(prepared.readers[0]).expect("columns");
        let bound = columns
            .bind_keyword_sort_ordinal(prepared.ordinal_field)
            .expect("bind")
            .expect("base ordinal");
        assert!(
            bound.pruning_view().is_none(),
            "H bounds genuinely unavailable"
        );
    });
    let registry = AnalyzerRegistry::builtin();
    let searcher = UnifiedSearcher::new(snapshot, schema, &registry, SearchLimits::default());
    perf07h_observation::reset();
    perf07f_observation::reset();
    let page = public(&searcher, request);
    assert_page(
        &page,
        snapshot,
        snapshot.generation(),
        512,
        &[127, 256, 126, 257, 125, 258, 124, 259, 123, 260],
    );
    assert_eq!(perf07h_observation::block_decisions(), 0);
    assert_eq!(perf07h_observation::ordinary_preparations(), 512);
    assert_eq!(perf07f_observation::snapshot().topk_admissions, 1);
    assert_eq!(page, materialized(&searcher, request));
}
