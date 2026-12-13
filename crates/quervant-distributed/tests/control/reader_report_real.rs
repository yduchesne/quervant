//! D05-D guarded reader-report real-boundary scenarios.
//!
//! These scenario bodies are driven by the `#[ignore]`d test entry points in
//! `local::reader_real`. They are test support, selected only by
//! `tests/distributed/run-publication.sh`, and are never an application path.

#![allow(clippy::too_many_lines)]

use super::*;

/// Read the live record through the root credential (observation only).
pub(super) async fn root_live(
    rig: &mut RealReaderRig,
) -> (crate::control::types::LiveRecord, Vec<u8>, i64, i64) {
    let record = rig
        .cluster
        .root()
        .try_exact(&quervant_distributed::control::live_key(node()))
        .await
        .expect("root live read")
        .expect("live record");
    let decoded =
        crate::control::decode_live(&record.value, cid().as_bytes(), rig.cluster.native())
            .expect("canonical live record");
    assert_eq!(decoded.node_id, node());
    (decoded, record.value, record.mod_revision, record.lease)
}

/// Rewrite only the exact desired reader mode through the root fixture.
///
/// This is fixture setup for the Drain boundary, never an application path: the
/// production scheduler performs the same mode change through its fenced
/// desired-state transaction. `state_rev` and the etcd version advance together
/// so the canonical state record still decodes and versions exactly.
pub(super) async fn rewrite_reader_mode(
    rig: &mut RealReaderRig,
    assignment: Assignment,
    mode: ReaderMode,
) {
    let key = quervant_distributed::control::state_key();
    let record = rig
        .cluster
        .root()
        .try_exact(&key)
        .await
        .expect("state read")
        .expect("state record");
    let mut state =
        crate::control::decode_state(&record.value, cid().as_bytes(), rig.cluster.native())
            .expect("canonical state");
    let managed = state
        .managed
        .iter_mut()
        .find(|managed| managed.index_id == index_id())
        .expect("managed index");
    let shard = &mut managed.shards[usize::try_from(assignment.shard().shard()).unwrap()];
    let reader = shard
        .readers
        .iter_mut()
        .find(|reader| {
            reader.node_id == assignment.node_id()
                && reader.incarnation == assignment.incarnation()
                && reader.assignment_rev == assignment.assignment_revision()
        })
        .expect("exact desired reader");
    reader.mode = mode;
    state.state_rev += 1;
    let bytes = crate::control::encode_state(cid().as_bytes(), rig.cluster.native(), &state);
    rig.cluster
        .root()
        .try_put(&key, &bytes)
        .await
        .expect("state rewrite");
}

pub(super) fn observed_row(view: &ControlView, shard: u32) -> &ReaderPlacementView {
    view.managed()
        .iter()
        .find(|index| index.index_id() == index_id())
        .and_then(|index| {
            index
                .shards()
                .iter()
                .find(|row| row.shard().shard() == shard)
        })
        .and_then(|row| {
            row.readers()
                .iter()
                .find(|reader| reader.assignment().node_id() == node())
        })
        .expect("exact node reader row")
}

