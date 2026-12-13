//! D05-D reader-report codec, transition table and guarded-producer witnesses.
//!
//! These cases use the independent in-memory control model and the real driver.
//! Literal tag-1..3 vectors remain untouched; tag 4 is constructed independently
//! from its canonical tail and the frozen pre-D05 decoder is retained as a
//! fail-closed mixed-version oracle.

use super::*;

const TAG_EMPTY: u8 = 4;

// Complete pre-D05 format-1 frames for one explicit legacy report entry. These
// were produced by the pre-D05 encoder, not by `codec::encode_live` at test
// runtime, so they freeze the old 40-byte suffix and canonical checksum.
const LEGACY_BOOTSTRAP: &str = "5143544c000105000000007b2121212121212121212121212121212101020304050607080000000000000001000000000000000100000000000000650000000000000001030001000001000000000000000100000000000000000000000401000000000000000000000000000000000000000000000000000000000000000000000000000000002a16830c115f530c2f1487d94ae92742d04e4915f8387d5a982d0cf23cf1daa7";
const LEGACY_RELEASED: &str = "5143544c000105000000007b2121212121212121212121212121212101020304050607080000000000000001000000000000000100000000000000650000000000000001030001000001000000000000000100000000000000000000000403000000000000000000000000000000000000000000000000000000000000000000000000000000009d24262332e7ccd0639799a1849be079aafefbd053b3d1b6b53aaa45d0b05e41";

/// Frozen pre-D05 decoder: tags 1..3 only, always a 40-byte suffix.
///
/// This deliberately reimplements only the old framing and accepted report
/// tags. It is independent of the current codec and therefore proves the
/// retained legacy bytes rather than comparing them with a fresh round trip.
fn legacy_decode(bytes: &[u8]) -> Result<Vec<(u64, u32, u64, u8)>, ()> {
    if bytes.len() < 44 {
        return Err(());
    }
    let body = &bytes[12..bytes.len() - 32];
    let mut position = 0usize;
    let mut take = |count: usize| -> Result<&[u8], ()> {
        let end = position.checked_add(count).ok_or(())?;
        if end > body.len() {
            return Err(());
        }
        let slice = &body[position..end];
        position = end;
        Ok(slice)
    };
    take(16)?;
    take(8)?;
    take(8)?;
    take(8)?;
    take(8)?;
    take(8)?;
    take(1)?;
    take(2)?;
    take(2)?;
    let count = take(1)?[0];
    let mut out = Vec::new();
    for _ in 0..count {
        let index = u64::from_be_bytes(take(8)?.try_into().map_err(|_| ())?);
        let shard = u32::from_be_bytes(take(4)?.try_into().map_err(|_| ())?);
        let rev = u64::from_be_bytes(take(8)?.try_into().map_err(|_| ())?);
        let phase = take(1)?[0];
        take(8)?;
        take(32)?;
        if !(1..=3).contains(&phase) {
            return Err(());
        }
        out.push((index, shard, rev, phase));
    }
    if position != body.len() {
        return Err(());
    }
    Ok(out)
}

/// The canonical live tail for one report entry.
fn entry(
    index: u64,
    shard: u32,
    rev: u64,
    phase: u8,
    generation: u64,
    digest: [u8; 32],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&shard.to_be_bytes());
    out.extend_from_slice(&rev.to_be_bytes());
    out.push(phase);
    if phase != TAG_EMPTY {
        out.extend_from_slice(&generation.to_be_bytes());
        out.extend_from_slice(&digest);
    }
    out
}

fn live_prefix(node: u64, inc: u64, lease: u64, seq: u64, roles: u8, count: u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&node.to_be_bytes());
    out.extend_from_slice(&inc.to_be_bytes());
    out.extend_from_slice(&lease.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.push(roles);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.push(count);
    out
}

fn stored(index: u64, shard: u32, rev: u64, report: ReaderReport) -> StoredReport {
    StoredReport {
        index_id: IndexId::new(index).unwrap(),
        shard,
        assignment_rev: AssignmentRevision::new(rev).unwrap(),
        report,
    }
}

