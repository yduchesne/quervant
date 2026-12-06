//! Control-plane election tests.

use super::*;

#[tokio::test]
async fn explicit_control_bootstrap() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());

    // Reader view is NotInitialized before bootstrap.
    let store_backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(store_backend, cid(), NATIVE);
    assert_eq!(
        store.snapshot(deadline(), None, None).await.unwrap_err(),
        ControlError::NotInitialized
    );

    bootstrap(&connector).await;
    {
        let raw = model.lock().unwrap();
        let term = raw.current(b"/quervant/v1/control/term").unwrap();
        let state = raw.current(b"/quervant/v1/control/state").unwrap();
        assert_eq!(term.value, hex(TERM0));
        assert_eq!(state.value, hex(STATE0));
        assert_eq!(term.version, 1);
        assert_eq!(state.version, 1);
        assert_eq!(term.lease, 0);
    }

    // Repeated bootstrap is AlreadyInitialized and writes nothing.
    let before = connector.txn_calls();
    let err = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.bootstrap(deadline()).await.unwrap_err()
    };
    assert_eq!(err, ControlError::AlreadyInitialized);
    assert_eq!(connector.txn_calls(), before);
}

#[tokio::test]
async fn bootstrap_requires_valid_d02() {
    let model = Arc::new(Mutex::new(Model::new()));
    let connector = FakeConnector::new(model);
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.bootstrap(deadline()).await.unwrap_err(),
        ControlError::NotInitialized
    );
    assert_eq!(connector.txn_calls(), 0);
}

#[tokio::test]
async fn exact_election_and_standby() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;

    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut b = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let first = a.tick().await.unwrap();
    assert!(matches!(first, CoordinatorTick::Acquired { term } if term.get() == 1));
    let second = b.tick().await.unwrap();
    assert_eq!(second, CoordinatorTick::Standby);
    // A live election grants exactly one lease and one term-increment txn.
    let grants = connector
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Grant(_)))
        .count();
    assert_eq!(grants, 1);
    let stable = a.tick().await.unwrap();
    assert!(matches!(stable, CoordinatorTick::Stable { term } if term.get() == 1));
}

#[tokio::test]
async fn stale_leader_fence_and_term_exhaustion() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    a.tick().await.unwrap();
    // Expire the leader lease: the live key is deleted at a new revision.
    {
        let mut raw = model.lock().unwrap();
        raw.expire(100);
    }
    // A's fresh active tick must not renew or write desired state.
    let before = connector.txn_calls();
    let err = a.tick().await.unwrap_err();
    assert!(matches!(
        err,
        ControlError::NotLeader | ControlError::LeaseLost
    ));
    assert_eq!(connector.txn_calls(), before);
}

#[tokio::test]
async fn leader_lease_and_ambiguous_election() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());

    for (fault, expected) in [
        (GrantFault::Error, ControlError::Unavailable),
        (GrantFault::WrongNative, ControlError::WrongCluster),
        (GrantFault::ZeroId, ControlError::LeaseUncertain),
        (GrantFault::BadTtl, ControlError::LeaseUncertain),
    ] {
        connector.set_faults(Faults {
            grant: Some(fault),
            ..Faults::default()
        });
        assert_eq!(coord.tick().await.unwrap_err(), expected);
        assert!(
            model
                .lock()
                .unwrap()
                .current(b"/quervant/v1/control/leader")
                .is_none(),
            "no leader key is attached on a failed grant"
        );
    }

    // Applied-then-lost election: the durable election exists but is ambiguous.
    connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    assert_eq!(
        coord.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert!(
        model
            .lock()
            .unwrap()
            .current(b"/quervant/v1/control/leader")
            .is_some()
    );
    // A fresh tick observes the committed leader and never re-adopts it.
    connector.set_faults(Faults::default());
    assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
    // After expiry a strictly higher term is elected.
    let lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    model.lock().unwrap().expire(lease);
    let acquired = coord.tick().await.unwrap();
    assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() >= 2));
    // An invalid submitted reply is never a success.
    let current_lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    model.lock().unwrap().expire(current_lease);
    let mut coord2 = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(3).unwrap());
    connector.set_faults(Faults {
        txn: Some(TxnFault::ZeroRevision),
        ..Faults::default()
    });
    assert_eq!(
        coord2.tick().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    connector.set_faults(Faults::default());
}

