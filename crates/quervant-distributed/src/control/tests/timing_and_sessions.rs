//! Control-plane timing and sessions tests.

use super::*;

#[tokio::test(start_paused = true)]
async fn strict_deadline_helper() {
    use super::super::backend::await_before;
    let now = tokio::time::Instant::now();
    // Expired precheck: the future is never polled.
    let polled = Arc::new(Mutex::new(0));
    let marker = polled.clone();
    let err = await_before(now, async move {
        *marker.lock().unwrap() += 1;
        1
    })
    .await
    .unwrap_err();
    assert_eq!(err, ControlError::Deadline);
    assert_eq!(*polled.lock().unwrap(), 0);
    // Ready exactly at the deadline is rejected.
    let marker = polled.clone();
    let err = await_before(now, async move {
        tokio::time::sleep(Duration::from_secs(0)).await;
        *marker.lock().unwrap() += 1;
        2
    })
    .await
    .unwrap_err();
    assert_eq!(err, ControlError::Deadline);
    // A fresh deadline succeeds.
    let later = tokio::time::Instant::now() + Duration::from_secs(5);
    assert_eq!(await_before(later, async { 3 }).await.unwrap(), 3);
}

#[test]
fn endpoint_and_error_provenance() {
    // ControlEndpoints requires real TLS configs, so only the empty-set
    // structural rejection is unit-testable without certificate material.
    assert_eq!(
        super::super::etcd::ControlEndpoints::new(Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );
    // Display is fixed and sanitized.
    assert_eq!(ControlError::WrongCluster.to_string(), "wrong cluster");
    assert_eq!(ControlError::AmbiguousWrite.to_string(), "ambiguous write");
}

#[tokio::test(start_paused = true)]
async fn session_local_budget_and_renewal() {
    // Advance past the local valid_until: no renewal or write is attempted.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    tokio::time::advance(Duration::from_secs(13)).await;
    let calls = connector.calls().len();
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        connector.calls().len(),
        calls,
        "no renewal after local expiry"
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "the server key is untouched by local expiry"
    );

    for (fault, expected) in [
        (RenewFault::Error, ControlError::LeaseUncertain),
        (RenewFault::WrongNative, ControlError::WrongCluster),
        (RenewFault::ZeroTtl, ControlError::LeaseUncertain),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        coord.tick().await.unwrap();
        connector.set_faults(Faults {
            renew: Some(fault),
            ..Faults::default()
        });
        assert_eq!(
            coord.tick().await.unwrap_err(),
            expected,
            "renew fault {fault:?}"
        );
        // The local proof is dropped; a healthy tick cannot re-adopt the key.
        connector.set_faults(Faults::default());
        assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
        assert!(
            model
                .lock()
                .unwrap()
                .current(b"/quervant/v1/control/leader")
                .is_some()
        );
    }
}

#[tokio::test]
async fn pending_future_ownership() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let after_bootstrap = connector.txn_calls();
    connector.set_faults(Faults {
        txn: Some(TxnFault::Pending),
        ..Faults::default()
    });
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut future = Box::pin(coord.tick());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending transaction completed unexpectedly"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    assert!(connector.txn_calls() > after_bootstrap);
    assert_eq!(connector.drops(), 0);
    drop(future);
    assert_eq!(
        connector.drops(),
        1,
        "owned pending future dropped exactly once"
    );
    let calls = connector.calls().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        connector.calls().len(),
        calls,
        "no detached background work"
    );
    {
        let raw = model.lock().unwrap();
        assert!(raw.current(b"/quervant/v1/control/leader").is_none());
        assert!(raw.current(b"/quervant/v1/control/term").unwrap().version == 1);
    }
    // Pre-apply failure and an invalid success reply are conservative ambiguities.
    for fault in [TxnFault::FailBeforeApply, TxnFault::WrongNative] {
        connector.set_faults(Faults {
            txn: Some(fault),
            ..Faults::default()
        });
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert_eq!(
            coord.tick().await.unwrap_err(),
            ControlError::AmbiguousWrite,
            "fault {fault:?}"
        );
        connector.set_faults(Faults::default());
    }
}

#[tokio::test]
async fn sticky_endpoint_selection() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    reader.view().await.unwrap();
    reader.view().await.unwrap();
    assert_eq!(connector.connects(), vec![0, 0, 0]);
}

