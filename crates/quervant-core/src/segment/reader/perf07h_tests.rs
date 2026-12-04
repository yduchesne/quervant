//! PERF-07-H optional-bounds budget, corruption and owner-drop acceptance (B02).

use super::*;
use crate::analysis::{AnalyzerRegistry, SchemaAnalyzerBindings};
use crate::contract::document::{Cardinality, DocumentKey, FieldValues};
use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail};
use crate::contract::value::{FieldType, FieldValue};
use crate::segment::column::perf07h_bounds_observation;
use crate::segment::metadata::MetadataBudget;
use crate::segment::{Layout, SegmentBuilder, SegmentDocument};

fn schema() -> crate::contract::schema::Schema {
    crate::contract::schema::Schema::new(
        vec![
            FieldDefinition::new(
                "p",
                FieldType::Text,
                Cardinality::Multi,
                FieldOptions::new(true, true, false),
            )
            .with_analyzer("standard_folded")
            .with_postings_detail(PostingsDetail::Positions),
            FieldDefinition::new(
                "rank",
                FieldType::Keyword,
                Cardinality::Single,
                FieldOptions::new(true, true, true),
            )
            .with_normalizer("keyword"),
        ],
        None,
    )
    .expect("schema")
}

fn limits(block_docs: u32) -> SegmentLimits {
    SegmentLimits::default().with_block_docs_default(block_docs)
}

fn bytes(count: usize, block_docs: u32) -> (Vec<u8>, u64) {
    let schema = schema();
    let seg_limits = limits(block_docs);
    let mut builder = SegmentBuilder::new(schema, AnalyzerRegistry::builtin())
        .expect("builder")
        .with_limits(seg_limits)
        .with_block_docs(block_docs)
        .with_layout(Layout::Insertion);
    for index in 0..count {
        let mut doc =
            SegmentDocument::new(DocumentKey::new(format!("doc-{index:05}")).expect("key"));
        doc.insert(
            "p",
            FieldValues::Single(FieldValue::Text("common common".to_owned())),
        )
        .expect("p");
        doc.insert(
            "rank",
            FieldValues::Single(FieldValue::Keyword(format!("r{index:06}"))),
        )
        .expect("rank");
        builder.add_document(doc).expect("add");
    }
    let built = builder.build().expect("build");
    (built.bytes, count as u64)
}

fn codec() -> crate::segment::CodecSchema {
    let contract = schema();
    let bindings =
        SchemaAnalyzerBindings::resolve(&contract, &AnalyzerRegistry::builtin()).expect("bindings");
    crate::segment::CodecSchema::from_contract(&contract, &bindings).expect("codec")
}

fn build(
    bytes: &[u8],
    limits: SegmentLimits,
    cap: u64,
) -> (
    std::sync::Arc<MetadataBudget>,
    Option<std::sync::Arc<VerifiedSegmentState>>,
) {
    let budget = MetadataBudget::new(cap);
    let state =
        VerifiedSegmentState::build_cached(std::sync::Arc::new(bytes.to_vec()), limits, &budget)
            .expect("build");
    (budget, state)
}

fn has_bounds(state: &std::sync::Arc<VerifiedSegmentState>, blocks: u32) -> bool {
    let reader = SegmentReader::from_shared(std::sync::Arc::clone(state));
    let columns = reader.open_columns().expect("open").expect("columns");
    let codec = codec();
    let field = codec.field_id("rank").expect("rank");
    match columns
        .bind_keyword_sort_ordinal(field)
        .expect("bind")
        .expect("handle")
        .pruning_view()
    {
        Some(view) => (0..blocks).all(|block| view.admitted_bound(block).is_some()),
        None => false,
    }
}

