//! Control-plane guards tests.

use super::*;

#[tokio::test]
async fn desired_fence_full_compare_set() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    let base = model.lock().unwrap().clone();
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .expect("desired txn");
    let labels: Vec<String> = spec.compares.iter().map(compare_label).collect();
    assert_eq!(
        labels,
        vec![
            "mod:/quervant/v1/catalog/meta",
            "value:/quervant/v1/catalog/meta",
            "mod:/quervant/v1/control/term",
            "value:/quervant/v1/control/term",
            "mod:/quervant/v1/control/state",
            "value:/quervant/v1/control/state",
            "mod:/quervant/v1/control/leader",
            "value:/quervant/v1/control/leader",
            "lease:/quervant/v1/control/leader",
            "mod:/quervant/v1/control/nodes/0000000000000001/epoch",
            "mod:/quervant/v1/control/nodes/0000000000000001/live",
            "lease:/quervant/v1/control/nodes/0000000000000001/live",
            "version:/quervant/v1/control/nodes/0000000000000002/epoch",
            "version:/quervant/v1/control/nodes/0000000000000002/live",
        ]
    );
    assert_eq!(spec.writes.len(), 1);
    assert!(matches!(
        &spec.writes[0],
        ControlWrite::Put { key, lease: None, .. } if key == b"/quervant/v1/control/state"
    ));

    let before = model_image(&base);
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                3,
                1,
                &[
                    f6_profile(1, 1, 3, 2, 2, 1, 2),
                    f6_profile(2, 2, 3, 2, 2, 1, 1),
                ],
                None,
            ),
        ),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1, 2], &writes);
    assert_eq!(spec, expected);
    let mut replay = base.clone();
    assert!(replay.txn(&expected).unwrap().succeeded);
    let replay_image = model_image(&replay);
    assert_delta_image(&before, &replay_image, &writes, &[]);
    assert_eq!(replay_image, model_image(&model.lock().unwrap()));
    let check = |mutate: &dyn Fn(&mut Model)| {
        let mut candidate = base.clone();
        mutate(&mut candidate);
        let full_before = model_image(&candidate);
        let revision = candidate.revision;
        let state_revision = candidate
            .current(b"/quervant/v1/control/state")
            .map(|version| version.mod_revision);
        let reply = candidate.txn(&spec).expect("model txn");
        assert!(
            !reply.succeeded,
            "mutated guard must fail the prepared transaction"
        );
        assert_eq!(
            candidate.revision, revision,
            "a failed compare writes nothing"
        );
        assert_eq!(
            candidate
                .current(b"/quervant/v1/control/state")
                .map(|v| v.mod_revision),
            state_revision,
            "state is untouched by a failed compare"
        );
        assert_eq!(model_image(&candidate), full_before);
    };
    let at = base.revision + 1;
    check(&|m| m.put_at(at, b"/quervant/v1/catalog/meta".to_vec(), vec![1], 0));
    check(&|m| m.put_at(at, b"/quervant/v1/control/term".to_vec(), vec![2], 0));
    check(&|m| m.put_at(at, b"/quervant/v1/control/state".to_vec(), vec![3], 0));
    check(&|m| m.delete_at(at, b"/quervant/v1/control/leader"));
    check(&|m| {
        let lease = m
            .current(b"/quervant/v1/control/nodes/0000000000000001/live")
            .unwrap()
            .lease;
        m.put_at(
            at,
            b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
            vec![4],
            lease,
        );
    });
    check(&|m| {
        m.put_at(
            at,
            b"/quervant/v1/control/nodes/0000000000000001/epoch".to_vec(),
            vec![5],
            0,
        )
    });
    let _ = at;

    // An externally inserted absent-node key also breaks the guard.
    let spec_absent = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    let mut candidate = base.clone();
    candidate.put_at(
        at,
        b"/quervant/v1/control/nodes/0000000000000002/epoch".to_vec(),
        vec![6],
        0,
    );
    let full_before = model_image(&candidate);
    assert!(!candidate.txn(&spec_absent).unwrap().succeeded);
    assert_eq!(model_image(&candidate), full_before);
}

