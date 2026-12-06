//! Control-plane membership tests.

use super::*;

#[tokio::test]
async fn registration_epoch_and_live_lease() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let p = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    coord.configure_node(p).await.unwrap();

    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let registered = node.tick().await.unwrap();
    assert!(matches!(registered, NodeTick::Registered { incarnation } if incarnation.get() == 1));
    {
        let raw = model.lock().unwrap();
        let epoch = raw
            .current(b"/quervant/v1/control/nodes/0000000000000001/epoch")
            .unwrap();
        let live = raw
            .current(b"/quervant/v1/control/nodes/0000000000000001/live")
            .unwrap();
        assert_eq!(epoch.version, 1);
        assert_eq!(epoch.lease, 0);
        assert_eq!(live.version, 1);
        assert!(live.lease > 0);
        assert_eq!(live.create_revision, epoch.mod_revision);
    }
    let renewed = node.tick().await.unwrap();
    assert!(matches!(renewed, NodeTick::Renewed { incarnation } if incarnation.get() == 1));
}

#[tokio::test]
async fn report_phase_matrix_initial() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    // Drive placement so a reader assignment exists.
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store
            .snapshot(deadline(), None, None)
            .await
            .unwrap()
            .to_view()
            .unwrap()
    };
    let reader = view.managed()[0].shards()[0]
        .readers()
        .first()
        .copied()
        .expect("reader placement");
    let rev = reader.assignment().assignment_revision();
    let inc = reader.assignment().incarnation();

    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    assert_eq!(node.report(boot).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(node.report(boot).await.unwrap(), ChangeOutcome::Unchanged);
    let ready = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    assert_eq!(node.report(ready).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(node.report(ready).await.unwrap(), ChangeOutcome::Unchanged);
    let lower = ReportRequest::new(
        id1(),
        0,
        rev,
        inc,
        ReaderReport::ReportedReady {
            generation: 6,
            manifest_digest: [0x71; 32],
        },
    )
    .unwrap();
    assert_eq!(
        node.report(lower).await.unwrap_err(),
        ControlError::InvalidTransition
    );
    let released = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap();
    assert_eq!(
        node.report(released).await.unwrap_err(),
        ControlError::InvalidTransition
    );
}

#[tokio::test]
async fn report_phase_matrix_followup() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let ready = |generation: u64, digest: u8| ReaderReport::ReportedReady {
        generation,
        manifest_digest: [digest; 32],
    };
    // Absent -> Ready/Released is invalid; Bootstrapping is the only opener.
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(7, 0x71)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    // Same generation with a different digest, a lower generation and a
    // regression to Bootstrapping are all invalid.
    for invalid in [ready(7, 0x72), ready(6, 0x71), ReaderReport::Bootstrapping] {
        assert_eq!(
            node.report(ReportRequest::new(id1(), 0, rev, inc, invalid).unwrap())
                .await
                .unwrap_err(),
            ControlError::InvalidTransition,
            "invalid regression {invalid:?}"
        );
    }
    assert_eq!(
        node.report(ReportRequest::new(id1(), 0, rev, inc, ready(8, 0x72)).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    // A stale token for the same shard is rejected without substitution.
    let stale = ReportRequest::new(
        id1(),
        0,
        AssignmentRevision::new(rev.get() + 100).unwrap(),
        inc,
        ReaderReport::Released,
    )
    .unwrap();
    assert_eq!(
        node.report(stale).await.unwrap_err(),
        ControlError::StaleAssignment
    );
}

#[tokio::test]
async fn stale_observation_and_diagnostics() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut old = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    old.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    old.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    old.report(
        ReportRequest::new(
            id1(),
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    // Real modeled lease expiry; the durable old desired row remains.
    let lease = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let stale = read_view(&connector).await;
    let shard = &stale.managed()[0].shards()[0];
    assert_eq!(
        shard.readers()[0].observed(),
        ObservedReader::NotObserved,
        "old incarnation is not observed"
    );
    assert!(
        shard
            .diagnostics()
            .contains(&Diagnostic::UnderTargetReaders)
    );
    assert!(shard.diagnostics().contains(&Diagnostic::WaitingForReports));
    // The old live session is gone; the next stale report is refused.
    assert_eq!(
        old.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Released).unwrap())
            .await
            .unwrap_err(),
        ControlError::LeaseLost
    );
    // A new incarnation registers and needs a new token.
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(
        matches!(fresh.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 2)
    );
    let stale_token = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    assert_eq!(
        fresh.report(stale_token).await.unwrap_err(),
        ControlError::StaleAssignment
    );
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    assert_ne!(assignment.assignment_revision(), rev);
    assert_eq!(assignment.incarnation().get(), 2);
}

#[tokio::test]
async fn report_and_prune_relations() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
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
    let view = read_view(&connector).await;
    let readers: Vec<_> = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .map(|reader| *reader.assignment())
        .collect();
    let first = readers[0];
    let rev = first.assignment_revision();
    let inc = first.incarnation();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    node.report(
        ReportRequest::new(
            id1(),
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    // A no-op leaves the entire live record unchanged.
    let before = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    node.report(
        ReportRequest::new(
            id1(),
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let after = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    assert_eq!(before, after, "no-op does not rewrite reports");
    // An accepted higher-generation report rewrites exactly the live record.
    node.report(
        ReportRequest::new(
            id1(),
            0,
            rev,
            inc,
            ReaderReport::ReportedReady {
                generation: 8,
                manifest_digest: [0x72; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let live = model.lock().unwrap();
    let value = live
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&value, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.report_seq, 3);
    assert_eq!(decoded.reports.len(), 1, "exactly one report per shard");
    assert!(matches!(
        decoded.reports[0].report,
        ReaderReport::ReportedReady { generation: 8, .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn r05_literal_state_sequence() {
    let (model, _seed) = model_with_catalog(16);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let profiles = vec![f6_profile(1, 1, 1, 1, 0, 1, 1)];
    let schema1 = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let schema2 = *SchemaDescriptor::from_schema(&simple_schema_u64())
        .unwrap()
        .sha();
    async fn step(
        connector: &FakeConnector,
        coord: &mut CoordinatorDriver<FakeConnector>,
        profile: &[Vec<u8>],
        managed: Option<Vec<u8>>,
        seq: u64,
    ) {
        let before = model_image(&connector.model.lock().unwrap());
        match coord.tick().await.unwrap() {
            CoordinatorTick::Changed {
                term,
                state_revision,
            } => {
                assert_eq!(term.get(), 1);
                assert_eq!(state_revision.get(), seq);
            }
            other => panic!("expected Changed({seq}): {other:?}"),
        }
        assert_delta_image(
            &before,
            &model_image(&connector.model.lock().unwrap()),
            &[(
                state_key(),
                qctl(2, NATIVE, &f6_state(seq, 1, profile, managed)),
                0,
            )],
            &[],
        );
    }
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap(),
        ChangeOutcome::Changed
    );
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    // S3 reader inc1 rev3.
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[(1, 1, 3, 1)])),
        3,
    )
    .await;
    // Expire V, remove reader S4.
    let lease = connector
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    connector.model.lock().unwrap().expire(lease);
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[])),
        4,
    )
    .await;
    // Inc2 register with a fresh handle, S5 reader inc2 rev5.
    let mut node2 = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node2.tick().await.unwrap();
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 1, &schema1, &[(1, 2, 5, 1)])),
        5,
    )
    .await;
    // Schema reset S6.
    replace_schema_in_place(
        &mut connector.model.lock().unwrap(),
        1,
        "alpha",
        16,
        &simple_schema_u64(),
    );
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 2, &schema2, &[])),
        6,
    )
    .await;
    // S7 new assignment inc2 rev7.
    step(
        &connector,
        &mut coord,
        &profiles,
        Some(f6_managed16(1, 2, &schema2, &[(1, 2, 7, 1)])),
        7,
    )
    .await;
    // Supplementary model regression; real R05 owns the F6 case receipts.
}