#[test]
fn tag4_exact_frame_and_mixed_entries() {
    let tail = live_prefix(1, 1, 0x65, 1, RoleMask::BOTH.get(), 1);
    let mut tail = tail;
    tail.extend_from_slice(&entry(1, 0, 4, TAG_EMPTY, 0, [0; 32]));
    let frame = qctl(5, NATIVE, &tail);
    // 12 header + 24 common + 38 live prefix + 21 entry + 32 checksum.
    assert_eq!(frame.len(), 127);
    let decoded = codec::decode_live(&frame, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(
        decoded.reports,
        vec![stored(1, 0, 4, ReaderReport::ReportedEmpty)]
    );
    assert_eq!(codec::encode_live(&CID_BYTES, NATIVE, &decoded), frame);

    // Adjacent Ready, Empty, Released in sorted (index, shard) order.
    let reports = vec![
        stored(
            1,
            0,
            4,
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        ),
        stored(1, 1, 4, ReaderReport::ReportedEmpty),
        stored(2, 0, 4, ReaderReport::Released),
    ];
    let live = LiveRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        lease_id: 101,
        report_seq: 3,
        advert: advert(RoleMask::BOTH),
        reports: reports.clone(),
    };
    let bytes = codec::encode_live(&CID_BYTES, NATIVE, &live);
    assert_eq!(
        codec::decode_live(&bytes, &CID_BYTES, NATIVE).unwrap(),
        live
    );

    // Reverse order and a duplicate (index, shard) fail closed.
    let mut reverse = live.clone();
    reverse.reports.reverse();
    let bytes = codec::encode_live(&CID_BYTES, NATIVE, &reverse);
    assert_eq!(
        codec::decode_live(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut duplicate = live;
    duplicate.reports[1].shard = 0;
    duplicate.reports[1].assignment_rev = AssignmentRevision::new(5).unwrap();
    let bytes = codec::encode_live(&CID_BYTES, NATIVE, &duplicate);
    assert_eq!(
        codec::decode_live(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[test]
fn report_count_zero_one_thirty_two_and_one_over() {
    let make = |count: u64, report: ReaderReport| {
        let reports = (0..count)
            .map(|offset| stored(offset + 1, 0, 4, report))
            .collect::<Vec<_>>();
        LiveRecord {
            node_id: NodeId::new(1).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            lease_id: 101,
            report_seq: count,
            advert: advert(RoleMask::BOTH),
            reports,
        }
    };
    for count in [0u64, 1, 32] {
        for report in [ReaderReport::ReportedEmpty, ReaderReport::Bootstrapping] {
            let live = make(count, report);
            let bytes = codec::encode_live(&CID_BYTES, NATIVE, &live);
            assert_eq!(
                codec::decode_live(&bytes, &CID_BYTES, NATIVE).unwrap(),
                live
            );
        }
    }
    // The canonical 32-entry Empty image is 44 overhead + 24 common + 38 live
    // prefix + 32 * 21 entry bytes.
    let full = make(32, ReaderReport::ReportedEmpty);
    assert_eq!(
        codec::encode_live(&CID_BYTES, NATIVE, &full).len(),
        44 + 24 + 38 + 32 * 21
    );
    // A 33rd entry is not constructible above MAX_FRAME_BYTES, but the count
    // bound rejects it before any partial observation. The peak frame remains
    // far below the 32,768-byte envelope bound.
    let over = make(33, ReaderReport::ReportedEmpty);
    let bytes = codec::encode_live(&CID_BYTES, NATIVE, &over);
    assert!(bytes.len() <= MAX_FRAME_BYTES);
    assert_eq!(
        codec::decode_live(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[test]
fn tag4_malformed_and_compatibility() {
    let mut tail = live_prefix(1, 1, 0x65, 1, RoleMask::BOTH.get(), 1);
    tail.extend_from_slice(&entry(1, 0, 4, TAG_EMPTY, 0, [0; 32]));
    let frame = qctl(5, NATIVE, &tail);

    // Every truncation fails closed without a partial observation.
    for cut in 0..frame.len() {
        assert!(
            codec::decode_live(&frame[..cut], &CID_BYTES, NATIVE).is_err(),
            "cut={cut}"
        );
    }
    // A legacy 40-byte suffix after tag 4 has no canonical form.
    let mut suffixed = tail.clone();
    suffixed.extend_from_slice(&[0u8; 40]);
    assert_eq!(
        codec::decode_live(&qctl(5, NATIVE, &suffixed), &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Nonzero legacy bytes after tag 4 are equally noncanonical.
    let mut nonzero = tail.clone();
    nonzero.extend_from_slice(&[0x55; 40]);
    assert_eq!(
        codec::decode_live(&qctl(5, NATIVE, &nonzero), &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Corrupt checksum.
    let mut bad = frame.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xff;
    assert_eq!(
        codec::decode_live(&bad, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Declared body length mismatch.
    let mut bad_len = frame.clone();
    bad_len[8..12].copy_from_slice(&99u32.to_be_bytes());
    assert_eq!(
        codec::decode_live(&bad_len, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Unknown phase tag with a recomputed checksum (no payload).
    let mut unknown_tail = live_prefix(1, 1, 0x65, 1, RoleMask::BOTH.get(), 1);
    unknown_tail.extend_from_slice(&entry(1, 0, 4, 5, 0, [0; 32])[..21]);
    assert_eq!(
        codec::decode_live(&qctl(5, NATIVE, &unknown_tail), &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // A valid envelope with an unknown format is UnsupportedFormat.
    let mut future = frame.clone();
    future[4..6].copy_from_slice(&2u16.to_be_bytes());
    let future = resign(&future);
    assert_eq!(
        codec::decode_live(&future, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::UnsupportedFormat
    );
    // Existing literals remain byte-for-byte.
    assert_eq!(hexstring(&hex(LIVE1)), LIVE1);
    assert_eq!(hexstring(&hex(LIVE_READY)), LIVE_READY);

    assert_eq!(
        legacy_decode(&hex(LIVE1)).unwrap(),
        Vec::new(),
        "empty legacy frame"
    );
    assert_eq!(legacy_decode(&hex(LIVE_READY)).unwrap(), vec![(1, 0, 4, 2)]);
    assert_eq!(
        legacy_decode(&frame).unwrap_err(),
        (),
        "a pre-D05 decoder must refuse tag 4"
    );
}

#[test]
fn legacy_bootstrapping_and_released_frames_stay_frozen() {
    let legacy = |report, literal: &str| {
        let live = LiveRecord {
            node_id: NodeId::new(1).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            lease_id: 101,
            report_seq: 1,
            advert: advert(RoleMask::BOTH),
            reports: vec![stored(1, 0, 4, report)],
        };
        assert_eq!(
            hexstring(&codec::encode_live(&CID_BYTES, NATIVE, &live)),
            literal
        );
        assert_eq!(
            codec::decode_live(&hex(literal), &CID_BYTES, NATIVE).unwrap(),
            live
        );
        live
    };
    let bootstrap = legacy(ReaderReport::Bootstrapping, LEGACY_BOOTSTRAP);
    let released = legacy(ReaderReport::Released, LEGACY_RELEASED);
    assert_eq!(bootstrap.reports[0].report, ReaderReport::Bootstrapping);
    assert_eq!(released.reports[0].report, ReaderReport::Released);
    assert_eq!(
        legacy_decode(&hex(LEGACY_BOOTSTRAP)).unwrap(),
        vec![(1, 0, 4, 1)],
        "the frozen pre-D05 decoder accepts the fixed Bootstrapping frame"
    );
    assert_eq!(
        legacy_decode(&hex(LEGACY_RELEASED)).unwrap(),
        vec![(1, 0, 4, 3)],
        "the frozen pre-D05 decoder accepts the fixed Released frame"
    );

    for literal in [LEGACY_BOOTSTRAP, LEGACY_RELEASED] {
        // A changed legacy suffix with a valid recomputed checksum is still a
        // noncanonical report and must be refused.
        let mut changed_suffix = hex(literal);
        let checksum_at = changed_suffix.len() - 32;
        changed_suffix[checksum_at - 1] ^= 0x01;
        let changed_suffix = resign(&changed_suffix);
        assert_eq!(
            codec::decode_live(&changed_suffix, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        // A corrupted checksum also fails before any report is observed.
        let mut bad_checksum = hex(literal);
        let last = bad_checksum.len() - 1;
        bad_checksum[last] ^= 0xff;
        assert_eq!(
            codec::decode_live(&bad_checksum, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
    }
}

#[test]
fn report_transition_table() {
    use ReportAction::{Append, Replace, Unchanged};
    let ready = |generation, digest| ReaderReport::ReportedReady {
        generation,
        manifest_digest: [digest; 32],
    };
    let empty = ReaderReport::ReportedEmpty;
    // (current, mode, requested, expected).
    let allowed = [
        (
            None,
            ReaderMode::Assign,
            ReaderReport::Bootstrapping,
            Append(ReaderReport::Bootstrapping),
        ),
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Assign,
            ReaderReport::Bootstrapping,
            Unchanged,
        ),
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Assign,
            empty,
            Replace(empty),
        ),
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Assign,
            ready(7, 0x71),
            Replace(ready(7, 0x71)),
        ),
        (Some(empty), ReaderMode::Assign, empty, Unchanged),
        (
            Some(empty),
            ReaderMode::Assign,
            ready(7, 0x71),
            Replace(ready(7, 0x71)),
        ),
        (
            Some(ready(7, 0x71)),
            ReaderMode::Assign,
            ready(7, 0x71),
            Unchanged,
        ),
        (
            Some(ready(7, 0x71)),
            ReaderMode::Assign,
            ready(8, 0x72),
            Replace(ready(8, 0x72)),
        ),
        (
            None,
            ReaderMode::Drain,
            ReaderReport::Released,
            Append(ReaderReport::Released),
        ),
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Drain,
            ReaderReport::Released,
            Replace(ReaderReport::Released),
        ),
        (
            Some(empty),
            ReaderMode::Drain,
            ReaderReport::Released,
            Replace(ReaderReport::Released),
        ),
        (
            Some(ready(7, 0x71)),
            ReaderMode::Drain,
            ReaderReport::Released,
            Replace(ReaderReport::Released),
        ),
        (
            Some(ReaderReport::Released),
            ReaderMode::Drain,
            ReaderReport::Released,
            Unchanged,
        ),
    ];
    for (current, mode, requested, expected) in allowed {
        assert_eq!(report_action(current, mode, requested).unwrap(), expected);
    }
    let refused = [
        (None, ReaderMode::Assign, empty),
        (None, ReaderMode::Assign, ready(7, 0x71)),
        (None, ReaderMode::Assign, ReaderReport::Released),
        (
            Some(ReaderReport::Bootstrapping),
            ReaderMode::Assign,
            ReaderReport::Released,
        ),
        (Some(empty), ReaderMode::Assign, ReaderReport::Bootstrapping),
        (Some(empty), ReaderMode::Assign, ReaderReport::Released),
        (Some(ready(7, 0x71)), ReaderMode::Assign, empty),
        (
            Some(ready(7, 0x71)),
            ReaderMode::Assign,
            ReaderReport::Bootstrapping,
        ),
        (Some(ready(7, 0x71)), ReaderMode::Assign, ready(7, 0x72)),
        (Some(ready(7, 0x71)), ReaderMode::Assign, ready(6, 0x71)),
        (Some(ready(7, 0x71)), ReaderMode::Assign, ready(8, 0)),
        (
            Some(ReaderReport::Released),
            ReaderMode::Assign,
            ReaderReport::Released,
        ),
        (None, ReaderMode::Drain, empty),
        (None, ReaderMode::Drain, ready(7, 0x71)),
        (None, ReaderMode::Drain, ReaderReport::Bootstrapping),
        (Some(ReaderReport::Bootstrapping), ReaderMode::Drain, empty),
        (Some(empty), ReaderMode::Drain, ready(7, 0x71)),
        (Some(ready(7, 0x71)), ReaderMode::Drain, empty),
        (Some(ReaderReport::Released), ReaderMode::Drain, empty),
    ];
    for (current, mode, requested) in refused {
        assert_eq!(
            report_action(current, mode, requested).unwrap_err(),
            ControlError::InvalidTransition,
            "current={current:?} mode={mode:?} requested={requested:?}"
        );
    }
}

async fn placed_node() -> (Arc<Mutex<Model>>, FakeConnector, NodeDriver<FakeConnector>) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..5 {
        let _ = coord.tick().await.unwrap();
    }
    (model, connector, node)
}

fn live_image(model: &Arc<Mutex<Model>>) -> (Vec<u8>, i64, u64) {
    let model = model.lock().unwrap();
    let pair = model.current(&live_key(NodeId::new(1).unwrap())).unwrap();
    let decoded = codec::decode_live(&pair.value, &CID_BYTES, NATIVE).unwrap();
    (pair.value.clone(), pair.mod_revision, decoded.report_seq)
}

/// Rewrite the current state record, bumping both the version and `state_rev`.
fn rewrite_state(model: &Arc<Mutex<Model>>, edit: impl FnOnce(&mut StateRecord)) {
    let mut model = model.lock().unwrap();
    let pair = model.current(&state_key()).unwrap();
    let mut state = codec::decode_state(&pair.value, &CID_BYTES, NATIVE).unwrap();
    edit(&mut state);
    state.state_rev += 1;
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &state);
    let at = model.revision + 1;
    model.put_at(at, state_key(), bytes, 0);
}

#[tokio::test]
async fn guarded_producer_first_empty_ready_and_replay() {
    let (model, _connector, mut node) = placed_node().await;
    let view = read_view(&_connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let (rev, inc) = (assignment.assignment_revision(), assignment.incarnation());

    // An unguarded D03 fixture remains a positive control for its API.
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let (image, _, seq) = live_image(&model);
    assert_eq!(seq, 1);
    assert!(matches!(
        codec::decode_live(&image, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::Bootstrapping
    ));

    // A1: Bootstrapping -> Empty, replay, and Ready.
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::ReportedEmpty).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let (empty_image, _, seq) = live_image(&model);
    assert_eq!(seq, 2);
    let decoded = codec::decode_live(&empty_image, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.reports[0].report, ReaderReport::ReportedEmpty);
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::ReportedEmpty).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged,
        "an unchanged Empty replay writes nothing"
    );
    assert_eq!(live_image(&model), (empty_image, live_image(&model).1, 2));

    let ready = |generation, digest| ReaderReport::ReportedReady {
        generation,
        manifest_digest: [digest; 32],
    };
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let (ready_image, _, seq) = live_image(&model);
    assert_eq!(seq, 3);
    assert!(matches!(
        codec::decode_live(&ready_image, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::ReportedReady { generation: 7, .. }
    ));
    // Equal-generation divergence, lower generation, Ready -> Empty and a
    // regression to Bootstrapping are refused without changing the live image.
    for invalid in [
        ready(7, 0x72),
        ready(6, 0x71),
        ReaderReport::ReportedEmpty,
        ReaderReport::Bootstrapping,
        ReaderReport::Released,
    ] {
        assert_eq!(
            node.report(ReportRequest::new(id1(), 0, rev, inc, invalid).unwrap())
                .await
                .unwrap_err(),
            ControlError::InvalidTransition,
            "invalid {invalid:?}"
        );
        assert_eq!(
            live_image(&model),
            (ready_image.clone(), live_image(&model).1, 3)
        );
    }
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(8, 0x72)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let (higher, _, seq) = live_image(&model);
    assert_eq!(seq, 4);

    // A higher committed generation is the only admitted Assign advance.
    assert!(matches!(
        codec::decode_live(&higher, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::ReportedReady { generation: 8, .. }
    ));
    drop(node);
}

#[tokio::test]
async fn drain_empty_to_released_and_stale_guarded_identity() {
    let (model, connector, mut node) = placed_node().await;
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let (rev, inc) = (assignment.assignment_revision(), assignment.incarnation());
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::ReportedEmpty).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    // Empty/ready claims are refused under Drain.
    rewrite_state(&model, |state| {
        state.managed[0].shards[0].readers[0].mode = ReaderMode::Drain;
    });
    for invalid in [
        ReaderReport::ReportedEmpty,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    ] {
        assert_eq!(
            node.report(ReportRequest::new(id1(), 0, rev, inc, invalid).unwrap())
                .await
                .unwrap_err(),
            ControlError::InvalidTransition
        );
    }
    let (before, _, seq) = live_image(&model);
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let (released, _, next) = live_image(&model);
    assert_eq!(next, seq + 1);
    assert_eq!(
        codec::decode_live(&released, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::Released
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(live_image(&model), (released, live_image(&model).1, next));
    assert_ne!(before, live_image(&model).0);
}

#[tokio::test]
async fn guarded_agent_refuses_direct_reports_before_any_mutation() {
    // Register the guarded agent itself: the refusal must be observed at the
    // active reporting boundary, not on a Busy registration with no session.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut guarded = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        guarded.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));
    for _ in 0..5 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let (rev, inc) = (assignment.assignment_revision(), assignment.incarnation());

    // No `ReaderLifecycle` is constructed. The guarded agent holds a live lease
    // and the exact desired Reader assignment, so a broken direct-call guard
    // can reach the report transaction and write.
    let snapshot = || {
        let (image, mod_revision, seq) = live_image(&model);
        let live = codec::decode_live(&image, &CID_BYTES, NATIVE).unwrap();
        (image, mod_revision, seq, live)
    };
    let before = snapshot();
    for report in [
        ReaderReport::Bootstrapping,
        ReaderReport::ReportedEmpty,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
        ReaderReport::Released,
    ] {
        let (image, mod_revision, seq, live) = snapshot();
        let request = ReportRequest::new(id1(), 0, rev, inc, report).unwrap();
        assert_eq!(
            guarded.report(request).await.unwrap_err(),
            ControlError::InvalidTransition,
            "direct {report:?} must be refused"
        );
        assert_eq!(snapshot(), (image, mod_revision, seq, live));
    }
    assert_eq!(snapshot(), before, "no direct report changed live state");
    assert!(
        matches!(
            guarded.tick().await.unwrap(),
            NodeTick::Renewed { .. } | NodeTick::Registered { .. }
        ),
        "the held session remains usable only after the unchanged-state checks"
    );
    assert_eq!(snapshot(), before);
}

#[tokio::test]
async fn guarded_agent_first_report_preserves_bootstrapping_opener() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut guarded = NodeDriver::new_guarded(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
        Incarnation::new(1).unwrap(),
    );
    assert!(matches!(
        guarded.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 1
    ));
    for _ in 0..5 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let (rev, inc) = (assignment.assignment_revision(), assignment.incarnation());

    // A first Released observation is not bootstrappable and writes nothing.
    let released = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap();
    assert_eq!(
        guarded.report_guarded(released).await.unwrap_err(),
        ControlError::InvalidTransition
    );
    let (fresh, _, fresh_seq) = live_image(&model);
    assert_eq!(fresh_seq, 0);
    assert!(
        codec::decode_live(&fresh, &CID_BYTES, NATIVE)
            .unwrap()
            .reports
            .is_empty()
    );

    // A first Empty observation writes only the Bootstrapping opener.
    let request = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::ReportedEmpty).unwrap();
    assert_eq!(
        guarded.report_guarded(request).await.unwrap(),
        GuardedReportOutcome::Bootstrapped
    );
    let (bootstrap_image, _, seq) = live_image(&model);
    assert_eq!(seq, 1);
    assert_eq!(
        codec::decode_live(&bootstrap_image, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::Bootstrapping
    );
    // Retry resumes from the valid opener and writes the actual status.
    assert_eq!(
        guarded.report_guarded(request).await.unwrap(),
        GuardedReportOutcome::Changed
    );
    let (empty_image, _, seq) = live_image(&model);
    assert_eq!(seq, 2);
    assert_eq!(
        codec::decode_live(&empty_image, &CID_BYTES, NATIVE)
            .unwrap()
            .reports[0]
            .report,
        ReaderReport::ReportedEmpty
    );
    assert_eq!(
        guarded.report_guarded(request).await.unwrap(),
        GuardedReportOutcome::Unchanged
    );
    assert_eq!(live_image(&model), (empty_image, live_image(&model).1, 2));
}

#[tokio::test]
async fn sequence_cap_refuses_without_rewriting_the_live_image() {
    let (model, connector, mut node) = placed_node().await;
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let (rev, inc) = (assignment.assignment_revision(), assignment.incarnation());
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    // White-box boundary: place the live image at the exact sequence cap with a
    // matching etcd version, then require the next change to be refused.
    let (image, mod_revision, _) = live_image(&model);
    let mut live = codec::decode_live(&image, &CID_BYTES, NATIVE).unwrap();
    live.report_seq = VERSION_CAP;
    let capped = codec::encode_live(&CID_BYTES, NATIVE, &live);
    {
        let mut model = model.lock().unwrap();
        let at = model.revision + 1;
        model.revision = at;
        let version = model
            .data
            .get_mut(&live_key(NodeId::new(1).unwrap()))
            .unwrap()
            .last_mut()
            .unwrap();
        version.value = capped.clone();
        version.mod_revision = at;
        version.version = i64::MAX;
    }
    let (before, before_rev, _) = live_image(&model);
    assert_eq!(before, capped);
    assert_ne!(before_rev, mod_revision);
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::ReportedEmpty).unwrap())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(live_image(&model), (before, before_rev, VERSION_CAP));
}