#[tokio::test(start_paused = true)]
async fn run_transient_and_fatal() {
    use super::super::driver::is_run_transient;
    for transient in [
        ControlError::Unavailable,
        ControlError::Deadline,
        ControlError::Conflict,
        ControlError::SnapshotExpired,
        ControlError::AmbiguousWrite,
        ControlError::LeaseUncertain,
        ControlError::LeaseLost,
        ControlError::NotLeader,
    ] {
        assert!(
            is_run_transient(transient),
            "{transient:?} must be transient"
        );
    }
    for fatal in [
        ControlError::InvalidInput,
        ControlError::LimitExceeded,
        ControlError::NotInitialized,
        ControlError::AlreadyInitialized,
        ControlError::WrongCluster,
        ControlError::UnsupportedFormat,
        ControlError::CorruptMetadata,
        ControlError::PermissionDenied,
        ControlError::NodeBusy,
        ControlError::NotFound,
        ControlError::InvalidLifecycle,
        ControlError::StaleAssignment,
        ControlError::InvalidTransition,
    ] {
        assert!(!is_run_transient(fatal), "{fatal:?} must be fatal");
    }

    // A verified false election is transient: the next tick elects normally.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let script = connector.script();
    let native = NATIVE;
    let revision = model.lock().unwrap().revision;
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnReply(TxnReply {
            native_cluster_id: native,
            revision,
            succeeded: false,
        }),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "run continues after a verified false compare and elects"
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // A compaction is transient; the next fresh tick reloads and elects.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyRange,
        ScriptAction::KvFailure(KvFailure::Compacted),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // Applied-then-lost election is transient but never adopted.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // A lost local proof is transient while the durable leader key survives.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let grants = grant_invocations(&connector);
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move { coord.run(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        grant_invocations(&connector),
        grants,
        "no grant after proof loss"
    );
    cancel.cancel();
    assert!(task.await.unwrap().is_ok());

    // Fatal identity failure terminates the loop without another connection.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let connects_before = connect_invocations(&connector);
    let txns_before = txn_invocations(&connector);
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run terminates");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(
        connect_invocations(&connector) - connects_before,
        1,
        "fatal error does not reconnect"
    );
    assert_eq!(txn_invocations(&connector) - txns_before, 0);
}

#[tokio::test(start_paused = true)]
async fn absolute_budget_and_invocation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let now = tokio::time::Instant::now();
    assert_eq!(store.grant(now).await.unwrap_err(), ControlError::Deadline);
    assert_eq!(
        grant_invocations(&connector),
        0,
        "expired grant never invokes"
    );

    let spec = ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/term".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    let txns_before = txn_invocations(&connector);
    assert_eq!(
        store.submit(now, spec, 1).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        txn_invocations(&connector) - txns_before,
        0,
        "expired submit never invokes"
    );

    // A delayed successful Range at the exact deadline is rejected.
    let revision = model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    let at = tokio::time::Instant::now() + Duration::from_secs(2);
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.range(at, spec).await.unwrap_err(),
        ControlError::Deadline
    );

    // Connect honours the 3s bound.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_secs(4),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(txn_invocations(&connector), 0);

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_secs(2),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .is_ok()
    );

    // Expired local proof before entry: no backend call.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    tokio::time::advance(Duration::from_secs(13)).await;
    let before = connector.invocations().len();
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(connector.invocations().len(), before);
}

#[tokio::test(start_paused = true)]
async fn renewal_proof_time() {
    // Verified TTL4 at 0.5s elapsed is accepted only until start+1s.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::Lease(LeaseReply {
                native: NATIVE,
                member: 1,
                revision: 1,
                id: 100,
                ttl: 4,
            })),
        ),
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    tokio::time::advance(Duration::from_millis(500)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews,
        "expired proof is not renewed"
    );

    // TTL4 returned at exactly +1s is LeaseUncertain before any change.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_secs(1),
            Box::new(ScriptAction::Lease(LeaseReply {
                native: NATIVE,
                member: 1,
                revision: 1,
                id: 100,
                ttl: 4,
            })),
        ),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::LeaseUncertain
    );

    // TTL30 is clamped to the local 12s proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 30,
        }),
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    tokio::time::advance(Duration::from_secs(12)).await;
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LeaseLost);
}

#[tokio::test(start_paused = true)]
async fn post_submit_publication() {
    use super::super::driver::check_committed;
    let now = tokio::time::Instant::now();
    assert!(check_committed(now + Duration::from_secs(1)).is_ok());
    assert_eq!(
        check_committed(now).unwrap_err(),
        ControlError::AmbiguousWrite
    );

    // Applied then late ack at the operation deadline is ambiguous.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenDelay(at),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some(),
        "applied state remains after an ambiguous ack"
    );
    assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);

    // A success just before the deadline is committed.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            tokio::time::Instant::now() + Duration::from_millis(9_999),
            Box::new(ScriptAction::Delegate),
        ),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn cancel_owned_proof() {
    // Pending Range in a read driver.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyRange, ScriptAction::Pending);
    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    let mut future = Box::pin(reader.view());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending range completed"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    let calls = connector.invocations().len();
    tokio::time::advance(Duration::from_secs(20)).await;
    assert_eq!(connector.invocations().len(), calls, "no call after drop");

    // Pending Grant during an inactive tick.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::Pending);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut future = Box::pin(coord.tick());
    tokio::select! {
        biased;
        _ = &mut future => panic!("pending grant completed"),
        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    drop(future);
    assert_eq!(connector.drops(), 1);

    // Dropping the run future during the idle sleep does not retain proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut run = Box::pin(coord.run(cancel.clone()));
    tokio::select! {
        biased;
        _ = &mut run => panic!("run ended early"),
        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
    }
    drop(run);
    cancel.cancel();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    let _ = connector;
}

#[tokio::test(start_paused = true)]
async fn renewed_conflict_bound() {
    let setup = || async {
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
        (connector, coord)
    };

    // Recheck at the renewed proof equality: original Conflict, proof cleared.
    let (connector, mut coord) = setup().await;
    let revision = connector.model.lock().unwrap().revision;
    let script = connector.script();
    let start = tokio::time::Instant::now();
    script.push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision,
                succeeded: false,
            })),
        ),
    );
    script.push(
        ScriptInvocation::Range(RangeSpec::exact(
            b"/quervant/v1/catalog/meta".to_vec(),
            None,
        )),
        ScriptAction::Delay(
            start + Duration::from_secs(1),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Conflict);
    script.assert_done();
    let before = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        connector.invocations().len(),
        before,
        "expired refreshed proof is not retained"
    );

    // Recheck just before the renewed bound: session retained, next admin works.
    let (connector, mut coord) = setup().await;
    let revision = connector.model.lock().unwrap().revision;
    let script = connector.script();
    let start = tokio::time::Instant::now();
    script.push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::Delay(
            start + Duration::from_millis(100),
            Box::new(ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision,
                succeeded: false,
            })),
        ),
    );
    script.push(
        ScriptInvocation::Range(RangeSpec::exact(
            b"/quervant/v1/catalog/meta".to_vec(),
            None,
        )),
        ScriptAction::Delay(
            start + Duration::from_millis(750),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Conflict);
    script.assert_done();
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
}

