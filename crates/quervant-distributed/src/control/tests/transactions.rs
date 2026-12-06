//! Control-plane transactions tests.

use super::*;

#[tokio::test]
async fn split_conflict_and_ambiguous_are_not_retried() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut a = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    a.tick().await.unwrap();
    // Independently expire the actual leader lease and elect a new term.
    let leader_lease = {
        let raw = model.lock().unwrap();
        raw.current(b"/quervant/v1/control/leader")
            .expect("leader present")
            .lease
    };
    {
        let mut raw = model.lock().unwrap();
        raw.expire(leader_lease);
        assert!(
            raw.current(b"/quervant/v1/control/leader").is_none(),
            "leader key must be expired: lease={leader_lease}"
        );
    }
    let mut b = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let elected = b.tick().await;
    assert!(
        matches!(
            elected,
            Ok(CoordinatorTick::Acquired { .. }) | Err(ControlError::Conflict)
        ),
        "unexpected successor tick: {elected:?}"
    );
    // A stale prepared desired write is refused; the model's raw state is unchanged.
    let state_before = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .value
        .clone();
    let err = a
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await;
    assert!(err.is_err());
    let state_after = model
        .lock()
        .unwrap()
        .current(b"/quervant/v1/control/state")
        .unwrap()
        .value
        .clone();
    assert_eq!(state_before, state_after);
}

#[tokio::test]
async fn configuration_and_admin_cas() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::BOTH, 3, 2, 1))
            .await
            .unwrap_err(),
        ControlError::InvalidInput
    );
    // Fill the node inventory to the admitted maximum.
    for id in 2..=16u64 {
        assert_eq!(
            coord
                .configure_node(wide_profile(id, id as u32, RoleMask::READER, 2, 0, 1))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    assert_eq!(
        coord
            .configure_node(wide_profile(17, 17, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    // Mode transitions are separate from immutable capacity.
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(99).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::NotFound
    );
    // An inactive coordinator cannot mutate.
    let mut inactive = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    assert_eq!(
        inactive
            .configure_node(wide_profile(20, 20, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
}

#[tokio::test]
async fn manage_bounds_and_catalog_identity() {
    // A single D02 index beyond the control-plane shard bound is rejected whole.
    let (model, _seed) = model_with_catalog(1024);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(id1(), policy()).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    // 128 total shards are accepted; the next index is rejected atomically.
    let mut model = Model::new();
    let indexes = seed_indexes(&mut model, &[(1, 64), (2, 64), (3, 1)]);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(indexes[0].0, policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord.manage_index(indexes[1].0, policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        coord
            .manage_index(indexes[2].0, policy())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    // The rejected index is not partially truncated.
    assert_eq!(
        coord
            .manage_index(indexes[2].0, policy())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
}

#[tokio::test]
async fn manage_deleted_and_missing() {
    let mut model = Model::new();
    let deleted = seed_deleted_index(&mut model, 1);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        coord.manage_index(deleted, policy()).await.unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert_eq!(
        coord
            .manage_index(IndexId::new(9).unwrap(), policy())
            .await
            .unwrap_err(),
        ControlError::NotFound
    );
}

#[tokio::test(start_paused = true)]
async fn conflict_reobservation() {
    // A concurrent external epoch insertion produces Conflict but the leader
    // proof is still exact, so the session is retained.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = b"/quervant/v1/control/state".to_vec();
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&key)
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
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed,
        "exact still-leader proof is retained after Conflict"
    );

    // A concurrent leader deletion loses the proof.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let at = model.revision + 1;
            model.delete_at(at, b"/quervant/v1/control/leader");
        })),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // Node report Conflict: exact live proof retained; deleted live loses it.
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
    let script = connector.script();
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = b"/quervant/v1/control/state".to_vec();
            let at = model.revision + 1;
            model.revision = at;
            model
                .data
                .get_mut(&key)
                .unwrap()
                .last_mut()
                .unwrap()
                .mod_revision = at;
        })),
    );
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
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        node.report(ready).await.unwrap(),
        ChangeOutcome::Changed,
        "exact live proof is retained after Conflict"
    );
}