pub(super) async fn t7_empty_first_commit_and_stable_replay() {
    let mut rig = RealReaderRig::start("d05d-t7", 2).await;
    let assignment = rig.assignment();
    assert_eq!(
        rig.reconcile(assignment).await.expect("initial Empty"),
        ReaderObservation::Empty
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("first Empty report"),
        GuardedReportOutcome::Changed
    );
    let (live, empty_bytes, empty_rev, lease) = root_live(&mut rig).await;
    assert_eq!(live.report_seq, 2, "Bootstrapping then Empty");
    assert_eq!(live.lease_id, lease);
    assert_eq!(live.reports.len(), 1);
    assert_eq!(live.reports[0].report, ReaderReport::ReportedEmpty);

    // The root-observed control view still describes an unverified Empty report,
    // not committed readiness, and no longer waits for this reader.
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = control.view().await.expect("independent view");
    let row = observed_row(&view, 0);
    assert_eq!(row.observed(), ObservedReader::ReportedEmpty);
    let shard = view.managed()[0].shards()[0].clone();
    assert!(!shard.diagnostics().contains(&Diagnostic::WaitingForReports));

    // One hundred stable observations: one bounded control read each, zero
    // writes, zero report-sequence increments, zero Core opens and zero QPUB
    // reads attributable to reporting.
    let qpub = rig.lifecycle.qpub_reads();
    let opens = rig.lifecycle.core_opens();
    let records = rig.lifecycle.owner().snapshot().records;
    let data_gets = rig.reader.data_gets();
    for _ in 0..100 {
        assert_eq!(
            rig.authority
                .report_status(&rig.lifecycle, assignment)
                .await
                .expect("stable Empty replay"),
            GuardedReportOutcome::Unchanged
        );
    }
    let (replayed, replayed_bytes, replayed_rev, _) = root_live(&mut rig).await;
    assert_eq!(replayed_bytes, empty_bytes);
    assert_eq!(replayed_rev, empty_rev);
    assert_eq!(replayed.report_seq, 2);
    assert_eq!(rig.lifecycle.qpub_reads(), qpub);
    assert_eq!(rig.lifecycle.core_opens(), opens);
    assert_eq!(rig.lifecycle.owner().snapshot().records, records);
    assert_eq!(rig.reader.data_gets(), data_gets);

    // Pin the old empty identity, then publish the first committed generation.
    let empty_pin = rig.pin(assignment).await.expect("empty pin");
    assert!(empty_pin.is_empty());
    let prepared = rig
        .prepare(RemoteBaseGeneration::Empty, "t7", "alpha")
        .await;
    rig.publish(&prepared, 0xb7).await;
    let raw_pointer = rig.fixture.root_get(&rig.pointer_path()).body;
    let pointer = PublicationPointer::decode(&raw_pointer, rig.shard()).expect("canonical QPUB");
    let committed = pointer.committed().expect("committed generation");

    // The old Empty report does not become a committed claim by publication.
    // A bridge call before local reconciliation replays the stale Empty
    // observation without promoting it or writing anything.
    let (unmoved, unmoved_bytes, unmoved_rev, _) = root_live(&mut rig).await;
    assert_eq!(unmoved.reports[0].report, ReaderReport::ReportedEmpty);
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("stale Empty replay"),
        GuardedReportOutcome::Unchanged
    );
    let (still_unmoved, still_bytes, still_rev, _) = root_live(&mut rig).await;
    assert_eq!(still_bytes, unmoved_bytes);
    assert_eq!(still_rev, unmoved_rev);
    assert_eq!(still_unmoved.reports[0].report, ReaderReport::ReportedEmpty);
    // The old pinned identity remains exactly Empty until dropped.
    assert!(empty_pin.is_empty());
    drop(empty_pin);
    assert_eq!(
        rig.reconcile(assignment).await.expect("first commit opens"),
        ReaderObservation::Ready
    );
    let opens_before_report = rig.lifecycle.core_opens();
    let qpub_before_report = rig.lifecycle.qpub_reads();
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("actual Ready report"),
        GuardedReportOutcome::Changed
    );
    assert_eq!(
        rig.lifecycle.core_opens(),
        opens_before_report,
        "reporting performs no Core open"
    );
    assert_eq!(
        rig.lifecycle.qpub_reads(),
        qpub_before_report,
        "reporting performs no QPUB read"
    );
    let (reported, reported_bytes, reported_rev, _) = root_live(&mut rig).await;
    assert_eq!(reported.report_seq, 3);
    assert_eq!(reported.reports.len(), 1);
    assert_eq!(
        reported.reports[0].report,
        ReaderReport::ReportedReady {
            generation: committed.generation().get(),
            manifest_digest: *committed.manifest().digest.as_bytes(),
        }
    );
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = control.view().await.expect("reported-ready view");
    assert!(matches!(
        observed_row(&view, 0).observed(),
        ObservedReader::ReportedReady { generation, .. } if generation == committed.generation().get()
    ));

    // Stable ready replay also writes nothing.
    let opens = rig.lifecycle.core_opens();
    let qpub = rig.lifecycle.qpub_reads();
    for _ in 0..100 {
        assert_eq!(
            rig.authority
                .report_status(&rig.lifecycle, assignment)
                .await
                .expect("stable Ready replay"),
            GuardedReportOutcome::Unchanged
        );
    }
    let (replayed, replayed_bytes, replayed_rev, _) = root_live(&mut rig).await;
    assert_eq!(replayed_bytes, reported_bytes);
    assert_eq!(replayed_rev, reported_rev);
    assert_eq!(replayed.report_seq, 3);
    assert_eq!(rig.lifecycle.core_opens(), opens);
    assert_eq!(rig.lifecycle.qpub_reads(), qpub);

    let pin = rig.pin(assignment).await.expect("committed pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["t7".to_owned()]
    );
    drop(pin);
    rig.finish().await;
}