#[tokio::test(start_paused = true)]
async fn all_deadline_boundaries() {
    // Connect at +3s equality and +4s is Deadline; +2s succeeds.
    for (millis, ok) in [(2_000u64, true), (3_000, false), (4_000, false)] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        let at = tokio::time::Instant::now() + Duration::from_millis(millis);
        connector.script().push(
            ScriptInvocation::Connect(0),
            ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
        );
        let started = tokio::time::Instant::now();
        let result = super::super::driver::bootstrap_with(&connector).await;
        if ok {
            assert!(result.is_ok(), "connect +{millis}ms");
        } else {
            assert_eq!(result.unwrap_err(), ControlError::Deadline);
        }
        let (_, deadline) = connector.connect_deadlines()[0];
        assert!(
            deadline <= started + Duration::from_secs(3),
            "connect bound is 3s"
        );
    }
    // Grant TTL30 is accepted by the verified lease policy.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::GrantThenTtl(30));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));

    // Node renewal TTL4 accepts only until start+1s.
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
    let start = tokio::time::Instant::now();
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::RenewThenTtl(4));
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_secs(1)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews
    );
    let _ = start;

    // A no-op report whose final required read completes at the bound is Deadline.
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
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let assignment = view.managed()[0].shards()[0].readers()[0].assignment();
    let rev = assignment.assignment_revision();
    let inc = assignment.incarnation();
    let boot = ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap();
    node.report(boot).await.unwrap();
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
    node.report(ready).await.unwrap();
    let revision = connector.model.lock().unwrap().revision;
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(
            live_key(NodeId::new(1).unwrap()),
            Some(revision),
        )),
        ScriptAction::Delay(at, Box::new(ScriptAction::Delegate)),
    );
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::Deadline
    );
}

#[tokio::test(start_paused = true)]
async fn seam_strict_and_invocation() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let strict = Script::new();
    strict.strict();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            strict.push(ScriptInvocation::AnyTxn, ScriptAction::Delegate)
        }))
        .is_err(),
        "strict scripts reject wildcard invocations"
    );
    let strict = Script::new();
    strict.strict();
    strict.push(ScriptInvocation::Connect(0), ScriptAction::Delegate);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            strict.take(&ScriptInvocation::Connect(1))
        }))
        .is_err(),
        "strict scripts reject a different exact invocation"
    );
    let strict = Script::new();
    strict.strict();
    strict.push(ScriptInvocation::Connect(0), ScriptAction::Delegate);
    assert!(strict.take(&ScriptInvocation::Connect(0)).is_some());
    strict.assert_done();

    let loose = Script::new();
    loose.push(ScriptInvocation::AnyRange, ScriptAction::Delegate);
    assert!(loose.take(&ScriptInvocation::Connect(0)).is_none());
    assert!(
        loose
            .take(&ScriptInvocation::Range(RangeSpec::exact(
                b"/k".to_vec(),
                None
            )))
            .is_some()
    );
    loose.assert_done();

    // Invocation is recorded at call time, before the boxed future is polled.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    let mut backend = connector.connect(0, deadline()).await.unwrap();
    assert_eq!(connector.calls().len(), 0);
    let before = connector.invocations().len();
    let future = backend.range(RangeSpec::exact(
        b"/quervant/v1/control/term".to_vec(),
        None,
    ));
    drop(future);
    assert_eq!(connector.invocations().len(), before + 1);
    assert_eq!(
        connector.calls().len(),
        0,
        "dropped future was never polled"
    );
}