#[tokio::test(start_paused = true)]
async fn actual_command_outcomes() {
    // Election: delegate, verified false, applied-then-lost, late success.
    for (action, expected) in [
        (ScriptAction::Delegate, None),
        (
            ScriptAction::TxnReply(TxnReply {
                native_cluster_id: NATIVE,
                revision: 3,
                succeeded: false,
            }),
            Some(ControlError::Conflict),
        ),
        (
            ScriptAction::TxnApplyThenError,
            Some(ControlError::AmbiguousWrite),
        ),
    ] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        bootstrap(&connector).await;
        connector.script().push(ScriptInvocation::AnyTxn, action);
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        match expected {
            None => assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            )),
            Some(error) => assert_eq!(coord.tick().await.unwrap_err(), error),
        }
        assert_eq!(
            txn_invocations(&connector),
            2,
            "bootstrap plus exactly one operation Txn"
        );
    }
    // Desired change: applied-then-lost is ambiguous and leaves state committed.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
}

#[tokio::test]
async fn literal_command_vectors() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail(mode: u8) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(1));
        out.push(3);
        out.push(mode);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn reader_row(node: u64, inc: u64, rev: u64, mode: u8) -> Vec<u8> {
        let mut out = u64b(node);
        out.extend(u64b(inc));
        out.extend(u64b(rev));
        out.push(mode);
        out
    }
    fn writer_row(node: u64, inc: u64, rev: u64) -> Vec<u8> {
        let mut out = u64b(node);
        out.extend(u64b(inc));
        out.extend(u64b(rev));
        out
    }
    fn managed_tail(writer: Option<(u64, u64, u64)>, readers: &[(u64, u64, u64, u8)]) -> Vec<u8> {
        let sha = *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha();
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend_from_slice(&sha);
        out.extend(u32b(1));
        out.extend(u16b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u16b(2));
        out.extend(u16b(3));
        out.extend(u16b(3));
        out.extend(u16b(4));
        out.extend(u32b(0));
        match writer {
            Some((node, inc, rev)) => {
                out.push(1);
                out.extend(writer_row(node, inc, rev));
            }
            None => out.push(0),
        }
        out.push(u8::try_from(readers.len()).unwrap());
        for (node, inc, rev, mode) in readers {
            out.extend(reader_row(*node, *inc, *rev, *mode));
        }
        out
    }
    fn state_tail(seq: u64, last_term: u64, profile_mode: u8, managed: Option<Vec<u8>>) -> Vec<u8> {
        let mut out = u64b(seq);
        out.extend(u64b(last_term));
        out.push(1);
        out.extend(profile_tail(profile_mode));
        match managed {
            Some(managed) => {
                out.push(1);
                out.extend(managed);
            }
            None => out.push(0),
        }
        out
    }
    fn live_tail(lease: u64, seq: u64, reports: &[(u32, u64, u8, u64, [u8; 32])]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend(u64b(lease));
        out.extend(u64b(seq));
        out.push(3);
        out.extend(u16b(1));
        out.extend(u16b(0));
        out.push(u8::try_from(reports.len()).unwrap());
        for (shard, rev, phase, generation, digest) in reports {
            out.extend(u64b(1));
            out.extend(u32b(*shard));
            out.extend(u64b(*rev));
            out.push(*phase);
            out.extend(u64b(*generation));
            out.extend_from_slice(digest);
        }
        out
    }
    fn guard_mv(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_mv_lease(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_mod(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![ControlCompare::ModRevisionEq(
                key.to_vec(),
                version.mod_revision,
            )],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_live(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn guard_live_full(image: &Image, key: &[u8]) -> Vec<ControlCompare> {
        match image.1.get(key) {
            Some(version) => vec![
                ControlCompare::ModRevisionEq(key.to_vec(), version.mod_revision),
                ControlCompare::ValueEq(key.to_vec(), version.value.clone()),
                ControlCompare::LeaseEq(key.to_vec(), version.lease),
            ],
            None => vec![ControlCompare::VersionEq(key.to_vec(), 0)],
        }
    }
    fn assert_step(
        connector: &FakeConnector,
        before: &Image,
        writes: &[(Vec<u8>, Vec<u8>, i64)],
        deletes: &[Vec<u8>],
        expected_compares: Vec<ControlCompare>,
    ) {
        let after = model_image(&connector.model.lock().unwrap());
        assert_delta_image(before, &after, writes, deletes);
        let spec = connector
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                Call::Txn(spec) => Some(spec),
                _ => None,
            })
            .expect("step txn");
        assert_eq!(spec.compares, expected_compares, "exact guard vector");
        let expected_writes: Vec<ControlWrite> = writes
            .iter()
            .map(|(key, value, lease)| ControlWrite::Put {
                key: key.clone(),
                value: value.clone(),
                lease: (*lease != 0).then_some(*lease),
            })
            .chain(
                deletes
                    .iter()
                    .map(|key| ControlWrite::DeleteExact(key.clone())),
            )
            .collect();
        assert_eq!(spec.writes, expected_writes, "exact write vector");
    }

    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());

    let bootstrap_before = model_image(&model.lock().unwrap());
    super::super::driver::bootstrap_with(&connector)
        .await
        .unwrap();
    assert_step(
        &connector,
        &bootstrap_before,
        &[
            (tkey.clone(), qctl(1, NATIVE, &u64b(0)), 0),
            (
                skey.clone(),
                qctl(2, NATIVE, &[u64b(0), u64b(0), vec![0], vec![0]].concat()),
                0,
            ),
        ],
        &[],
        vec![
            ControlCompare::ModRevisionEq(mkey.clone(), 2),
            ControlCompare::ValueEq(
                mkey.clone(),
                bootstrap_before.1.get(&mkey).unwrap().value.clone(),
            ),
            ControlCompare::PrefixVersionZero(b"/quervant/v1/control/".to_vec()),
        ],
    );
    let _ = &model;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let sha = *SchemaDescriptor::from_schema(&simple_schema())
        .unwrap()
        .sha();
    let _ = sha;

    // 1. election: T1 + L1 (lease100).
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
    ]
    .concat();
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
    );
    assert_step(
        &connector,
        &before,
        &[
            (tkey.clone(), qctl(1, NATIVE, &u64b(1)), 0),
            (
                lkey.clone(),
                qctl(3, NATIVE, &[u64b(1), u64b(1), u64b(100)].concat()),
                100,
            ),
        ],
        &[],
        compares,
    );

    // 2. configure profile1: S1.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(skey.clone(), qctl(2, NATIVE, &state_tail(1, 1, 1, None)), 0)],
        &[],
        compares,
    );

    // 3. register node1: E1 + V1 seq0 (lease101).
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    assert!(
        matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1)
    );
    assert_step(
        &connector,
        &before,
        &[
            (
                ekey.clone(),
                qctl(4, NATIVE, &[u64b(1), u64b(1)].concat()),
                0,
            ),
            (vkey.clone(), qctl(5, NATIVE, &live_tail(101, 0, &[])), 101),
        ],
        &[],
        compares,
    );

    // 4. manage alpha: S2.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(2, 1, 1, Some(managed_tail(None, &[]))),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 5. scheduler P0: S3 writer node1/inc1/rev3.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.tick().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(3, 1, 1, Some(managed_tail(Some((1, 1, 3)), &[]))),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 6. scheduler P1: S4 reader node1/inc1/rev4.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord.tick().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(
                    4,
                    1,
                    1,
                    Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
                ),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 7. report Bootstrapping: V1 seq1 lease101.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
    let rev = AssignmentRevision::new(4).unwrap();
    let inc = Incarnation::new(1).unwrap();
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            vkey.clone(),
            qctl(5, NATIVE, &live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
            101,
        )],
        &[],
        compares,
    );

    // 8. report Ready7/d71: V1 seq2 lease101.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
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
    assert_step(
        &connector,
        &before,
        &[(
            vkey.clone(),
            qctl(5, NATIVE, &live_tail(101, 2, &[(0, 4, 2, 7, [0x71; 32])])),
            101,
        )],
        &[],
        compares,
    );

    // 9. mode Draining: S5, only profile mode changes.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
        guard_mod(&before, &ekey),
        guard_live(&before, &vkey),
    ]
    .concat();
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    assert_step(
        &connector,
        &before,
        &[(
            skey.clone(),
            qctl(
                2,
                NATIVE,
                &state_tail(
                    5,
                    1,
                    2,
                    Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
                ),
            ),
            0,
        )],
        &[],
        compares,
    );

    // 10. resign: delete L only.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &tkey),
        guard_mv(&before, &skey),
        guard_mv_lease(&before, &lkey),
    ]
    .concat();
    coord.resign().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[],
        std::slice::from_ref(&lkey),
        compares,
    );

    // 11. leave: delete V only, E retained.
    let before = model_image(&model.lock().unwrap());
    let compares = [
        guard_mv(&before, &mkey),
        guard_mv(&before, &skey),
        guard_mod(&before, &ekey),
        guard_live_full(&before, &vkey),
    ]
    .concat();
    node.leave().await.unwrap();
    assert_step(
        &connector,
        &before,
        &[],
        std::slice::from_ref(&vkey),
        compares,
    );

    // Final durable bodies.
    let raw = |key: &[u8]| model.lock().unwrap().current(key).cloned();
    assert!(raw(&lkey).is_none());
    assert!(raw(&vkey).is_none());
    assert_eq!(raw(&tkey).unwrap().value, qctl(1, NATIVE, &u64b(1)));
    assert_eq!(
        raw(&skey).unwrap().value,
        qctl(
            2,
            NATIVE,
            &state_tail(
                5,
                1,
                2,
                Some(managed_tail(Some((1, 1, 3)), &[(1, 1, 4, 1)])),
            )
        )
    );
    assert_eq!(
        raw(&ekey).unwrap().value,
        qctl(4, NATIVE, &[u64b(1), u64b(1)].concat())
    );
    assert_eq!(raw(&skey).unwrap().version, 6);
    assert_eq!(raw(&tkey).unwrap().version, 2);
}

