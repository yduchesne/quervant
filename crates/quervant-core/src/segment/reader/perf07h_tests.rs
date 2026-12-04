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
    drop(state);
    assert_eq!(generous_budget.used(), 0);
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
        let measured_w = perf07h_bounds_observation::actual_bytes();
        assert!(measured_w >= requested_w);
        if measured_w == requested_w {
            assert!(admitted, "exact-capacity request admits");
            assert_eq!(budget.used(), base_used + measured_w);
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
        let guard = crate::segment::column::perf07h_controls::BoundsFaultGuard::arm(fault);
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
        drop(guard);
        let recovered =
            VerifiedSegmentState::build_cached(Arc::new(body.clone()), seg_limits, &budget)
                .expect("healthy recovery")
                .expect("owner");
        assert!(has_bounds(&recovered, blocks));
        drop(recovered);
        assert_eq!(budget.used(), 0);
    }
    // On this owner the whole-segment limit binds before H allocation.
    // Keep that refusal, then isolate the optional limits inside the real parser.
    let tight = seg_limits.with_max_single_allocation(requested_w - 1);
    perf07h_bounds_observation::reset();
    let (budget, state) = build(&body, tight, u64::MAX);
    assert!(state.is_none());
    assert_eq!(budget.used(), 0);
    assert_eq!(perf07h_bounds_observation::allocation_attempts(), 0);
    let recovered = VerifiedSegmentState::build_cached(Arc::new(body.clone()), seg_limits, &budget)
        .expect("healthy recovery")
        .expect("owner");
    assert!(has_bounds(&recovered, blocks));
    drop(recovered);
    assert_eq!(budget.used(), 0);
    crate::segment::column::perf07h_tests::assert_bounds_preflight();
    assert_corrupt_owners(&body, seg_limits, blocks);
    // B02.7 — nested faults, unwind restore and thread isolation.
    {
        use crate::segment::column::perf07h_controls::{BoundsFault, BoundsFaultGuard, is_armed};
        {
            let _outer = BoundsFaultGuard::arm(BoundsFault::Allocate);
            let unwind = std::panic::catch_unwind(|| {
                let _inner = BoundsFaultGuard::arm(BoundsFault::Retain);
                assert!(is_armed(BoundsFault::Retain));
                panic!("unwind");
            });
            assert!(unwind.is_err());
            assert!(is_armed(BoundsFault::Allocate));
            assert!(!is_armed(BoundsFault::Retain));
        }
        assert!(!is_armed(BoundsFault::Allocate));
        assert!(!is_armed(BoundsFault::Retain));
        let parent = BoundsFaultGuard::arm(BoundsFault::Retain);
        let worker_body = body.clone();
        let worker = std::thread::spawn(move || {
            let (budget, state) = build(&worker_body, seg_limits, u64::MAX);
            let state = state.expect("worker owner");
            assert!(has_bounds(&state, blocks));
            drop(state);
            assert_eq!(budget.used(), 0);
        });
        worker.join().expect("worker");
        assert!(is_armed(BoundsFault::Retain), "parent fault untouched");
        drop(parent);
        assert!(!is_armed(BoundsFault::Retain));
    }
}

fn assert_corrupt_owners(original: &[u8], limits: SegmentLimits, blocks: u32) {
    use super::column_geometry_tests::rebuild_section;
    use crate::segment::column::perf07h_controls::{BoundsFault, BoundsFaultGuard, is_armed};

    let view = parse_container(original, &limits).expect("original container");
    let columns = view.body(SectionKind::Columns).expect("columns");
    let mut cases: Vec<_> =
        crate::segment::column::perf07h_tests::corrupt_bound_sections(&codec(), columns)
            .into_iter()
            .map(|(body, error)| {
                (
                    rebuild_section(original, SectionKind::Columns, |section| *section = body),
                    error,
                )
            })
            .collect();
    cases.push((
        rebuild_section(original, SectionKind::Stored, |stored| {
            stored[..2].fill(0xff)
        }),
        SegmentError::Corrupt {
            context: "stored version",
            detail: "unsupported 65535".to_owned(),
        },
    ));
    assert_eq!(cases.len(), 6);
    for (candidate, expected) in cases {
        // Framing and digests are healthy. Only the named inner validation fails.
        parse_container(&candidate, &limits).expect("rebuilt valid frame");
        let ordinary = SegmentReader::open(candidate.clone(), limits)
            .err()
            .expect("uncached error");
        assert_exact_error(&ordinary, &expected);
        for refuse in [false, true] {
            perf07h_bounds_observation::reset();
            let fault = refuse.then(|| BoundsFaultGuard::arm(BoundsFault::Retain));
            let budget = MetadataBudget::new(u64::MAX);
            let error =
                VerifiedSegmentState::build_cached(Arc::new(candidate.clone()), limits, &budget)
                    .err()
                    .expect("invalid owner must fail authoritatively");
            assert_exact_error(&error, &expected);
            assert_eq!(perf07h_bounds_observation::allocation_attempts(), 1);
            assert!(perf07h_bounds_observation::actual_bytes() > 0);
            if refuse {
                assert!(
                    !is_armed(BoundsFault::Retain),
                    "fault consumed while guard is alive"
                );
                assert_eq!(perf07h_bounds_observation::refusals(), ["retain fault"]);
                assert_eq!(perf07h_bounds_observation::records(), 0);
            } else {
                assert!(perf07h_bounds_observation::refusals().is_empty());
            }
            assert_eq!(budget.used(), 0);
            drop(fault);
            let recovery =
                VerifiedSegmentState::build_cached(Arc::new(original.to_vec()), limits, &budget)
                    .expect("valid bytes after refusal")
                    .expect("cached owner");
            assert!(has_bounds(&recovery, blocks));
            drop(recovery);
            assert_eq!(budget.used(), 0);
        }
    }

    // Keep the existing outer-frame failure pair in addition to inner corruption.
    let mut digest = original.to_vec();
    let at = digest.len() / 2;
    digest[at] ^= 0x5a;
    let truncated = original[..original.len() - 8].to_vec();
    for damaged in [digest, truncated] {
        let ordinary = SegmentReader::open(damaged.clone(), limits)
            .err()
            .expect("outer frame rejected");
        let budget = MetadataBudget::new(u64::MAX);
        let error = VerifiedSegmentState::build_cached(Arc::new(damaged), limits, &budget)
            .err()
            .expect("invalid outer frame");
        assert_eq!(format!("{error:?}"), format!("{ordinary:?}"));
        assert_eq!(budget.used(), 0);
    }
}

fn assert_exact_error(actual: &SegmentError, expected: &SegmentError) {
    match (actual, expected) {
        (
            SegmentError::InvalidColumnGeometry { detail: a },
            SegmentError::InvalidColumnGeometry { detail: b },
        ) => assert_eq!(a, b),
        (SegmentError::InvalidUtf8 { context: a }, SegmentError::InvalidUtf8 { context: b }) => {
            assert_eq!(a, b)
        }
        (
            SegmentError::Corrupt {
                context: a,
                detail: x,
            },
            SegmentError::Corrupt {
                context: b,
                detail: y,
            },
        ) => assert_eq!((a, x), (b, y)),
        _ => panic!("wrong typed error: actual={actual:?} expected={expected:?}"),
    }
}