#[tokio::test(start_paused = true)]
async fn seam_actions_and_connector_deadline() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    let start = tokio::time::Instant::now();
    super::super::driver::bootstrap_with(&connector)
        .await
        .unwrap();
    let (_, captured) = *connector.connect_deadlines().last().unwrap();
    assert!(captured <= start + Duration::from_secs(3));

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector
        .script()
        .push(ScriptInvocation::AnyGrant, ScriptAction::GrantThenTtl(30));
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));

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
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    while txn_invocations(&connector) == txns {
        assert!(tokio::time::Instant::now() < until);
        tokio::select! {
            biased;
            _ = &mut future => panic!("pending txn completed"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(future);
    assert_eq!(connector.drops(), 1);
    assert_eq!(
        read_view(&connector).await.nodes()[0].mode(),
        NodeMode::Draining
    );
}

#[derive(Clone, Copy, Debug)]
enum RunFailure {
    Conflict,
    SnapshotExpired,
    Ambiguous,
    Unavailable,
    Deadline,
    LeaseUncertain,
    LeaseLost,
    NotLeader,
}

async fn verify_run_recovers(case: RunFailure) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let active = matches!(
        case,
        RunFailure::LeaseUncertain | RunFailure::LeaseLost | RunFailure::NotLeader
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    if active {
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
        );
    }
    if matches!(case, RunFailure::LeaseLost) {
        tokio::time::advance(Duration::from_secs(13)).await;
    }
    if matches!(case, RunFailure::NotLeader) {
        model.lock().unwrap().expire(100);
    }
    let before = model_image(&model.lock().unwrap());
    let mut compacted = model.lock().unwrap().clone();
    if matches!(case, RunFailure::SnapshotExpired) {
        replace_schema_in_place(&mut compacted, 1, "alpha", 1, &simple_schema_u64());
        compacted.compact(before.0 + 1);
    }
    let start = tokio::time::Instant::now();
    let meta_range = RangeSpec::exact(meta_key(), None);
    let original_elect = f6_election_spec(&before, 1, 1, 100);
    match case {
        RunFailure::Conflict => connector.script().push(
            ScriptInvocation::Txn(original_elect.clone()),
            ScriptAction::BeforeTxn(Box::new(|model| {
                let pre = model_image(model);
                let lease = model.grant(15);
                assert_eq!((lease.id, lease.ttl), (101, 15));
                let spec = f6_election_spec(&pre, 1, 2, 101);
                let reply = model.txn(&spec).unwrap();
                assert!(reply.succeeded);
                assert_delta_image(
                    &pre,
                    &model_image(model),
                    &f6_election_writes(1, 2, 101),
                    &[],
                );
            })),
        ),
        RunFailure::SnapshotExpired => connector.script().push(
            ScriptInvocation::Range(meta_range.clone()),
            ScriptAction::CaptureRangeThen(Box::new(|model| {
                replace_schema_in_place(model, 1, "alpha", 1, &simple_schema_u64());
                model.compact(model.revision);
            })),
        ),
        RunFailure::Ambiguous => connector.script().push(
            ScriptInvocation::Txn(original_elect.clone()),
            ScriptAction::TxnApplyThenError,
        ),
        RunFailure::Unavailable => connector.script().push(
            ScriptInvocation::Connect(0),
            ScriptAction::ControlError(ControlError::Unavailable),
        ),
        RunFailure::Deadline => connector.script().push(
            ScriptInvocation::Range(meta_range),
            ScriptAction::Delay(
                start + Duration::from_secs(10),
                Box::new(ScriptAction::Delegate),
            ),
        ),
        RunFailure::LeaseUncertain => connector.script().push(
            ScriptInvocation::Renew(100),
            ScriptAction::ControlError(ControlError::LeaseUncertain),
        ),
        RunFailure::LeaseLost | RunFailure::NotLeader => {}
    }
    let invocations = connector.invocations().len();
    let connects = connect_invocations(&connector);
    let txns = txn_invocations(&connector);
    let grants = grant_invocations(&connector);
    let renews = count_invocations(&connector, |i| matches!(i, ScriptInvocation::Renew(_)));
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut run = Box::pin(coord.run(cancel.clone()));
    f6_poll_pending(run.as_mut()).await;
    let expected_first_connects = connects + usize::from(!matches!(case, RunFailure::LeaseLost));
    let expected_first_txns =
        txns + usize::from(matches!(case, RunFailure::Conflict | RunFailure::Ambiguous));
    let expected_first_grants =
        grants + usize::from(matches!(case, RunFailure::Conflict | RunFailure::Ambiguous));
    assert_eq!(connect_invocations(&connector), expected_first_connects);
    assert_eq!(txn_invocations(&connector), expected_first_txns);
    assert_eq!(grant_invocations(&connector), expected_first_grants);
    assert_eq!(
        count_invocations(&connector, |i| matches!(i, ScriptInvocation::Renew(_))),
        renews + usize::from(matches!(case, RunFailure::LeaseUncertain))
    );
    if matches!(case, RunFailure::LeaseLost) {
        assert_eq!(connector.invocations().len(), invocations);
    }
    if matches!(case, RunFailure::Deadline) {
        assert_eq!(model_image(&model.lock().unwrap()), before);
        assert_eq!(connector.drops(), 0);
        tokio::time::advance(Duration::from_secs(9)).await;
        f6_poll_pending(run.as_mut()).await;
        assert_eq!(connect_invocations(&connector), connects + 1);
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(grant_invocations(&connector), grants);
        assert_eq!(connector.drops(), 0);
        tokio::time::advance(Duration::from_secs(1)).await;
        f6_poll_pending(run.as_mut()).await;
        assert_eq!(tokio::time::Instant::now(), start + Duration::from_secs(10));
        assert_eq!(connector.drops(), 1);
    } else {
        assert_eq!(tokio::time::Instant::now(), start);
    }
    connector.script().assert_done();
    assert_eq!(connect_invocations(&connector), expected_first_connects);
    assert_eq!(txn_invocations(&connector), expected_first_txns);
    assert_eq!(grant_invocations(&connector), expected_first_grants);
    let first = model_image(&model.lock().unwrap());
    match case {
        RunFailure::Conflict => {
            let (spec, pre, external, reply) =
                connector.race_witness().expect("competing election");
            assert_eq!(spec, original_elect);
            assert_eq!(pre, before);
            assert_eq!(external, first);
            assert!(!reply.succeeded);
            assert_delta_image(&before, &first, &f6_election_writes(1, 2, 101), &[]);
        }
        RunFailure::SnapshotExpired => {
            assert_eq!(first, model_image(&compacted));
            assert_eq!(model.lock().unwrap().compact_floor, before.0 + 1);
        }
        RunFailure::Ambiguous => {
            assert_delta_image(&before, &first, &f6_election_writes(1, 1, 100), &[]);
        }
        _ => assert_eq!(first, before),
    }
    let first_invocations = connector.invocations().len();
    tokio::time::advance(Duration::from_millis(999)).await;
    f6_poll_pending(run.as_mut()).await;
    assert_eq!(connector.invocations().len(), first_invocations);
    tokio::time::advance(Duration::from_millis(1)).await;
    f6_poll_pending(run.as_mut()).await;
    assert_eq!(connect_invocations(&connector), expected_first_connects + 1);
    let next = model_image(&model.lock().unwrap());
    let acquire = match case {
        RunFailure::SnapshotExpired | RunFailure::Unavailable | RunFailure::Deadline => {
            Some((1, 100))
        }
        RunFailure::NotLeader => Some((2, 101)),
        _ => None,
    };
    if let Some((term, lease)) = acquire {
        assert_eq!(txn_invocations(&connector), expected_first_txns + 1);
        assert_eq!(grant_invocations(&connector), expected_first_grants + 1);
        assert_eq!(
            f4_last_spec(&connector),
            f6_election_spec(&first, term, 1, lease)
        );
        assert_delta_image(&first, &next, &f6_election_writes(term, 1, lease), &[]);
    } else {
        assert_eq!(txn_invocations(&connector), expected_first_txns);
        assert_eq!(grant_invocations(&connector), expected_first_grants);
        assert_eq!(next, first);
    }
    let after_next = connector.invocations().len();
    cancel.cancel();
    assert_eq!(run.as_mut().await, Ok(()));
    drop(run);
    tokio::time::advance(Duration::from_secs(20)).await;
    assert_eq!(connector.invocations().len(), after_next);
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), after_next);
    assert_eq!(model_image(&model.lock().unwrap()), next);
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_conflict() {
    verify_run_recovers(RunFailure::Conflict).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_snapshot_expired() {
    verify_run_recovers(RunFailure::SnapshotExpired).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_ambiguous_write() {
    verify_run_recovers(RunFailure::Ambiguous).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_unavailable() {
    verify_run_recovers(RunFailure::Unavailable).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_deadline() {
    verify_run_recovers(RunFailure::Deadline).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_lease_uncertain() {
    verify_run_recovers(RunFailure::LeaseUncertain).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_lease_lost() {
    verify_run_recovers(RunFailure::LeaseLost).await;
}

#[tokio::test(start_paused = true)]
async fn run_recovers_after_not_leader() {
    verify_run_recovers(RunFailure::NotLeader).await;
}

#[tokio::test(start_paused = true)]
async fn run_stops_after_wrong_cluster() {
    // Fatal identity failure stops the loop once.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let connects = count_invocations(&connector, |inv| {
        matches!(inv, ScriptInvocation::Connect(_))
    });
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
        .await
        .expect("fatal run terminates");
    assert_eq!(result.unwrap_err(), ControlError::WrongCluster);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(
            inv,
            ScriptInvocation::Connect(_)
        )),
        connects + 1,
        "fatal error does not reconnect"
    );
}

#[tokio::test(start_paused = true)]
async fn endpoint_rotation_and_deadlines() {
    // Bootstrap uses exactly endpoint 0 and never falls back in the same call.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(connector.connects(), vec![0]);
    assert!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .is_ok()
    );

    // Successful election on endpoint 0; transport failure rotates only the next op.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let connects = connector.connects();
    assert_eq!(*connects.last().unwrap(), 0);
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::Unavailable);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(*connector.connects().last().unwrap(), 1);
    // Permission failure is fatal for rotation: the next op stays on endpoint 1.
    let before = connector.connects().len();
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert_eq!(connector.connects().len(), before + 1);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(*connector.connects().last().unwrap(), 1);

    // Reader view rotates only on the next operation.
    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    assert_eq!(*connector.connects().last().unwrap(), 1);

    // Node TTL4 proof: accepted at 0.5s, expired at start+1s.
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
    let start = tokio::time::Instant::now();
    connector.script().push(
        ScriptInvocation::AnyRenew,
        ScriptAction::Delay(
            start + Duration::from_millis(500),
            Box::new(ScriptAction::RenewThenTtl(4)),
        ),
    );
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_millis(500)).await;
    let renews = count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_)));
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(
        count_invocations(&connector, |inv| matches!(inv, ScriptInvocation::Renew(_))),
        renews,
        "expired node proof is not renewed"
    );

    // Node TTL30 clamps to a 12s local proof.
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
    connector
        .script()
        .push(ScriptInvocation::AnyRenew, ScriptAction::RenewThenTtl(30));
    assert!(matches!(
        node.tick().await.unwrap(),
        NodeTick::Renewed { .. }
    ));
    tokio::time::advance(Duration::from_secs(12)).await;
    assert_eq!(node.tick().await.unwrap_err(), ControlError::LeaseLost);
}