#[tokio::test]
async fn lower_id_and_two_live_guards() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail(id: u64, domain: u32) -> Vec<u8> {
        let mut out = u64b(id);
        out.extend(u32b(domain));
        out.push(3);
        out.push(1);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn state_tail(seq: u64, profiles: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(seq);
        out.extend(u64b(1));
        out.push(u8::try_from(profiles.len()).unwrap());
        for profile in profiles {
            out.extend_from_slice(profile);
        }
        out.push(0);
        out
    }
    fn guard(image: &Image, key: &[u8], kind: u8) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => {
                let mut out = vec![ControlCompare::ModRevisionEq(
                    key.to_vec(),
                    version.mod_revision,
                )];
                if kind & 1 != 0 {
                    out.push(ControlCompare::ValueEq(key.to_vec(), version.value.clone()));
                }
                if kind & 2 != 0 {
                    out.push(ControlCompare::LeaseEq(key.to_vec(), version.lease));
                }
                out
            }
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let v1 = live_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    let v2 = live_key(NodeId::new(2).unwrap());

    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&connector.model.lock().unwrap());
    let expected_compares = [
        guard(&before, &mkey, 1),
        guard(&before, &tkey, 1),
        guard(&before, &skey, 1),
        guard(&before, &lkey, 3),
        guard(&before, &e2, 0),
        guard(&before, &v2, 2),
        guard(&before, &e1, 0),
        guard(&before, &v1, 2),
    ]
    .concat();
    let expected_state = qctl(
        2,
        NATIVE,
        &state_tail(2, &[profile_tail(1, 1), profile_tail(2, 2)]),
    );
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let after = model_image(&connector.model.lock().unwrap());
    assert_delta_image(&before, &after, &[(skey.clone(), expected_state, 0)], &[]);
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec.compares, expected_compares, "lower-ID guard order");

    // Two live profiles: a desired write guards both E/V pairs.
    let mut node1 = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut node2 = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    node1.tick().await.unwrap();
    node2.tick().await.unwrap();
    let before = model_image(&connector.model.lock().unwrap());
    let expected_compares = [
        guard(&before, &mkey, 1),
        guard(&before, &tkey, 1),
        guard(&before, &skey, 1),
        guard(&before, &lkey, 3),
        guard(&before, &e1, 0),
        guard(&before, &v1, 2),
        guard(&before, &e2, 0),
        guard(&before, &v2, 2),
    ]
    .concat();
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec.compares, expected_compares, "two-live guard vector");
}

#[tokio::test(start_paused = true)]
async fn guard_driver_races() {
    // S modified between capture and Txn: Conflict, external-only image, then
    // the same handle succeeds with its retained proof.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1], &writes);
    connector.script().push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::BeforeTxn(Box::new(|model| {
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&state_key())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    let (spec, pre, external, reply) = connector.race_witness().expect("race witness");
    assert_eq!(spec, expected);
    assert_eq!(pre, before);
    let captured_old_spec = spec.clone();
    let captured_old_pre = pre.clone();
    assert!(!reply.succeeded);
    assert_eq!(external, model_image(&model.lock().unwrap()));
    let mut replay = saved;
    assert!(replay.txn(&expected).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_delta_image(
        &external,
        &model_image(&model.lock().unwrap()),
        &writes,
        &[],
    );
    connector.script().assert_done();

    // Independent old-handle report and leave tests, with an actual token.
    for leave in [false, true] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
        );
        assert_eq!(
            coord
                .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
        assert_eq!(
            coord.manage_index(id1(), policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let mut old = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::READER),
        );
        assert!(
            matches!(old.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
        );
        assert!(
            matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 3)
        );
        let before = model_image(&model.lock().unwrap());
        let grants = grant_invocations(&connector);
        let txns = txn_invocations(&connector);
        let mut contender = NodeDriver::new(
            connector.clone(),
            NodeId::new(1).unwrap(),
            advert(RoleMask::READER),
        );
        assert_eq!(contender.tick().await.unwrap(), NodeTick::Busy);
        assert_eq!(grant_invocations(&connector), grants);
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(model_image(&model.lock().unwrap()), before);
        model.lock().unwrap().expire(101);
        let expired = model_image(&model.lock().unwrap());
        assert_delta_image(&before, &expired, &[], &[live_key(NodeId::new(1).unwrap())]);
        let stale = ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(3).unwrap(),
            Incarnation::new(1).unwrap(),
            ReaderReport::Bootstrapping,
        )
        .unwrap();
        let result = if leave {
            old.leave().await
        } else {
            old.report(stale).await
        };
        assert_eq!(result.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(model_image(&model.lock().unwrap()), expired);
        assert!(
            matches!(contender.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 2)
        );
        let successor = model_image(&model.lock().unwrap());
        assert_eq!(grant_invocations(&connector), grants + 1);
        assert_eq!(
            contender.report(stale).await.unwrap_err(),
            ControlError::StaleAssignment
        );
        assert_eq!(txn_invocations(&connector), txns + 1);
        assert_eq!(model_image(&model.lock().unwrap()), successor);
    }

    // Successor term2 invalidates the old desired spec; the old active handle
    // is rejected before another operation can clear its proof.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let old_spec = f6_desired_spec(&before, &[1], &writes);
    assert_eq!(before, captured_old_pre);
    assert_eq!(old_spec, captured_old_spec);
    let mut valid_replay = saved;
    assert!(valid_replay.txn(&old_spec).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&valid_replay), &writes, &[]);
    let lease = model.lock().unwrap().current(&leader_key()).unwrap().lease;
    model.lock().unwrap().expire(lease);
    let mut successor = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Acquired { term } if term.get() == 2
    ));
    let successor_image = model_image(&model.lock().unwrap());
    assert_eq!(successor_image.1[&state_key()], before.1[&state_key()]);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    let mut replay = model.lock().unwrap().clone();
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), successor_image);
    assert!(!replay.compare_holds(&old_spec.compares[2]));
    assert!(!replay.compare_holds(&old_spec.compares[6]));
    assert!(!replay.txn(&old_spec).unwrap().succeeded);
    assert_eq!(model_image(&replay), successor_image);
}