pub(super) async fn t8_stale_identity_and_divergent_pointer() {
    let mut rig = RealReaderRig::start("d05d-t8", 2).await;
    let assignment = rig.assignment();
    let committed_one = rig.open_committed("t8", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("generation one"),
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("generation-one report"),
        GuardedReportOutcome::Changed
    );
    let (live_one, bytes_one, rev_one, _) = root_live(&mut rig).await;
    let reported_one = match live_one.reports[0].report {
        ReaderReport::ReportedReady {
            generation,
            manifest_digest,
        } => (generation, manifest_digest),
        other => panic!("expected reported-ready, got {other:?}"),
    };
    assert_eq!(
        reported_one,
        (
            committed_one.candidate().generation(),
            *committed_one.candidate().manifest().digest.as_bytes()
        )
    );

    // The exact local assignment is Ready with the installed committed target,
    // and its pin reads the actual Core document.
    let exact_status = rig.lifecycle.status(assignment);
    assert_eq!(exact_status.observation, ReaderObservation::Ready);
    assert_eq!(
        exact_status.target.map(|target| target.generation()),
        Some(Some(generation(committed_one.candidate().generation()))),
        "status names the installed generation one target"
    );
    let pin = rig.pin(assignment).await.expect("generation-one pin");
    assert_eq!(
        query(pin.snapshot().unwrap(), "alpha"),
        vec!["t8".to_owned()]
    );
    drop(pin);

    // Root CURRENT describes generation one, and an exact replay writes
    // nothing.
    let current_one = rig.fixture.root_get(&rig.pointer_path()).body;
    assert_eq!(
        PublicationPointer::decode(&current_one, rig.shard())
            .expect("generation-one QPUB")
            .committed()
            .expect("generation one")
            .generation(),
        generation(committed_one.candidate().generation())
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("exact replay"),
        GuardedReportOutcome::Unchanged
    );
    let (replayed_live, replayed_bytes, replayed_rev, _) = root_live(&mut rig).await;
    assert_eq!(replayed_bytes, bytes_one);
    assert_eq!(replayed_rev, rev_one);
    assert_eq!(replayed_live.report_seq, live_one.report_seq);
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, current_one);

    // A stale assignment revision has no exact local status and is refused
    // while the actual reader remains Ready. No live report or CURRENT byte is
    // replaced.
    let stale_revision = Assignment::new(
        assignment.shard(),
        AssignmentRole::Reader,
        node(),
        assignment.incarnation(),
        rev_value(assignment.assignment_revision().get() + 1),
    )
    .unwrap();
    assert_ne!(
        rig.lifecycle.status(stale_revision).observation,
        ReaderObservation::Ready,
        "a stale revision must not alias the exact local status"
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, stale_revision)
            .await
            .unwrap_err(),
        ReaderError::Unavailable,
        "a stale revision has no exact local status"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready,
        "the stale-revision refusal leaves the exact reader Ready"
    );
    let (after_revision_live, after_revision_bytes, after_revision_rev, _) =
        root_live(&mut rig).await;
    assert_eq!(after_revision_bytes, bytes_one);
    assert_eq!(after_revision_rev, rev_one);
    assert_eq!(after_revision_live.report_seq, live_one.report_seq);
    assert_eq!(
        after_revision_live.reports[0].report,
        live_one.reports[0].report
    );
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, current_one);

    // A stale incarnation disagrees with the immutable enrolment and is refused
    // before any report transaction.
    let stale_incarnation = Assignment::new(
        assignment.shard(),
        AssignmentRole::Reader,
        node(),
        Incarnation::new(assignment.incarnation().get() + 1).unwrap(),
        assignment.assignment_revision(),
    )
    .unwrap();
    assert_ne!(
        rig.lifecycle.status(stale_incarnation).observation,
        ReaderObservation::Ready,
        "a stale incarnation must not alias the exact local status"
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, stale_incarnation)
            .await
            .unwrap_err(),
        ReaderError::EnrollmentUnavailable,
        "a stale incarnation disagrees with the immutable enrolment"
    );
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready,
        "the stale-incarnation refusal leaves the exact reader Ready"
    );
    let (after_incarnation_live, after_incarnation_bytes, after_incarnation_rev, _) =
        root_live(&mut rig).await;
    assert_eq!(after_incarnation_bytes, bytes_one);
    assert_eq!(after_incarnation_rev, rev_one);
    assert_eq!(after_incarnation_live.report_seq, live_one.report_seq);
    assert_eq!(
        after_incarnation_live.reports[0].report,
        live_one.reports[0].report
    );
    assert_eq!(rig.fixture.root_get(&rig.pointer_path()).body, current_one);

    // A pointer advance does not rewrite the stale local observation by itself.
    rig.open_next("t8b", "beta", 0xb8).await;
    let raw_pointer = rig.fixture.root_get(&rig.pointer_path()).body;
    let pointer = PublicationPointer::decode(&raw_pointer, rig.shard()).expect("new QPUB");
    let current_two = pointer.committed().expect("generation two");
    assert_eq!(current_two.generation(), generation(2));
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.lifecycle
            .status(assignment)
            .target
            .map(|target| target.generation()),
        Some(Some(generation(1)))
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("stale replay"),
        GuardedReportOutcome::Unchanged
    );
    let (live_stale, bytes_stale, rev_stale, _) = root_live(&mut rig).await;
    assert_eq!(bytes_stale, bytes_one);
    assert_eq!(rev_stale, rev_one);
    assert_eq!(
        live_stale.reports[0].report,
        ReaderReport::ReportedReady {
            generation: reported_one.0,
            manifest_digest: reported_one.1,
        }
    );
    // The safe disagreement is explicit: root CURRENT is generation two, the
    // local reader and the live report still describe generation one.
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = control.view().await.expect("disagreement view");
    assert!(matches!(
        observed_row(&view, 0).observed(),
        ObservedReader::ReportedReady { generation, .. } if generation == 1
    ));

    // A divergent equal generation fences the local reader. No replacement
    // report is written for a refused local transition.
    let divergent = changed(PublicationPointer::initial(rig.shard()).install_owner(
        revision(1),
        rig.shard(),
        recovery(1),
        owner(1),
    ));
    let divergent = changed(
        divergent.publish_generation(
            divergent.revision(),
            rig.shard(),
            recovery(1),
            owner(1),
            None,
            CommittedGeneration::new(
                generation(1),
                ContentDescriptor::of(b"divergent-manifest"),
                publication(0xd8),
                ContentDescriptor::of(b"divergent-intent"),
            )
            .unwrap(),
        ),
    );
    rig.put_pointer(&divergent);
    assert_eq!(
        rig.lifecycle
            .reconcile(assignment)
            .await
            .expect_err("equal-generation divergence"),
        ReaderError::DivergentEqualGeneration
    );
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Ready
    );
    let (_, bytes_before, rev_before, _) = root_live(&mut rig).await;
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable
    );
    let (refused_live, bytes_refused, rev_refused, _) = root_live(&mut rig).await;
    assert_eq!(bytes_refused, bytes_before);
    assert_eq!(rev_refused, rev_before);
    assert_eq!(refused_live.report_seq, live_one.report_seq);
    rig.finish().await;
}