#[tokio::test(start_paused = true)]
async fn cancellation_matrix() {
    // Poll into the exact pending operation and verify no later calls.
    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let before = model_image(&model.lock().unwrap());
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        ScriptAction::Pending,
    );
    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    let polls = connector.calls().len();
    let mut future = Box::pin(reader.view());
    f6_poll_pending(future.as_mut()).await;
    assert_eq!(connector.calls().len(), polls + 1);
    assert!(matches!(connector.calls().last(), Some(Call::Range)));
    connector.script().assert_done();
    drop(future);
    f6_dropped_image(&connector, &before).await;

    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let before = model_image(&model.lock().unwrap());
    connector
        .script()
        .push(ScriptInvocation::Grant(15), ScriptAction::Pending);
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let grants = grant_invocations(&connector);
    let mut future = Box::pin(coord.tick());
    f6_poll_pending(future.as_mut()).await;
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert!(matches!(connector.calls().last(), Some(Call::Grant(15))));
    connector.script().assert_done();
    drop(future);
    assert!(model.lock().unwrap().leases.is_empty());
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
    f6_dropped_image(&connector, &before).await;

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    let before = model_image(&connector.model.lock().unwrap());
    connector
        .script()
        .push(ScriptInvocation::Renew(100), ScriptAction::Pending);
    let mut future = Box::pin(coord.tick());
    f6_poll_pending(future.as_mut()).await;
    assert!(matches!(connector.calls().last(), Some(Call::Renew(100))));
    connector.script().assert_done();
    drop(future);
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
    f6_dropped_image(&connector, &before).await;

    for applied in [false, true] {
        let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap();
        let before = model_image(&connector.model.lock().unwrap());
        let writes = [(
            state_key(),
            qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
            0,
        )];
        let expected = f6_desired_spec(&before, &[1], &writes);
        connector.script().push(
            ScriptInvocation::Txn(expected.clone()),
            if applied {
                ScriptAction::TxnApplyThenPending
            } else {
                ScriptAction::Pending
            },
        );
        let txns = txn_invocations(&connector);
        let polls = connector.txn_calls();
        let mut future = Box::pin(coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining));
        f6_poll_pending(future.as_mut()).await;
        assert_eq!(txn_invocations(&connector), txns + 1);
        assert_eq!(connector.txn_calls(), polls + 1);
        assert_eq!(f4_last_spec(&connector), expected);
        connector.script().assert_done();
        drop(future);
        let after = model_image(&connector.model.lock().unwrap());
        if applied {
            assert_delta_image(&before, &after, &writes, &[]);
        } else {
            assert_eq!(after, before);
        }
        let n = connector.invocations().len();
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(connector.invocations().len(), n);
        f6_dropped_image(&connector, &after).await;
    }
    // Actual run cancellation in all three phases: pre-cancel, idle, and
    // pending renewal. Retain the same handle and verify proof loss.
    for phase in 0..3 {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
        );
        let before = model_image(&model.lock().unwrap());
        let start = connector.invocations().len();
        let cancel = tokio_util::sync::CancellationToken::new();
        if phase == 0 {
            cancel.cancel();
        } else if phase == 2 {
            connector
                .script()
                .push(ScriptInvocation::Renew(100), ScriptAction::Pending);
        }
        let mut run = Box::pin(coord.run(cancel.clone()));
        if phase != 0 {
            f6_poll_pending(run.as_mut()).await;
            assert!(
                connector.invocations()[start..]
                    .iter()
                    .any(|call| matches!(call, ScriptInvocation::Renew(100)))
            );
            cancel.cancel();
        }
        assert_eq!(run.as_mut().await, Ok(()));
        drop(run);
        connector.script().assert_done();
        if phase == 0 {
            assert_eq!(connector.invocations().len(), start);
        }
        assert_eq!(connector.drops(), usize::from(phase == 2));
        let stopped = connector.invocations().len();
        let polls = connector.calls().len();
        // Check the same handle immediately, before time could expire a
        // wrongly retained proof and make this assertion vacuous.
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(connector.invocations().len(), stopped);
        assert_eq!(connector.calls().len(), polls);
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(connector.invocations().len(), stopped);
        assert_eq!(connector.calls().len(), polls);
        assert_eq!(model_image(&model.lock().unwrap()), before);
    }
}

