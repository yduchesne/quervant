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