#[tokio::test]
async fn resign_and_cancellation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let after_bootstrap = connector.txn_calls();
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    let term_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/term")
        .unwrap()
        .clone();
    let state_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .clone();
    let lease = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/leader")
        .unwrap()
        .lease;
    assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
    {
        let raw = model.lock().unwrap();
        assert!(raw.current(b"/quervant/v1/control/leader").is_none());
        assert_eq!(
            raw.current(b"/quervant/v1/control/term")
                .unwrap()
                .mod_revision,
            term_before.mod_revision
        );
        assert_eq!(
            raw.current(b"/quervant/v1/control/state")
                .unwrap()
                .mod_revision,
            state_before.mod_revision
        );
        assert!(
            raw.leases.get(&lease).is_some_and(|lease| lease.alive),
            "no revoke"
        );
    }
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
    assert_eq!(
        connector.txn_calls() - after_bootstrap,
        2,
        "one election and one resignation"
    );

    // Cancelling an in-flight submitted transaction drops its proof exactly once.
    let (model2, _seed2) = model_with_catalog(1);
    let connector2 = FakeConnector::new(model2);
    bootstrap(&connector2).await;
    let after_bootstrap = connector2.txn_calls();
    connector2.set_faults(Faults {
        txn: Some(TxnFault::Pending),
        ..Faults::default()
    });
    let coord2 = CoordinatorDriver::new(connector2.clone(), CoordinatorId::new(2).unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    let handle = tokio::spawn({
        let cancel = cancel.clone();
        let mut coord2 = coord2;
        async move { coord2.run(cancel).await }
    });
    // Wait until the in-flight transaction has actually been submitted.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while connector2.txn_calls() == after_bootstrap {
        assert!(
            tokio::time::Instant::now() < deadline,
            "txn never submitted"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(connector2.drops(), 0, "pending future is not dropped early");
    cancel.cancel();
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("run join")
        .expect("run task");
    assert!(joined.is_ok());
    assert_eq!(
        connector2.drops(),
        1,
        "pending txn future dropped exactly once"
    );
    let calls = connector2.calls().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        connector2.calls().len(),
        calls,
        "no detached retry after cancel"
    );
}

#[tokio::test(start_paused = true)]
async fn sticky_connect_and_bootstrap() {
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
    assert_eq!(connector.connects(), vec![0], "no same-operation fallback");
    assert_eq!(connect_invocations(&connector), 1);
    assert_eq!(txn_invocations(&connector), 0);
    assert!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .is_ok()
    );

    let mut reader = super::super::driver::ControlDriver::new(connector.clone());
    connector.script().push(
        ScriptInvocation::Connect(0),
        ScriptAction::ControlError(ControlError::Unavailable),
    );
    assert_eq!(reader.view().await.unwrap_err(), ControlError::Unavailable);
    let before = connector.connects();
    assert_eq!(*before.last().unwrap(), 0);
    assert!(reader.view().await.is_ok());
    let after = connector.connects();
    assert_eq!(*after.last().unwrap(), 1, "next operation rotates");
    assert_eq!(after.len(), before.len() + 1, "no same-operation fallback");

    // Wrong cluster / permission never rotate.
    let before = connector.connects().len();
    connector.script().push(
        ScriptInvocation::Connect(1),
        ScriptAction::ControlError(ControlError::PermissionDenied),
    );
    assert_eq!(
        reader.view().await.unwrap_err(),
        ControlError::PermissionDenied
    );
    assert_eq!(connector.connects().len(), before + 1);
    assert_eq!(*connector.connects().last().unwrap(), 1);
    assert!(reader.view().await.is_ok());
    assert_eq!(
        *connector.connects().last().unwrap(),
        1,
        "fatal error does not rotate"
    );
}