#[tokio::test(start_paused = true)]
async fn run_fatal_variants() {
    async fn expect_fatal(connector: FakeConnector, expected: ControlError) {
        let connects = connect_invocations(&connector);
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        let cancel = tokio_util::sync::CancellationToken::new();
        let result = tokio::time::timeout(Duration::from_secs(5), coord.run(cancel))
            .await
            .expect("fatal run terminates");
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!(
            connect_invocations(&connector),
            connects + 1,
            "fatal error does not reconnect"
        );
    }

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    expect_fatal(connector, ControlError::PermissionDenied).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    connector.script().push(
        ScriptInvocation::AnyConnect,
        ScriptAction::ControlError(ControlError::WrongCluster),
    );
    expect_fatal(connector, ControlError::WrongCluster).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.put_at(at, term_key(), vec![0u8; 10], 0);
    }
    expect_fatal(connector, ControlError::CorruptMetadata).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let mut term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
        term[4..6].copy_from_slice(&2u16.to_be_bytes());
        let term = resign(&term);
        raw.put_at(at, term_key(), term, 0);
    }
    expect_fatal(connector, ControlError::UnsupportedFormat).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: VERSION_CAP });
        raw.put_at(at, term_key(), term, 0);
        raw.data
            .get_mut(&term_key())
            .unwrap()
            .last_mut()
            .unwrap()
            .version = (VERSION_CAP + 1) as i64;
    }
    expect_fatal(connector, ControlError::LimitExceeded).await;

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, &term_key());
        raw.delete_at(at, &state_key());
    }
    expect_fatal(connector, ControlError::NotInitialized).await;
}

