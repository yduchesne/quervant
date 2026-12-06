//! Individually runnable command and reply outcome cases. Each owns a fresh MVCC model.

use super::*;

#[derive(Clone, Copy, Debug)]
enum Cmd {
    Bootstrap,
    Elect,
    Configure,
    Manage,
    Scheduler,
    SetMode,
    Resign,
    Register,
    Report,
    Leave,
}
#[derive(Clone, Copy, Debug)]
enum Outcome {
    Delegate,
    FalseAtR,
    ErrorAfterInvoke,
    ApplyThenError,
    ApplyThenAtDeadline,
    FalseAtRPlus1,
    FalseAtRMinus1,
    TrueAtR,
    TrueAtRMinus1,
    ForeignNative,
    ZeroNative,
    ZeroRevision,
    InvalidResponse,
    PermissionDenied,
    DeadlineAfterInvoke,
    LateFalseAtDeadline,
    DelegateAtDMinus1,
}

async fn verify(cmd: Cmd, outcome: Outcome) {
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let mut coord =
        CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let request = || {
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(4).unwrap(),
            Incarnation::new(1).unwrap(),
            ReaderReport::Bootstrapping,
        )
        .unwrap()
    };
    let image = || model_image(&model.lock().unwrap());
    let lease_image = || {
        let m = model.lock().unwrap();
        (
            m.next_lease,
            m.leases
                .iter()
                .map(|(&id, lease)| (id, lease.alive, lease.ttl))
                .collect::<Vec<_>>(),
        )
    };
    let seed_image = image();
    assert_eq!(seed_image.0, 2);
    assert_eq!(lease_image(), (100, vec![]));
    if !matches!(cmd, Cmd::Bootstrap) {
        assert_eq!(super::super::driver::bootstrap_with(&connector).await, Ok(()));
        assert_delta_image(
            &seed_image,
            &image(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                (skey.clone(), qctl(2, NATIVE, &[0; 18]), 0),
            ],
            &[],
        );
    }
    if !matches!(cmd, Cmd::Bootstrap | Cmd::Elect) {
        let pre = image();
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
        );
        assert_delta_image(
            &pre,
            &image(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                (
                    lkey.clone(),
                    qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                    100,
                ),
            ],
            &[],
        );
    }
    if matches!(
        cmd,
        Cmd::Manage
            | Cmd::Scheduler
            | Cmd::SetMode
            | Cmd::Register
            | Cmd::Report
            | Cmd::Leave
    ) {
        let pre = image();
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        assert_delta_image(
            &pre,
            &image(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                0,
            )],
            &[],
        );
    }
    if matches!(cmd, Cmd::Scheduler | Cmd::Report) {
        let pre = image();
        assert_eq!(
            coord.manage_index(id1(), policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
        assert_delta_image(
            &pre,
            &image(),
            &[(
                skey.clone(),
                qctl(
                    2,
                    NATIVE,
                    &f4_state_tail(2, 1, 1, Some(f4_managed_tail(None, &[]))),
                ),
                0,
            )],
            &[],
        );
    }
    if matches!(cmd, Cmd::Scheduler | Cmd::Report | Cmd::Leave) {
        let pre = image();
        assert!(
            matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
        );
        assert_delta_image(
            &pre,
            &image(),
            &[
                (
                    ekey.clone(),
                    qctl(
                        4,
                        NATIVE,
                        &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                    ),
                    0,
                ),
                (
                    vkey.clone(),
                    qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                    101,
                ),
            ],
            &[],
        );
    }
    if matches!(cmd, Cmd::Report) {
        for (seq, readers) in [(3, vec![]), (4, vec![(1, 1, 4, 1)])] {
            let pre = image();
            assert!(
                matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { term, state_revision } if term.get() == 1 && state_revision.get() == seq)
            );
            assert_delta_image(
                &pre,
                &image(),
                &[(
                    skey.clone(),
                    qctl(
                        2,
                        NATIVE,
                        &f4_state_tail(
                            seq,
                            1,
                            1,
                            Some(f4_managed_tail(Some((1, 1, 3)), &readers)),
                        ),
                    ),
                    0,
                )],
                &[],
            );
        }
    }
    let before = image();
    let expected_r = match cmd {
        Cmd::Bootstrap => 2,
        Cmd::Elect => 3,
        Cmd::Configure | Cmd::Resign => 4,
        Cmd::Manage | Cmd::Register | Cmd::SetMode => 5,
        Cmd::Leave => 6,
        Cmd::Scheduler => 7,
        Cmd::Report => 9,
    };
    assert_eq!(before.0, expected_r);
    let before_leases = lease_image();
    let expected_leases = match cmd {
        Cmd::Bootstrap | Cmd::Elect => (100, vec![]),
        Cmd::Scheduler | Cmd::Report | Cmd::Leave => {
            (102, vec![(100, true, 15), (101, true, 15)])
        }
        _ => (101, vec![(100, true, 15)]),
    };
    assert_eq!(before_leases, expected_leases);
    let g = |key: &[u8]| f4_guard_mv(&before, key);
    let gl = |key: &[u8]| f4_guard_mv_lease(&before, key);
    let gm = |key: &[u8]| f4_guard_mod(&before, key);
    let gv = |key: &[u8]| f4_guard_live(&before, key);
    let gvf = |key: &[u8]| f4_guard_live_full(&before, key);
    let expected = match cmd {
        Cmd::Bootstrap => f4_expected(
            [
                g(&mkey),
                vec![ControlCompare::PrefixVersionZero(
                    b"/quervant/v1/control/".to_vec(),
                )],
            ]
            .concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                (skey.clone(), qctl(2, NATIVE, &[0; 18]), 0),
            ],
            &[],
        ),
        Cmd::Elect => f4_expected(
            [g(&mkey), g(&tkey), g(&skey), gl(&lkey)].concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                (
                    lkey.clone(),
                    qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                    100,
                ),
            ],
            &[],
        ),
        Cmd::Configure => f4_expected(
            [
                g(&mkey),
                g(&tkey),
                g(&skey),
                gl(&lkey),
                gm(&ekey),
                gv(&vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                0,
            )],
            &[],
        ),
        Cmd::Manage => f4_expected(
            [
                g(&mkey),
                g(&tkey),
                g(&skey),
                gl(&lkey),
                gm(&ekey),
                gv(&vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(
                    2,
                    NATIVE,
                    &f4_state_tail(2, 1, 1, Some(f4_managed_tail(None, &[]))),
                ),
                0,
            )],
            &[],
        ),
        Cmd::Scheduler => f4_expected(
            [
                g(&mkey),
                g(&tkey),
                g(&skey),
                gl(&lkey),
                gm(&ekey),
                gv(&vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(
                    2,
                    NATIVE,
                    &f4_state_tail(3, 1, 1, Some(f4_managed_tail(Some((1, 1, 3)), &[]))),
                ),
                0,
            )],
            &[],
        ),
        Cmd::SetMode => f4_expected(
            [
                g(&mkey),
                g(&tkey),
                g(&skey),
                gl(&lkey),
                gm(&ekey),
                gv(&vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
                0,
            )],
            &[],
        ),
        Cmd::Resign => f4_expected(
            [g(&mkey), g(&tkey), g(&skey), gl(&lkey)].concat(),
            &[],
            std::slice::from_ref(&lkey),
        ),
        Cmd::Register => f4_expected(
            [g(&mkey), g(&skey), gm(&ekey), gv(&vkey)].concat(),
            &[
                (
                    ekey.clone(),
                    qctl(
                        4,
                        NATIVE,
                        &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                    ),
                    0,
                ),
                (
                    vkey.clone(),
                    qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                    101,
                ),
            ],
            &[],
        ),
        Cmd::Report => f4_expected(
            [g(&mkey), g(&skey), gm(&ekey), gvf(&vkey)].concat(),
            &[(
                vkey.clone(),
                qctl(5, NATIVE, &f4_live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
                101,
            )],
            &[],
        ),
        Cmd::Leave => f4_expected(
            [g(&mkey), g(&skey), gm(&ekey), gvf(&vkey)].concat(),
            &[],
            std::slice::from_ref(&vkey),
        ),
    };
    let start = tokio::time::Instant::now();
    let r = before.0;
    let tx = |native_cluster_id, revision, succeeded| {
        ScriptAction::TxnReply(TxnReply {
            native_cluster_id,
            revision,
            succeeded,
        })
    };
    let action = match outcome {
        Outcome::Delegate => ScriptAction::Delegate,
        Outcome::FalseAtR => tx(NATIVE, r, false),
        Outcome::ErrorAfterInvoke => ScriptAction::KvFailure(KvFailure::Unavailable),
        Outcome::ApplyThenError => ScriptAction::TxnApplyThenError,
        Outcome::ApplyThenAtDeadline => {
            ScriptAction::TxnApplyThenDelay(start + Duration::from_secs(10))
        }
        Outcome::FalseAtRPlus1 => tx(NATIVE, r + 1, false),
        Outcome::FalseAtRMinus1 => tx(NATIVE, r - 1, false),
        Outcome::TrueAtR => tx(NATIVE, r, true),
        Outcome::TrueAtRMinus1 => tx(NATIVE, r - 1, true),
        Outcome::ForeignNative => tx(NATIVE ^ 1, r + 1, true),
        Outcome::ZeroNative => tx(0, r + 1, true),
        Outcome::ZeroRevision => tx(NATIVE, 0, true),
        Outcome::InvalidResponse => ScriptAction::KvFailure(KvFailure::InvalidResponse),
        Outcome::PermissionDenied => ScriptAction::KvFailure(KvFailure::PermissionDenied),
        Outcome::DeadlineAfterInvoke => ScriptAction::KvFailure(KvFailure::Deadline),
        Outcome::LateFalseAtDeadline => ScriptAction::Delay(
            start + Duration::from_secs(10),
            Box::new(tx(NATIVE, r, false)),
        ),
        Outcome::DelegateAtDMinus1 => ScriptAction::Delay(
            start + Duration::from_millis(9_999),
            Box::new(ScriptAction::Delegate),
        ),
    };
    connector
        .script()
        .push(ScriptInvocation::Txn(expected.clone()), action);
    let inv_start = connector.invocations().len();
    let poll_start = connector.calls().len();
    let txns = txn_invocations(&connector);
    let changed = |value| assert_eq!(value, ChangeOutcome::Changed);
    let result: ControlResult<()> = match cmd {
        Cmd::Bootstrap => super::super::driver::bootstrap_with(&connector).await,
        Cmd::Elect => coord.tick().await.map(|v| assert!(matches!(v, CoordinatorTick::Acquired {term} if term.get() == 1))),
        Cmd::Configure => coord.configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1)).await.map(changed),
        Cmd::Manage => coord.manage_index(id1(), policy_one()).await.map(changed),
        Cmd::Scheduler => coord.tick().await.map(|v| assert!(matches!(v, CoordinatorTick::Changed {term,state_revision} if term.get()==1 && state_revision.get()==3))),
        Cmd::SetMode => coord.set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining).await.map(changed),
        Cmd::Resign => coord.resign().await.map(changed),
        Cmd::Register => node.tick().await.map(|v| assert!(matches!(v, NodeTick::Registered {incarnation} if incarnation.get()==1))),
        Cmd::Report => node.report(request()).await.map(changed),
        Cmd::Leave => node.leave().await.map(changed),
    };
    let success = matches!(outcome, Outcome::Delegate | Outcome::DelegateAtDMinus1);
    let conflict = matches!(outcome, Outcome::FalseAtR | Outcome::FalseAtRPlus1);
    let ambiguous = !success && !conflict;
    let applied = success
        || matches!(
            outcome,
            Outcome::ApplyThenError | Outcome::ApplyThenAtDeadline
        );
    if success {
        assert_eq!(result, Ok(()), "{cmd:?} {outcome:?}");
    } else if conflict {
        assert_eq!(result.unwrap_err(), ControlError::Conflict);
    } else {
        assert_eq!(result.unwrap_err(), ControlError::AmbiguousWrite);
    }
    if matches!(outcome, Outcome::DelegateAtDMinus1) {
        assert_eq!(
            tokio::time::Instant::now(),
            start + Duration::from_millis(9_999)
        );
    }
    if matches!(
        outcome,
        Outcome::ApplyThenAtDeadline | Outcome::LateFalseAtDeadline
    ) {
        assert_eq!(tokio::time::Instant::now(), start + Duration::from_secs(10));
    }
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(f4_last_spec(&connector), expected);
    let invocations = connector.invocations();
    let calls = connector.calls();
    let target_inv = &invocations[inv_start..];
    let target_calls = &calls[poll_start..];
    assert_eq!(
        target_inv
            .iter()
            .filter_map(|i| if let ScriptInvocation::Txn(spec) = i {
                Some(spec)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        vec![&expected]
    );
    assert_eq!(
        target_calls
            .iter()
            .filter_map(|i| if let Call::Txn(spec) = i {
                Some(spec)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        vec![&expected]
    );
    let mut expected_after_leases = before_leases.clone();
    let grants = match cmd {
        Cmd::Elect => vec![15],
        Cmd::Register => vec![15],
        _ => vec![],
    };
    let renews = if matches!(cmd, Cmd::Scheduler) {
        vec![100]
    } else {
        vec![]
    };
    assert_eq!(
        target_inv
            .iter()
            .filter_map(|i| if let ScriptInvocation::Grant(ttl) = i {
                Some(*ttl)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        grants
    );
    assert_eq!(
        target_calls
            .iter()
            .filter_map(|i| if let Call::Grant(ttl) = i {
                Some(*ttl)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        grants
    );
    assert_eq!(
        target_inv
            .iter()
            .filter_map(|i| if let ScriptInvocation::Renew(id) = i {
                Some(*id)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        renews
    );
    assert_eq!(
        target_calls
            .iter()
            .filter_map(|i| if let Call::Renew(id) = i {
                Some(*id)
            } else {
                None
            })
            .collect::<Vec<_>>(),
        renews
    );
    if !grants.is_empty() {
        expected_after_leases
            .1
            .push((expected_after_leases.0, true, 15));
        expected_after_leases.0 += 1;
    }
    assert_eq!(lease_image(), expected_after_leases);
    let after = model_image(&model.lock().unwrap());
    if applied {
        let mut writes = Vec::new();
        let mut deletes = Vec::new();
        for write in &expected.writes {
            match write {
                ControlWrite::Put { key, value, lease } => {
                    writes.push((key.clone(), value.clone(), lease.unwrap_or(0)));
                }
                ControlWrite::DeleteExact(key) => deletes.push(key.clone()),
            }
        }
        assert_delta_image(&before, &after, &writes, &deletes);
    } else {
        assert_eq!(after, before);
    }
    connector.script().assert_done();
    // The next deliberate operation proves local ownership disposition;
    // it is separate from the exactly-one-transaction target.
    let n = connector.invocations().len();
    match cmd {
        Cmd::Bootstrap => {
            let snapshot = snapshot_of(&connector, None, None).await;
            if applied {
                assert!(snapshot.is_ok());
            } else {
                assert_eq!(snapshot.unwrap_err(), ControlError::NotInitialized);
            }
            assert_eq!(image(), after);
        }
        Cmd::Elect => {
            if success {
                assert!(
                    matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable {term} if term.get()==1)
                );
            } else if applied {
                assert_eq!(coord.tick().await.unwrap(), CoordinatorTick::Standby);
            } else {
                assert_eq!(
                    coord
                        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                        .await
                        .unwrap_err(),
                    ControlError::NotLeader
                );
                assert_eq!(connector.invocations().len(), n);
            }
            assert_eq!(image(), after);
            assert_eq!(lease_image(), expected_after_leases);
        }
        Cmd::Register => {
            if success {
                assert!(
                    matches!(node.tick().await.unwrap(), NodeTick::Renewed {incarnation} if incarnation.get()==1)
                );
            } else if applied {
                assert_eq!(node.tick().await.unwrap(), NodeTick::Busy);
            } else {
                assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
                assert_eq!(connector.invocations().len(), n);
            }
            assert_eq!(image(), after);
            assert_eq!(lease_image(), expected_after_leases);
        }
        Cmd::Resign => {
            assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
            assert_eq!(connector.invocations().len(), n);
            assert_eq!(image(), after);
        }
        Cmd::Leave => {
            assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
            assert_eq!(connector.invocations().len(), n);
            assert_eq!(image(), after);
        }
        Cmd::Report => {
            if ambiguous {
                assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
                assert_eq!(connector.invocations().len(), n);
                assert_eq!(image(), after);
            } else if success {
                assert_eq!(
                    node.report(request()).await.unwrap(),
                    ChangeOutcome::Unchanged
                );
                assert_eq!(image(), after);
            } else {
                assert_eq!(
                    node.report(request()).await.unwrap(),
                    ChangeOutcome::Changed
                );
                assert_eq!(f4_last_spec(&connector), expected);
            }
            assert_eq!(lease_image(), expected_after_leases);
        }
        _ => {
            if ambiguous {
                assert_eq!(
                    coord
                        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                        .await
                        .unwrap_err(),
                    ControlError::NotLeader
                );
                assert_eq!(connector.invocations().len(), n);
                assert_eq!(image(), after);
            } else if conflict {
                match cmd {
                    Cmd::Configure => assert_eq!(
                        coord
                            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                            .await
                            .unwrap(),
                        ChangeOutcome::Changed
                    ),
                    Cmd::Manage => assert_eq!(
                        coord.manage_index(id1(), policy_one()).await.unwrap(),
                        ChangeOutcome::Changed
                    ),
                    Cmd::SetMode => assert_eq!(
                        coord
                            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
                            .await
                            .unwrap(),
                        ChangeOutcome::Changed
                    ),
                    Cmd::Scheduler => assert!(
                        matches!(coord.tick().await.unwrap(),CoordinatorTick::Changed {term,state_revision} if term.get()==1 && state_revision.get()==3)
                    ),
                    _ => unreachable!(),
                }
                assert_eq!(f4_last_spec(&connector), expected);
            } else {
                assert_eq!(
                    coord
                        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                        .await
                        .unwrap(),
                    ChangeOutcome::Unchanged
                );
                assert_eq!(image(), after);
            }
            assert_eq!(lease_image(), expected_after_leases);
        }
    }
    assert_eq!(
        grant_invocations(&connector),
        invocations
            .iter()
            .filter(|i| matches!(i, ScriptInvocation::Grant(_)))
            .count()
    );
}

macro_rules! cases {
    ($($name:ident: $cmd:ident, $outcome:ident;)*) => {
        $(
            #[tokio::test(start_paused = true)]
            async fn $name() {
                verify(Cmd::$cmd, Outcome::$outcome).await;
            }
        )*
    };
}

cases! {
    bootstrap_delegate: Bootstrap, Delegate;
    bootstrap_false_at_r: Bootstrap, FalseAtR;
    bootstrap_error_after_invoke: Bootstrap, ErrorAfterInvoke;
    bootstrap_apply_then_error: Bootstrap, ApplyThenError;
    bootstrap_apply_then_at_deadline: Bootstrap, ApplyThenAtDeadline;
    elect_delegate: Elect, Delegate;
    elect_false_at_r: Elect, FalseAtR;
    elect_error_after_invoke: Elect, ErrorAfterInvoke;
    elect_apply_then_error: Elect, ApplyThenError;
    elect_apply_then_at_deadline: Elect, ApplyThenAtDeadline;
    configure_delegate: Configure, Delegate;
    configure_false_at_r: Configure, FalseAtR;
    configure_error_after_invoke: Configure, ErrorAfterInvoke;
    configure_apply_then_error: Configure, ApplyThenError;
    configure_apply_then_at_deadline: Configure, ApplyThenAtDeadline;
    manage_delegate: Manage, Delegate;
    manage_false_at_r: Manage, FalseAtR;
    manage_error_after_invoke: Manage, ErrorAfterInvoke;
    manage_apply_then_error: Manage, ApplyThenError;
    manage_apply_then_at_deadline: Manage, ApplyThenAtDeadline;
    scheduler_delegate: Scheduler, Delegate;
    scheduler_false_at_r: Scheduler, FalseAtR;
    scheduler_error_after_invoke: Scheduler, ErrorAfterInvoke;
    scheduler_apply_then_error: Scheduler, ApplyThenError;
    scheduler_apply_then_at_deadline: Scheduler, ApplyThenAtDeadline;
    set_mode_delegate: SetMode, Delegate;
    set_mode_false_at_r: SetMode, FalseAtR;
    set_mode_error_after_invoke: SetMode, ErrorAfterInvoke;
    set_mode_apply_then_error: SetMode, ApplyThenError;
    set_mode_apply_then_at_deadline: SetMode, ApplyThenAtDeadline;
    resign_delegate: Resign, Delegate;
    resign_false_at_r: Resign, FalseAtR;
    resign_error_after_invoke: Resign, ErrorAfterInvoke;
    resign_apply_then_error: Resign, ApplyThenError;
    resign_apply_then_at_deadline: Resign, ApplyThenAtDeadline;
    register_delegate: Register, Delegate;
    register_false_at_r: Register, FalseAtR;
    register_error_after_invoke: Register, ErrorAfterInvoke;
    register_apply_then_error: Register, ApplyThenError;
    register_apply_then_at_deadline: Register, ApplyThenAtDeadline;
    report_delegate: Report, Delegate;
    report_false_at_r: Report, FalseAtR;
    report_error_after_invoke: Report, ErrorAfterInvoke;
    report_apply_then_error: Report, ApplyThenError;
    report_apply_then_at_deadline: Report, ApplyThenAtDeadline;
    leave_delegate: Leave, Delegate;
    leave_false_at_r: Leave, FalseAtR;
    leave_error_after_invoke: Leave, ErrorAfterInvoke;
    leave_apply_then_error: Leave, ApplyThenError;
    leave_apply_then_at_deadline: Leave, ApplyThenAtDeadline;
    elect_false_at_rplus1: Elect, FalseAtRPlus1;
    elect_false_at_rminus1: Elect, FalseAtRMinus1;
    elect_true_at_r: Elect, TrueAtR;
    elect_true_at_rminus1: Elect, TrueAtRMinus1;
    elect_foreign_native: Elect, ForeignNative;
    elect_zero_native: Elect, ZeroNative;
    elect_zero_revision: Elect, ZeroRevision;
    elect_invalid_response: Elect, InvalidResponse;
    elect_permission_denied: Elect, PermissionDenied;
    elect_deadline_after_invoke: Elect, DeadlineAfterInvoke;
    elect_late_false_at_deadline: Elect, LateFalseAtDeadline;
    elect_delegate_at_dminus1: Elect, DelegateAtDMinus1;
    set_mode_false_at_rplus1: SetMode, FalseAtRPlus1;
    set_mode_false_at_rminus1: SetMode, FalseAtRMinus1;
    set_mode_true_at_r: SetMode, TrueAtR;
    set_mode_true_at_rminus1: SetMode, TrueAtRMinus1;
    set_mode_foreign_native: SetMode, ForeignNative;
    set_mode_zero_native: SetMode, ZeroNative;
    set_mode_zero_revision: SetMode, ZeroRevision;
    set_mode_invalid_response: SetMode, InvalidResponse;
    set_mode_permission_denied: SetMode, PermissionDenied;
    set_mode_deadline_after_invoke: SetMode, DeadlineAfterInvoke;
    set_mode_late_false_at_deadline: SetMode, LateFalseAtDeadline;
    set_mode_delegate_at_dminus1: SetMode, DelegateAtDMinus1;
    report_false_at_rplus1: Report, FalseAtRPlus1;
    report_false_at_rminus1: Report, FalseAtRMinus1;
    report_true_at_r: Report, TrueAtR;
    report_true_at_rminus1: Report, TrueAtRMinus1;
    report_foreign_native: Report, ForeignNative;
    report_zero_native: Report, ZeroNative;
    report_zero_revision: Report, ZeroRevision;
    report_invalid_response: Report, InvalidResponse;
    report_permission_denied: Report, PermissionDenied;
    report_deadline_after_invoke: Report, DeadlineAfterInvoke;
    report_late_false_at_deadline: Report, LateFalseAtDeadline;
    report_delegate_at_dminus1: Report, DelegateAtDMinus1;
}