// Independent guard vectors share a fresh admitted pre-state, never mutated test state.
async fn prepare_guard_spec() -> (Model, ControlTxn) {
    // Positive untouched replay and per-guard false comparisons.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let pre = model.lock().unwrap().clone();
    let before = model_image(&pre);
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                6,
                1,
                &[
                    f6_profile(1, 1, 3, 2, 2, 1, 2),
                    f6_profile(2, 2, 1, 2, 0, 1, 1),
                ],
                Some(f4_managed_tail(Some((1, 1, 4)), &[(1, 1, 5, 1)])),
            ),
        ),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1, 2], &writes);
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    let spec = connector
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Txn(spec) => Some(spec),
            _ => None,
        })
        .expect("desired spec");
    assert_eq!(spec, expected);
    assert!(
        spec.compares
            .iter()
            .all(|compare| pre.compare_holds(compare))
    );
    let mut replay = pre.clone();
    let reply = replay.txn(&spec).unwrap();
    assert!(reply.succeeded, "untouched pre-state replay succeeds");
    assert_eq!(replay.revision, pre.revision + 1);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    assert_eq!(model_image(&replay), model_image(&model.lock().unwrap()));
    (pre, spec)
}

#[tokio::test]
async fn unchanged_guard_vector_allows_transaction() {
    let _ = prepare_guard_spec().await;
}

#[derive(Clone, Copy, Debug)]
enum GuardMutation {
    MetaValue,
    TermValue,
    MetaMod,
    TermMod,
    StateValue,
    LeaderValue,
    LeaderMod,
    LeaderLease,
    LiveLease,
    StateMod,
    LeaderDeleted,
    EpochMod,
    LiveMod,
    Epoch2Present,
    Live2Present,
}