#[tokio::test(start_paused = true)]
async fn endpoint_reader_sequence() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model).with_endpoints(3);
    bootstrap(&connector).await;
    let base = connector.connects().len();
    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    assert!(reader.view().await.is_ok());
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(2),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    assert!(reader.view().await.is_ok());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        reader.view().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert!(reader.view().await.is_ok());
    assert_eq!(
        &connector.connects()[base..],
        &[0, 0, 0, 1, 1, 2, 2, 0, 0, 0]
    );
}

#[tokio::test(start_paused = true)]
async fn time_absolute_reads() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    let start = tokio::time::Instant::now();
    let bound = start + Duration::from_secs(10);
    for delay in [6u64, 11] {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::Delay(
                start + Duration::from_secs(delay),
                Box::new(ScriptAction::Delegate),
            ),
        );
    }
    // First read completes at +6s; the second crosses the same +10s bound.
    assert!(store.range(bound, spec.clone()).await.is_ok());
    assert_eq!(
        store.range(bound, spec.clone()).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(tokio::time::Instant::now(), bound);
    // Single read: +9s succeeds, +10s and +11s cannot succeed.
    let start = tokio::time::Instant::now();
    let bound = start + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::Delay(
            start + Duration::from_secs(9),
            Box::new(ScriptAction::Delegate),
        ),
    );
    assert!(store.range(bound, spec.clone()).await.is_ok());
    for (late, response) in [
        (10, ScriptAction::Delegate),
        (11, ScriptAction::KvFailure(KvFailure::PermissionDenied)),
    ] {
        let start = tokio::time::Instant::now();
        let bound = start + Duration::from_secs(10);
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::Delay(start + Duration::from_secs(late), Box::new(response)),
        );
        assert_eq!(
            store.range(bound, spec.clone()).await.unwrap_err(),
            ControlError::Deadline
        );
        assert_eq!(tokio::time::Instant::now(), bound);
    }
    connector.script().assert_done();
    let expired = tokio::time::Instant::now();
    let pre = model_image(&connector.model.lock().unwrap());
    let invokes = connector.invocations().len();
    let polls = connector.calls().len();
    let txn = f4_expected(
        f4_guard_mv(&pre, &state_key()),
        &[(
            state_key(),
            qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
            0,
        )],
        &[],
    );
    assert!(txn.validate().is_ok());
    assert_eq!(
        store.range(expired, spec).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.grant(expired).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.renew(expired, 100).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(
        store.submit(expired, txn, pre.0).await.unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(connector.invocations().len(), invokes);
    assert_eq!(connector.calls().len(), polls);
    assert_eq!(model_image(&connector.model.lock().unwrap()), pre);
}

#[tokio::test(start_paused = true)]
async fn time_refreshed_scheduler_proof() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap(),
        ChangeOutcome::Changed
    );
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    assert!(
        matches!(node.tick().await.unwrap(),NodeTick::Registered {incarnation} if incarnation.get()==1)
    );
    let before = model_image(&connector.model.lock().unwrap());
    let expected = f4_expected(
        [
            f4_guard_mv(&before, &meta_key()),
            f4_guard_mv(&before, &term_key()),
            f4_guard_mv(&before, &state_key()),
            f4_guard_mv_lease(&before, &leader_key()),
            f4_guard_mod(&before, &epoch_key(NodeId::new(1).unwrap())),
            f4_guard_live(&before, &live_key(NodeId::new(1).unwrap())),
        ]
        .concat(),
        &[(
            state_key(),
            qctl(
                2,
                NATIVE,
                &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
    );
    let start = tokio::time::Instant::now();
    let d = start + Duration::from_secs(1);
    connector
        .script()
        .push(ScriptInvocation::Renew(100), ScriptAction::RenewThenTtl(4));
    connector.script().push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::TxnApplyThenDelay(d),
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(tokio::time::Instant::now(), d);
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(f4_last_spec(&connector), expected);
    assert_delta_image(
        &before,
        &model_image(&connector.model.lock().unwrap()),
        &[(
            state_key(),
            qctl(
                2,
                NATIVE,
                &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
    );
    connector.script().assert_done();
    let n = connector.invocations().len();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(connector.invocations().len(), n);
}

#[tokio::test(start_paused = true)]
async fn endpoint_node_and_coordinator() {
    // Node: renew failure rotates only the next operation; old proof is not
    // re-adopted; a fresh incarnation registers after expiry.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone()).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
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
    let base = connector.connects().len();
    for fail_index in [0usize, 1, 2] {
        connector.script().push(
            ScriptInvocation::Connect(fail_index),
            ScriptAction::ControlError(ControlError::Unavailable),
        );
        assert_eq!(node.tick().await.unwrap_err(), ControlError::Unavailable);
        assert!(matches!(node.tick().await.unwrap(), NodeTick::Busy));
    }
    let lease = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    assert!(matches!(
        fresh.tick().await.unwrap(),
        NodeTick::Registered { incarnation } if incarnation.get() == 2
    ));
    assert_eq!(&connector.connects()[base..], &[0, 1, 1, 2, 2, 0, 0]);

    // Coordinator: rotation on transport, no rotation on permission, then a
    // new term after actual expiry.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone()).with_endpoints(3);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 1
    ));
    let base = connector.connects().len();
    for fail_index in [0usize, 1, 2] {
        connector.script().push(
            ScriptInvocation::Connect(fail_index),
            ScriptAction::ControlError(ControlError::Unavailable),
        );
        assert_eq!(coord.tick().await.unwrap_err(), ControlError::Unavailable);
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Standby
        ));
    }
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    let lease = model.lock().unwrap().current(&leader_key()).unwrap().lease;
    model.lock().unwrap().expire(lease);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 2
    ));
    assert_eq!(&connector.connects()[base..], &[0, 1, 1, 2, 2, 0, 0, 0, 0]);
}