async fn verify_bootstrap_presend(fault: KvFailure, expected: ControlError) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        ScriptAction::KvFailure(fault),
    );
    assert_eq!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .unwrap_err(),
        expected
    );
    assert_eq!(txn_invocations(&connector), 0);
    assert_eq!(connector.txn_calls(), 0);
    assert_eq!(grant_invocations(&connector), 0);
    assert_eq!(model_image(&model.lock().unwrap()), before);
    connector.script().assert_done();
}

#[tokio::test(start_paused = true)]
async fn bootstrap_presend_permission_denied() {
    verify_bootstrap_presend(KvFailure::PermissionDenied, ControlError::PermissionDenied).await;
}

#[tokio::test(start_paused = true)]
async fn bootstrap_presend_unavailable() {
    verify_bootstrap_presend(KvFailure::Unavailable, ControlError::Unavailable).await;
}

#[tokio::test(start_paused = true)]
async fn bootstrap_presend_compaction() {
    verify_bootstrap_presend(KvFailure::Compacted, ControlError::SnapshotExpired).await;
}

#[tokio::test(start_paused = true)]
async fn bootstrap_presend_deadline() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    let d = deadline();
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        ScriptAction::Delay(d, Box::new(ScriptAction::Delegate)),
    );
    assert_eq!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .unwrap_err(),
        ControlError::Deadline
    );
    assert_eq!(tokio::time::Instant::now(), d);
    assert_eq!(txn_invocations(&connector), 0);
    assert_eq!(connector.txn_calls(), 0);
    assert_eq!(grant_invocations(&connector), 0);
    assert_eq!(model_image(&model.lock().unwrap()), before);
    connector.script().assert_done();
}

async fn verify_bootstrap_confirmation_failure(late: bool) {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    let writes = [
        (term_key(), qctl(1, NATIVE, &f4_u64b(0)), 0),
        (state_key(), qctl(2, NATIVE, &[0; 18]), 0),
    ];
    let expected = f4_expected(
        [
            f4_guard_mv(&before, &meta_key()),
            vec![ControlCompare::PrefixVersionZero(
                b"/quervant/v1/control/".to_vec(),
            )],
        ]
        .concat(),
        &writes,
        &[],
    );
    let d = deadline();
    connector.script().push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::Delegate,
    );
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
        if late {
            ScriptAction::Delay(d, Box::new(ScriptAction::Delegate))
        } else {
            ScriptAction::KvFailure(KvFailure::PermissionDenied)
        },
    );
    assert_eq!(
        super::super::driver::bootstrap_with(&connector)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    if late {
        assert_eq!(tokio::time::Instant::now(), d);
    }
    assert_eq!(txn_invocations(&connector), 1);
    assert_eq!(connector.txn_calls(), 1);
    assert_eq!(grant_invocations(&connector), 0);
    assert_eq!(f4_last_spec(&connector), expected);
    let after = model_image(&model.lock().unwrap());
    assert_delta_image(&before, &after, &writes, &[]);
    connector.script().assert_done();
    assert!(snapshot_of(&connector, None, None).await.is_ok());
    assert_eq!(model_image(&model.lock().unwrap()), after);
    assert_eq!(txn_invocations(&connector), 1);
}

#[tokio::test(start_paused = true)]
async fn bootstrap_committed_but_confirmation_denied() {
    verify_bootstrap_confirmation_failure(false).await;
}

#[tokio::test(start_paused = true)]
async fn bootstrap_committed_but_confirmation_late() {
    verify_bootstrap_confirmation_failure(true).await;
}