async fn verify_guard_rejects(mutation: GuardMutation) {
    let (mut candidate, spec) = prepare_guard_spec().await;
    let expected_indices: &[usize] = match mutation {
        GuardMutation::MetaValue => {
            let model = &mut candidate;
            let versions = model
                .data
                .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                .unwrap();
            versions.last_mut().unwrap().value[12] ^= 0xff;
            &[1]
        }
        GuardMutation::TermValue => {
            let model = &mut candidate;
            let versions = model.data.get_mut(&term_key()).unwrap();
            versions.last_mut().unwrap().value[12] ^= 0xff;
            &[3]
        }
        GuardMutation::MetaMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[0]
        }
        GuardMutation::TermMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&term_key())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[2]
        }
        GuardMutation::StateValue => {
            let model = &mut candidate;
            let versions = model.data.get_mut(&state_key()).unwrap();
            versions.last_mut().unwrap().value[12] ^= 0xff;
            &[5]
        }
        GuardMutation::LeaderValue => {
            let model = &mut candidate;
            let versions = model.data.get_mut(&leader_key()).unwrap();
            versions.last_mut().unwrap().value[12] ^= 0xff;
            &[7]
        }
        GuardMutation::LeaderMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&leader_key())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[6]
        }
        GuardMutation::LeaderLease => {
            let model = &mut candidate;
            let versions = model.data.get_mut(&leader_key()).unwrap();
            versions.last_mut().unwrap().lease = 102;
            &[8]
        }
        GuardMutation::LiveLease => {
            let model = &mut candidate;
            let versions = model
                .data
                .get_mut(&live_key(NodeId::new(1).unwrap()))
                .unwrap();
            versions.last_mut().unwrap().lease = 102;
            &[11]
        }
        GuardMutation::StateMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&state_key())
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[4]
        }
        GuardMutation::LeaderDeleted => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.delete_at(at, &leader_key());
            &[6, 7, 8]
        }
        GuardMutation::EpochMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&epoch_key(NodeId::new(1).unwrap()))
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[9]
        }
        GuardMutation::LiveMod => {
            let model = &mut candidate;
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&live_key(NodeId::new(1).unwrap()))
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
            &[10]
        }
        GuardMutation::Epoch2Present => {
            let model = &mut candidate;
            let at = model.revision + 1;
            let epoch = codec::encode_epoch(
                &CID_BYTES,
                NATIVE,
                EpochRecord {
                    node_id: NodeId::new(2).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                },
            );
            model.put_at(at, epoch_key(NodeId::new(2).unwrap()), epoch, 0);
            &[12]
        }
        GuardMutation::Live2Present => {
            let model = &mut candidate;
            let at = model.revision + 1;
            let live = codec::encode_live(
                &CID_BYTES,
                NATIVE,
                &LiveRecord {
                    node_id: NodeId::new(2).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                    lease_id: 102,
                    report_seq: 0,
                    advert: Advertisement::new(RoleMask::READER, 1, 0).unwrap(),
                    reports: Vec::new(),
                },
            );
            model.put_at(at, live_key(NodeId::new(2).unwrap()), live, 102);
            &[13]
        }
    };
    let before = model_image(&candidate);
    let failed: Vec<usize> = spec
        .compares
        .iter()
        .enumerate()
        .filter(|(_, compare)| !candidate.compare_holds(compare))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(failed, expected_indices, "{mutation:?} exact discriminator");
    let reply = candidate.txn(&spec).unwrap();
    assert!(
        !reply.succeeded,
        "{mutation:?} must fail the prepared guard"
    );
    assert_eq!(
        model_image(&candidate),
        before,
        "{mutation:?} writes nothing"
    );
}

#[tokio::test]
async fn guard_rejects_meta_value() {
    verify_guard_rejects(GuardMutation::MetaValue).await;
}

#[tokio::test]
async fn guard_rejects_term_value() {
    verify_guard_rejects(GuardMutation::TermValue).await;
}

#[tokio::test]
async fn guard_rejects_meta_mod() {
    verify_guard_rejects(GuardMutation::MetaMod).await;
}

#[tokio::test]
async fn guard_rejects_term_mod() {
    verify_guard_rejects(GuardMutation::TermMod).await;
}

#[tokio::test]
async fn guard_rejects_state_value() {
    verify_guard_rejects(GuardMutation::StateValue).await;
}

#[tokio::test]
async fn guard_rejects_leader_value() {
    verify_guard_rejects(GuardMutation::LeaderValue).await;
}

#[tokio::test]
async fn guard_rejects_leader_mod() {
    verify_guard_rejects(GuardMutation::LeaderMod).await;
}

#[tokio::test]
async fn guard_rejects_leader_lease() {
    verify_guard_rejects(GuardMutation::LeaderLease).await;
}

#[tokio::test]
async fn guard_rejects_live_lease() {
    verify_guard_rejects(GuardMutation::LiveLease).await;
}

#[tokio::test]
async fn guard_rejects_state_mod() {
    verify_guard_rejects(GuardMutation::StateMod).await;
}

#[tokio::test]
async fn guard_rejects_leader_deleted() {
    verify_guard_rejects(GuardMutation::LeaderDeleted).await;
}

#[tokio::test]
async fn guard_rejects_epoch_mod() {
    verify_guard_rejects(GuardMutation::EpochMod).await;
}

#[tokio::test]
async fn guard_rejects_live_mod() {
    verify_guard_rejects(GuardMutation::LiveMod).await;
}

#[tokio::test]
async fn guard_rejects_epoch2_present() {
    verify_guard_rejects(GuardMutation::Epoch2Present).await;
}

#[tokio::test]
async fn guard_rejects_live2_present() {
    verify_guard_rejects(GuardMutation::Live2Present).await;
}