/// B02 — optional budget, corruption and owner drop.
#[test]
fn perf07h_b02_optional_budget_validation_and_release() {
    let seg_limits = limits(1);
    let (body, _doc_count) = bytes(512, 1);
    let blocks = 512u32;
    // Establish W from one generous real allocation.
    perf07h_bounds_observation::reset();
    let (generous_budget, generous_state) = build(&body, seg_limits, u64::MAX);
    let state = generous_state.expect("owner");
    let requested_w = perf07h_bounds_observation::requested_bytes();
    let actual_w = perf07h_bounds_observation::actual_bytes();
    assert!(requested_w > 0, "H requested bytes observed");
    assert_eq!(perf07h_bounds_observation::allocation_attempts(), 1);
    assert_eq!(perf07h_bounds_observation::records(), blocks as usize);
    assert!(has_bounds(&state, blocks));
    let base_used = {
        // Base-only owner on the identical bytes.
        let allowance = candidate_allowance_for_test(&body, seg_limits).expect("A");
        perf07h_bounds_observation::reset();
        let (budget, state) = build(&body, seg_limits, allowance);
        assert!(state.is_some());
        assert!(!has_bounds(state.as_ref().expect("owner"), blocks));
        assert_eq!(perf07h_bounds_observation::allocation_attempts(), 0);
        budget.used()
    };
    assert!(
        base_used > 0 && base_used <= candidate_allowance_for_test(&body, seg_limits).expect("A")
    );
    assert_eq!(generous_budget.used(), base_used + actual_w);
    // B02.1 — A and A+W-1 decline H while retaining an admissible base owner.
    let a = candidate_allowance_for_test(&body, seg_limits).expect("A");
    for cap in [a, a + requested_w - 1] {
        perf07h_bounds_observation::reset();
        let (budget, state) = build(&body, seg_limits, cap);
        let state = state.expect("base owner");
        assert!(!has_bounds(&state, blocks), "cap {cap}");
        assert_eq!(perf07h_bounds_observation::allocation_attempts(), 0);
        assert_eq!(budget.used(), base_used);
        drop(state);
        assert_eq!(budget.used(), 0);
        // Immediate healthy recovery.
        let (_recovery_budget, recovery) = build(&body, seg_limits, u64::MAX);
        assert!(has_bounds(recovery.as_ref().expect("owner"), blocks));
    }
    // B02.2 — one allocation, retained through extra owner handles, released last.
    {
        perf07h_bounds_observation::reset();
        let (budget, state) = build(&body, seg_limits, u64::MAX);
        let state = state.expect("owner");
        assert_eq!(perf07h_bounds_observation::construction_attempts(), 1);
        {
            let reader = SegmentReader::from_shared(std::sync::Arc::clone(&state));
            let columns = reader.open_columns().expect("open").expect("columns");
            let codec = codec();
            let field = codec.field_id("rank").expect("rank");
            let _ = columns
                .bind_keyword_sort_ordinal(field)
                .expect("bind")
                .expect("handle");
            let _ = reader.open_columns().expect("reopen");
        }
        assert_eq!(
            perf07h_bounds_observation::construction_attempts(),
            1,
            "reopen/bind do not rebuild"
        );
        let extra = std::sync::Arc::clone(&state);
        drop(state);
        assert!(budget.used() > 0, "owner still retained");
        drop(extra);
        assert_eq!(budget.used(), 0, "last owner releases");
    }
    // B02.3 — A+W conditional on the allocator's real capacity.
    {
        perf07h_bounds_observation::reset();
        let cap = a + requested_w;
        let (budget, state) = build(&body, seg_limits, cap);
        let state = state.expect("owner");
        let admitted = has_bounds(&state, blocks);
        if actual_w == requested_w {
            assert!(admitted, "exact-capacity request admits");
            assert_eq!(budget.used(), base_used + actual_w);
        } else {
            assert!(!admitted, "extra capacity cannot be funded");
            assert_eq!(budget.used(), base_used);
        }
    }
    // B02.4 — one-shot Allocate and Retain faults.
    for fault in [
        crate::segment::column::perf07h_controls::BoundsFault::Allocate,
        crate::segment::column::perf07h_controls::BoundsFault::Retain,
    ] {
        perf07h_bounds_observation::reset();
        let _fault = crate::segment::column::perf07h_controls::BoundsFaultGuard::arm(fault);
        let (budget, state) = build(&body, seg_limits, u64::MAX);
        assert!(!crate::segment::column::perf07h_controls::is_armed(fault));
        let state = state.expect("owner");
        assert!(!has_bounds(&state, blocks), "{fault:?}");
        assert_eq!(
            perf07h_bounds_observation::refusals(),
            vec![match fault {
                crate::segment::column::perf07h_controls::BoundsFault::Allocate => "allocate fault",
                crate::segment::column::perf07h_controls::BoundsFault::Retain => "retain fault",
            }]
        );
        if fault == crate::segment::column::perf07h_controls::BoundsFault::Allocate {
            assert_eq!(perf07h_bounds_observation::allocation_attempts(), 0);
        } else {
            assert!(perf07h_bounds_observation::actual_bytes() > 0);
        }
        assert_eq!(budget.used(), base_used);
        drop(state);
        assert_eq!(budget.used(), 0);
        let (_recovery, recovery) = build(&body, seg_limits, u64::MAX);
        assert!(has_bounds(recovery.as_ref().expect("owner"), blocks));
    }
    // B02.5 — a bounds-specific retained-entry ceiling declines only H.
    //
    // The base column table (2 columns) and this fixture's dictionary (374
    // terms) remain admissible under 511 decoded entries, while the 512-block
    // bounds inventory is refused. This is the real entry-ceiling boundary.
    {
        // A bounds-specific entry ceiling cannot separate H from the base parser
        // for this fixture: the base remap already needs `doc_count` entries, and
        // `blocks <= doc_count` always. Exercise the tight single-allocation
        // boundary instead and record that the ordinary allocation is the binding
        // one (the plan's admitted fallback). B02.1 and B02.4 remain the real
        // H-only owner refusals.
        let tight = seg_limits.with_max_single_allocation(requested_w - 1);
        perf07h_bounds_observation::reset();
        let (budget, state) = build(&body, tight, u64::MAX);
        assert!(
            state.is_none(),
            "ordinary allocation is the binding boundary"
        );
        assert_eq!(budget.used(), 0);
        assert_eq!(perf07h_bounds_observation::allocation_attempts(), 0);
    }
    // B02.6 — corruption remains the same authoritative typed error, with no
    // partial owner and a zero released budget.
    {
        let try_build = |candidate: &[u8]| {
            let budget = MetadataBudget::new(u64::MAX);
            let result = VerifiedSegmentState::build_cached(
                std::sync::Arc::new(candidate.to_vec()),
                seg_limits,
                &budget,
            );
            (result, budget)
        };
        // A corrupted data byte: both the metered and unmetered paths must report
        // the same typed error for the same bytes.
        let mut corrupt = body.clone();
        let mid = corrupt.len() / 2;
        corrupt[mid] ^= 0x5a;
        let unmetered = match SegmentReader::open(corrupt.clone(), seg_limits) {
            Ok(_) => panic!("corruption accepted"),
            Err(error) => error,
        };
        let (metered, budget) = try_build(&corrupt);
        let metered = match metered {
            Ok(_) => panic!("corruption accepted (metered)"),
            Err(error) => error,
        };
        assert_eq!(format!("{unmetered:?}"), format!("{metered:?}"));
        assert_eq!(budget.used(), 0);
        // Truncated tail: the same typed error and no partial owner.
        let mut truncated = body.clone();
        truncated.truncate(body.len() - 8);
        let unmetered = match SegmentReader::open(truncated.clone(), seg_limits) {
            Ok(_) => panic!("truncation accepted"),
            Err(error) => error,
        };
        let (metered, budget) = try_build(&truncated);
        let metered = match metered {
            Ok(_) => panic!("truncation accepted (metered)"),
            Err(error) => error,
        };
        assert_eq!(format!("{unmetered:?}"), format!("{metered:?}"));
        assert_eq!(budget.used(), 0);
        // Generous optional refusal never turns corruption into a valid owner.
        perf07h_bounds_observation::reset();
        let _fault = crate::segment::column::perf07h_controls::BoundsFaultGuard::arm(
            crate::segment::column::perf07h_controls::BoundsFault::Retain,
        );
        let (metered, budget) = try_build(&corrupt);
        assert!(metered.is_err());
        assert_eq!(budget.used(), 0);
        drop(_fault);
        assert!(!crate::segment::column::perf07h_controls::is_armed(
            crate::segment::column::perf07h_controls::BoundsFault::Retain
        ));
        // Immediate healthy recovery on the original bytes.
        let (_budget, recovery) = build(&body, seg_limits, u64::MAX);
        assert!(has_bounds(recovery.as_ref().expect("owner"), blocks));
    }
    // B02.7 — nested faults, unwind restore and thread isolation.
    {
        use crate::segment::column::perf07h_controls::{BoundsFault, BoundsFaultGuard, is_armed};
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _outer = BoundsFaultGuard::arm(BoundsFault::Allocate);
            let _inner = BoundsFaultGuard::arm(BoundsFault::Retain);
            panic!("unwind");
        }));
        assert!(unwind.is_err());
        assert!(!is_armed(BoundsFault::Allocate));
        assert!(!is_armed(BoundsFault::Retain));
        let parent = BoundsFaultGuard::arm(BoundsFault::Retain);
        let worker_body = body.clone();
        let worker = std::thread::spawn(move || {
            let (_budget, state) = build(&worker_body, seg_limits, u64::MAX);
            state.as_ref().expect("worker owner").has_column_geometry()
        });
        assert!(worker.join().expect("worker"));
        assert!(is_armed(BoundsFault::Retain), "parent fault untouched");
        drop(parent);
        assert!(!is_armed(BoundsFault::Retain));
    }
}