#[test]
fn endpoints_structural() {
    const CERT: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    const KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";
    let cid = crate::catalog::ClusterId::from_bytes([0x21; 16]).unwrap();
    let mk_url = |url: String, cid: crate::catalog::ClusterId, native: u64| {
        crate::catalog::EtcdCatalogConfig::new(
            url,
            crate::rpc::tls::ClientTlsMaterial::new(
                CERT.to_vec(),
                KEY.to_vec(),
                CERT.to_vec(),
                "localhost",
            )
            .unwrap(),
            cid,
            native,
        )
        .unwrap()
    };
    let mk = |port: u16, cid: crate::catalog::ClusterId, native: u64| {
        mk_url(format!("https://127.0.0.1:{port}"), cid, native)
    };
    use super::super::etcd::ControlEndpoints;
    assert_eq!(
        ControlEndpoints::new(Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk(22379, cid, 1),
            mk(32379, cid, 1),
            mk(42379, cid, 1),
        ])
        .unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk_url("https://127.0.0.1:12379/".to_owned(), cid, 1),
        ])
        .unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        ControlEndpoints::new(vec![
            mk(12379, cid, 1),
            mk(
                22379,
                crate::catalog::ClusterId::from_bytes([0x22; 16]).unwrap(),
                1
            ),
        ])
        .unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        ControlEndpoints::new(vec![mk(12379, cid, 1), mk(22379, cid, 2)]).unwrap_err(),
        ControlError::WrongCluster
    );
    for count in [1, 3] {
        let configs = [12379, 22379, 32379]
            .into_iter()
            .take(count)
            .map(|port| mk(port, cid, 1))
            .collect();
        let endpoints = ControlEndpoints::new(configs).unwrap();
        assert_eq!(endpoints.len(), count);
        assert_eq!(endpoints.cluster_id(), cid);
        assert_eq!(endpoints.native_id(), 1);
        let debug = format!("{endpoints:?}");
        for sentinel in ["127.0.0.1", "12379", "MIIB", "PRIVATE KEY", "CERTIFICATE"] {
            assert!(!debug.contains(sentinel), "{debug}");
        }
    }
}
