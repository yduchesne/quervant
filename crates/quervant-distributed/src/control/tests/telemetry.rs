//! Control-plane telemetry tests.

use super::*;

#[tokio::test]
async fn trace_redaction_and_outcomes() {
    let scope = TraceScope::new();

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
    let reader = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = reader.assignment_revision();
    let inc = reader.incarnation();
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

    {
        let events = scope.events();
        let field = |kind: &str, key: &str| -> Vec<String> {
            events
                .iter()
                .filter(|event| event.fields.get("event_kind").map(String::as_str) == Some(kind))
                .map(|event| event.fields.get(key).cloned().unwrap_or_default())
                .collect()
        };
        assert_eq!(field("leader_acquired", "outcome"), vec!["committed"]);
        assert_eq!(field("leader_acquired", "term"), vec!["1"]);
        assert_eq!(field("desired_changed", "outcome"), vec!["committed"; 4]);
        assert_eq!(field("desired_changed", "term"), vec!["1"; 4]);
        assert_eq!(
            field("desired_changed", "state_rev"),
            vec!["1", "2", "3", "4"]
        );
        assert_eq!(
            field("desired_changed", "step_kind"),
            vec!["", "", "assign_writer", "add_reader"]
        );
        assert_eq!(field("node_registered", "node_id"), vec!["1"]);
        assert_eq!(field("node_registered", "incarnation"), vec!["1"]);
        assert_eq!(field("node_registered", "outcome"), vec!["committed"]);
        assert_eq!(field("reader_reported", "node_id"), vec!["1", "1"]);
        assert_eq!(
            field("reader_reported", "outcome"),
            vec!["committed", "committed"]
        );
    }
    {
        let captured = scope.lines();
        for expected in [
            "leader_acquired",
            "desired_changed",
            "node_registered",
            "reader_reported",
        ] {
            assert!(
                captured.iter().any(|event| event.contains(expected)),
                "missing telemetry {expected}: {captured:?}"
            );
        }
        assert!(
            captured.iter().all(|event| !event.contains("sentinel")
                && !event.contains("secret")
                && !event.contains("PRIVATE")),
            "telemetry leaked a raw secret: {captured:?}"
        );
        assert!(
            captured
                .iter()
                .all(|event| event.starts_with("quervant_distributed::control/")),
            "events use the exact target: {captured:?}"
        );
    }

    // An ambiguous applied-then-lost election emits no committed leader event.
    let before = scope.lines().len();
    let (model2, _seed) = model_with_catalog(1);
    let connector2 = FakeConnector::new(model2);
    bootstrap(&connector2).await;
    connector2.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    let mut coord2 = CoordinatorDriver::new(connector2.clone(), CoordinatorId::new(2).unwrap());
    assert_eq!(
        coord2.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    {
        let captured = scope.lines();
        let tail = &captured[before..];
        assert!(
            tail.iter()
                .any(|event| event.contains("control_error/ambiguous")),
            "ambiguous outcome is recorded as lost: {tail:?}"
        );
        assert!(
            !tail.iter().any(|event| event.contains("leader_acquired")),
            "ambiguous ack must not emit a committed event: {tail:?}"
        );
    }

    // A no-op emits no committed state-change event.
    let before = scope.lines().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    {
        let captured = scope.lines();
        let tail = &captured[before..];
        assert!(
            !tail
                .iter()
                .any(|event| event.contains("desired_changed/committed")),
            "no-op must not emit a committed change: {tail:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn owned_cancellation_and_trace() {
    // Pending active renewal: drop the tick future, proof is not retained.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::Pending);
    let mut future = Box::pin(coord.tick());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))) == 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::select! {
            biased;
            _ = &mut future => panic!("pending renewal completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // A real applied Txn followed by a pending ack keeps durable state.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let txns = txn_invocations(&connector);
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenPending);
    let mut future = Box::pin(coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while txn_invocations(&connector) == txns {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::select! {
            biased;
            _ = &mut future => panic!("applied-then-pending completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
}

#[tokio::test(start_paused = true)]
async fn telemetry_loss_outcomes() {
    // Coordinator expired proof: one leader_lost/lost WARN.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let scope = TraceScope::new();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(scope.count("leader_lost", "lost"), 1);
    assert_eq!(scope.count("control_error", "lost"), 0);
    drop(scope);
    let _ = connector;

    // Node expired proof: one control_error/lost WARN, never leader_lost.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    let scope = TraceScope::new();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(scope.count("control_error", "lost"), 1);
    assert_eq!(scope.count("leader_lost", "lost"), 0);
    drop(scope);

    // Inactive node applied-then-lost registration: ambiguous, no committed event.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let scope = TraceScope::new();
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    assert_eq!(scope.count("control_error", "ambiguous"), 1);
    assert_eq!(scope.count("node_registered", "committed"), 0);
    drop(scope);

    // Coordinator ambiguous election: control_error/ambiguous.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let scope = TraceScope::new();
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(scope.count("control_error", "ambiguous"), 1);
    assert_eq!(scope.count("leader_acquired", "committed"), 0);
    drop(scope);

    // Fatal run: exactly one control_error/fatal.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let scope = TraceScope::new();
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(scope.count("control_error", "fatal"), 1);
    drop(scope);

    // Admin committed event carries the actual state revision.
    let (_connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let scope = TraceScope::new();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let event = scope
        .events()
        .into_iter()
        .find(|event| event.fields.get("event_kind").map(String::as_str) == Some("desired_changed"))
        .expect("admin committed event");
    assert_eq!(event.fields.get("term").map(String::as_str), Some("1"));
    assert_eq!(event.fields.get("state_rev").map(String::as_str), Some("1"));
    assert_eq!(
        event.fields.get("outcome").map(String::as_str),
        Some("committed")
    );
    drop(scope);

    // Scheduler committed event carries the step kind.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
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
    let scope = TraceScope::new();
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let event = scope
        .events()
        .into_iter()
        .find(|event| event.fields.contains_key("step_kind"))
        .expect("scheduler committed event");
    assert_eq!(
        event.fields.get("step_kind").map(String::as_str),
        Some("assign_writer")
    );
    assert_eq!(
        event.fields.get("outcome").map(String::as_str),
        Some("committed")
    );
    drop(scope);

    // No-op admin emits no new committed change event.
    let (_connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let scope = TraceScope::new();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(scope.count("desired_changed", "committed"), 0);
}