#[tokio::test(start_paused = true)]
async fn command_outcome_matrix() {
    // Desired change applied then late at D: ambiguous with committed state.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let at = tokio::time::Instant::now() + Duration::from_secs(10);
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnApplyThenDelay(at),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let view = read_view(&connector).await;
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Enabled)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );

    // Report applied then error: ambiguous, applied V visible, proof dropped.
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
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let live = connector
        .model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&live, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.reports.len(), 1);
    assert_eq!(
        node.report(ready).await.unwrap_err(),
        ControlError::LeaseLost
    );
}

#[tokio::test(start_paused = true)]
async fn cmd_literal_specs() {
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
    let tkey = term_key();
    let skey = state_key();
    let lkey = leader_key();
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());

    // Bootstrap.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    let before = model_image(&model.lock().unwrap());
    bootstrap(&connector).await;
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                vec![ControlCompare::PrefixVersionZero(
                    b"/quervant/v1/control/".to_vec()
                )],
            ]
            .concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(0)), 0),
                (
                    skey.clone(),
                    qctl(
                        2,
                        NATIVE,
                        &[f4_u64b(0), f4_u64b(0), vec![0], vec![0]].concat()
                    ),
                    0,
                ),
            ],
            &[],
        )
    );

    // Elect.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let before = model_image(&model.lock().unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
            ]
            .concat(),
            &[
                (tkey.clone(), qctl(1, NATIVE, &f4_u64b(1)), 0),
                (
                    lkey.clone(),
                    qctl(3, NATIVE, &[f4_u64b(1), f4_u64b(1), f4_u64b(100)].concat()),
                    100,
                ),
            ],
            &[],
        )
    );

    // Configure.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(1, 1, 1, None)),
                0
            )],
            &[],
        )
    );

    // Register.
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
    let before = model_image(&model.lock().unwrap());
    node.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[
                (
                    ekey.clone(),
                    qctl(4, NATIVE, &[f4_u64b(1), f4_u64b(1)].concat()),
                    0
                ),
                (
                    vkey.clone(),
                    qctl(5, NATIVE, &f4_live_tail(101, 0, &[])),
                    101
                ),
            ],
            &[],
        )
    );

    // Manage.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&model.lock().unwrap());
    coord.manage_index(id1(), policy_one()).await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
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
        )
    );

    // Scheduler P0.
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
    let before = model_image(&model.lock().unwrap());
    coord.tick().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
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
        )
    );

    // Report Bootstrapping.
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
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    node.report(
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(4).unwrap(),
            Incarnation::new(1).unwrap(),
            ReaderReport::Bootstrapping,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live_full(&before, &vkey),
            ]
            .concat(),
            &[(
                vkey.clone(),
                qctl(5, NATIVE, &f4_live_tail(101, 1, &[(0, 4, 1, 0, [0u8; 32])])),
                101,
            )],
            &[],
        )
    );

    // SetMode Draining.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let before = model_image(&model.lock().unwrap());
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live(&before, &vkey),
            ]
            .concat(),
            &[(
                skey.clone(),
                qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
                0
            )],
            &[],
        )
    );

    // Resign.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    let before = model_image(&model.lock().unwrap());
    coord.resign().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &tkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mv_lease(&before, &lkey),
            ]
            .concat(),
            &[],
            std::slice::from_ref(&lkey),
        )
    );

    // Leave.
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
    let before = model_image(&model.lock().unwrap());
    node.leave().await.unwrap();
    assert_eq!(
        f4_last_spec(&connector),
        f4_expected(
            [
                f4_guard_mv(&before, &mkey),
                f4_guard_mv(&before, &skey),
                f4_guard_mod(&before, &ekey),
                f4_guard_live_full(&before, &vkey),
            ]
            .concat(),
            &[],
            std::slice::from_ref(&vkey),
        )
    );
}