fn rev_value(value: u64) -> AssignmentRevision {
    AssignmentRevision::new(value).unwrap()
}

pub(super) async fn t9_drain_cleanup_and_lease_loss() {
    let mut rig = RealReaderRig::start("d05d-t9", 2).await;
    let assignment = rig.assignment();
    rig.open_committed("t9", "alpha").await;
    assert_eq!(
        rig.reconcile(assignment).await.expect("ready"),
        ReaderObservation::Ready
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("ready report"),
        GuardedReportOutcome::Changed
    );
    let (ready_live, _, _, _) = root_live(&mut rig).await;
    let ready_seq = ready_live.report_seq;

    let pin = rig.pin(assignment).await.expect("pin");
    let _ = rig.lifecycle.begin_drain();
    let _ = rig.lifecycle.cancel(assignment);
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Draining
    );
    let (_, bytes_held, rev_held, _) = root_live(&mut rig).await;
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable,
        "a retained pin is not a release proof"
    );
    let (_, bytes_after_held, rev_after_held, _) = root_live(&mut rig).await;
    assert_eq!(bytes_after_held, bytes_held);
    assert_eq!(rev_after_held, rev_held);
    assert_eq!(
        rig.lifecycle.owner().snapshot().held.reader_slots(),
        1,
        "the exact reservation is retained"
    );

    // A real cleanup refusal is quarantined, never reported as Released.
    rig.lifecycle.fail_next_cleanup();
    drop(pin);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while rig.lifecycle.owner().pending_cleanup(assignment).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "cleanup refusal was not retained"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_ne!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    let (_, bytes_cleanup, rev_cleanup, _) = root_live(&mut rig).await;
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Unavailable,
        "unresolved cleanup is not a release proof"
    );
    let (_, bytes_after_cleanup, rev_after_cleanup, _) = root_live(&mut rig).await;
    assert_eq!(bytes_after_cleanup, bytes_cleanup);
    assert_eq!(rev_after_cleanup, rev_cleanup);

    // Only actual verified cleanup yields one exact Released report.
    rig.lifecycle.retry_cleanup(assignment).expect("cleanup");
    wait_records_gone(&rig).await;
    assert_eq!(
        rig.lifecycle.status(assignment).observation,
        ReaderObservation::Released
    );
    // The exact desired row must actually be Drain before Released is admitted.
    rewrite_reader_mode(&mut rig, assignment, ReaderMode::Drain).await;
    let mut control = ControlReader::new(rig.cluster.endpoints(&rig.cluster.pki.observer));
    let view = control.view().await.expect("drain view");
    assert_eq!(observed_row(&view, 0).desired_mode(), ReaderMode::Drain);
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("released report"),
        GuardedReportOutcome::Changed
    );
    let (released_live, released_bytes, released_rev, released_lease) = root_live(&mut rig).await;
    assert_eq!(released_live.report_seq, ready_seq + 1);
    assert_eq!(released_live.reports.len(), 1);
    assert_eq!(released_live.reports[0].report, ReaderReport::Released);
    assert_eq!(released_live.lease_id, released_lease);

    // Unchanged replay keeps the exact released image and revision.
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .expect("released replay"),
        GuardedReportOutcome::Unchanged
    );
    let (replayed_live, replayed_bytes, replayed_rev, _) = root_live(&mut rig).await;
    assert_eq!(replayed_bytes, released_bytes);
    assert_eq!(replayed_rev, released_rev);
    assert_eq!(replayed_live.report_seq, released_live.report_seq);

    // Lease loss removes the leased live record and cannot synthesize a claim.
    rig.cluster
        .root()
        .try_revoke_lease(released_lease)
        .await
        .expect("lease revoke");
    assert!(
        rig.cluster
            .root()
            .try_exact(&quervant_distributed::control::live_key(node()))
            .await
            .expect("live read")
            .is_none(),
        "the lease owns the live record"
    );
    assert_eq!(
        rig.authority
            .report_status(&rig.lifecycle, assignment)
            .await
            .unwrap_err(),
        ReaderError::Report(ControlError::LeaseLost)
    );
    assert!(
        rig.cluster
            .root()
            .try_exact(&quervant_distributed::control::live_key(node()))
            .await
            .expect("live reread")
            .is_none(),
        "lease loss is not a release claim"
    );
    rig.finish().await;
}