#[tokio::test(start_paused = true)]
async fn command_ownership() {
    // Verified false admin compare retains the session; the same command
    // succeeds without a new grant.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let grants = grant_invocations(&connector);
    let r = model.lock().unwrap().revision;
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::TxnReply(TxnReply {
            native_cluster_id: NATIVE,
            revision: r,
            succeeded: false,
        }),
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::Conflict
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed,
        "retained proof and fresh recheck allow the repeat"
    );
    assert_eq!(grant_invocations(&connector), grants, "no new grant");
    assert_eq!(
        read_view(&connector).await.leader().unwrap().term().get(),
        1
    );
    println!("\nD03_F5_CASE CMD-SetMode-FalseAtR-own PASS");

    // Applied-then-error Manage drops the local session: the same handle is
    // NotLeader and issues no further transaction.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.manage_index(id1(), policy_one()).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        txn_invocations(&connector),
        txns,
        "no retry after ambiguity"
    );
    assert_eq!(
        read_view(&connector).await.managed().len(),
        1,
        "ambiguous commit is durable"
    );
    println!("\nD03_F5_CASE CMD-Manage-ApplyThenError-own PASS");

    // Error-after-invoke Configure is ambiguous and the same handle is dead.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::KvFailure(KvFailure::Unavailable),
    );
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        txn_invocations(&connector),
        txns,
        "no retry after ambiguity"
    );
    println!("\nD03_F5_CASE CMD-Configure-ErrorAfterInvoke-own PASS");
}

#[tokio::test(start_paused = true)]
async fn ownership_resign_leave_register() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(
        coord.resign().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(coord.resign().await.unwrap_err(), ControlError::NotLeader);
    assert_eq!(txn_invocations(&connector), txns);
    assert!(
        connector
            .model
            .lock()
            .unwrap()
            .current(&leader_key())
            .is_none()
    );
    println!("\nD03_F5_CASE CMD-Resign-ApplyThenError-own PASS");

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
    connector.script().push(
        ScriptInvocation::AnyTxn,
        ScriptAction::KvFailure(KvFailure::Unavailable),
    );
    assert_eq!(
        node.leave().await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    let txns = txn_invocations(&connector);
    assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(txn_invocations(&connector), txns);
    println!("\nD03_F5_CASE CMD-Leave-ErrorAfterInvoke-own PASS");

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
    connector
        .script()
        .push(ScriptInvocation::AnyTxn, ScriptAction::TxnApplyThenError);
    assert_eq!(node.tick().await.unwrap_err(), ControlError::AmbiguousWrite);
    let txns = txn_invocations(&connector);
    assert_eq!(node.leave().await.unwrap_err(), ControlError::LeaseLost);
    assert_eq!(txn_invocations(&connector), txns);
    assert!(
        connector
            .model
            .lock()
            .unwrap()
            .current(&live_key(NodeId::new(1).unwrap()))
            .is_some()
    );
    println!("\nD03_F5_CASE CMD-Register-ApplyThenError-own PASS");
}

#[tokio::test]
async fn context_mutations() {
    let ekey = epoch_key(NodeId::new(1).unwrap());
    let vkey = live_key(NodeId::new(1).unwrap());
    async fn expect_corrupt(connector: &FakeConnector) {
        let before = model_image(&connector.model.lock().unwrap());
        let grants = grant_invocations(connector);
        let txns = txn_invocations(connector);
        assert_eq!(
            snapshot_of(connector, None, None).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        let after = model_image(&connector.model.lock().unwrap());
        assert_eq!(before, after, "failed read writes nothing");
        assert_eq!(grant_invocations(connector), grants);
        assert_eq!(txn_invocations(connector), txns);
    }
    // E body id mismatch.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let value = &mut raw.data.get_mut(&ekey).unwrap().last_mut().unwrap().value;
        value[36..44].copy_from_slice(&2u64.to_be_bytes());
        let signed = resign(value);
        *value = signed;
    }
    expect_corrupt(&connector).await;
    // E KV version.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&ekey)
        .unwrap()
        .last_mut()
        .unwrap()
        .version = 2;
    expect_corrupt(&connector).await;
    // V metadata lease differs from body.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&vkey)
        .unwrap()
        .last_mut()
        .unwrap()
        .lease = 102;
    expect_corrupt(&connector).await;
    // V KV version.
    let (connector, _model) = f6_context_setup().await;
    connector
        .model
        .lock()
        .unwrap()
        .data
        .get_mut(&vkey)
        .unwrap()
        .last_mut()
        .unwrap()
        .version = 2;
    expect_corrupt(&connector).await;
    // V create differs from E mod.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let epoch_mod = raw.data.get(&ekey).unwrap().last().unwrap().mod_revision;
        raw.data
            .get_mut(&vkey)
            .unwrap()
            .last_mut()
            .unwrap()
            .create_revision = epoch_mod - 1;
    }
    expect_corrupt(&connector).await;
    // E absent while V present.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, &ekey);
    }
    expect_corrupt(&connector).await;
    // Future V incarnation.
    let (connector, _model) = f6_context_setup().await;
    {
        let mut raw = connector.model.lock().unwrap();
        let value = &mut raw.data.get_mut(&vkey).unwrap().last_mut().unwrap().value;
        value[44..52].copy_from_slice(&2u64.to_be_bytes());
        let signed = resign(value);
        *value = signed;
    }
    expect_corrupt(&connector).await;

    // Old desired incarnation after an actual inc2 registration is NotObserved.
    let (connector, model) = f6_context_setup().await;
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
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()[0].shards()[0].readers()[0].observed(),
        crate::control::ObservedReader::NotObserved
    );
    let reader = &view.managed()[0].shards()[0].readers()[0];
    assert_eq!(reader.assignment().assignment_revision().get(), 3);
    assert_eq!(reader.assignment().incarnation().get(), 1);
    assert_eq!(view.nodes()[0].live_incarnation().unwrap().get(), 2);
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert_eq!(
        fresh
            .report(
                ReportRequest::new(
                    id1(),
                    0,
                    AssignmentRevision::new(3).unwrap(),
                    Incarnation::new(1).unwrap(),
                    ReaderReport::Bootstrapping,
                )
                .unwrap()
            )
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(grant_invocations(&connector), grants);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), before);
}
