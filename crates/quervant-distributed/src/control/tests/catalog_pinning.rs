//! Control-plane catalog pinning tests.

use super::*;

#[tokio::test]
async fn bridge_uses_real_d02_validation() {
    let (model, seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let view = read_view(&connector).await;
    assert_eq!(view.term(), 0);
    assert_eq!(view.state_revision(), 0);
    // Manage the seeded index and observe the admitted D02 identity.
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let view = read_view(&connector).await;
    assert_eq!(view.managed().len(), 1);
    assert_eq!(
        view.managed()[0].schema_version().get(),
        seed.schema_version
    );
    assert_eq!(view.managed()[0].schema_sha(), &seed.sha);
    assert!(view.managed()[0].catalog_current());

    // Corrupt the pinned D02 meta bytes: the bridge must fail closed.
    {
        let mut raw = model.lock().unwrap();
        let versions = raw.data.get_mut(&meta_key()).unwrap();
        let last = versions.len() - 1;
        versions[last].value[12] ^= 0xff;
    }
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert!(store.snapshot(deadline(), None, None).await.is_err());
}

#[tokio::test]
async fn bridge_managed_admission() {
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        LeasedMeta,
        LeasedIndex,
        LeasedSchema,
        NameAssociation,
        Descriptor,
    }
    for fault in [
        Fault::LeasedMeta,
        Fault::LeasedIndex,
        Fault::LeasedSchema,
        Fault::NameAssociation,
        Fault::Descriptor,
    ] {
        let mut raw = Model::new();
        let seeded = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
        let model = Arc::new(Mutex::new(raw));
        let (connector, mut coord) = acquired(model.clone()).await;
        assert_eq!(
            coord.manage_index(id1(), policy()).await.unwrap(),
            ChangeOutcome::Changed
        );
        let view = read_view(&connector).await;
        assert_eq!(view.managed().len(), 1);
        assert_eq!(view.managed()[0].schema_version().get(), 1);
        assert_eq!(view.managed()[0].schema_sha(), &seeded[0].1);
        assert!(view.managed()[0].catalog_current());
        assert!(snapshot_of(&connector, None, None).await.is_ok());
        let original = model.lock().unwrap().clone();
        {
            let mut raw = model.lock().unwrap();
            match fault {
                Fault::LeasedMeta | Fault::LeasedIndex | Fault::LeasedSchema => {
                    let key = match fault {
                        Fault::LeasedMeta => meta_key(),
                        Fault::LeasedIndex => index_key(1),
                        Fault::LeasedSchema => schema_key(1, 1),
                        _ => unreachable!(),
                    };
                    let record = raw.data.get_mut(&key).unwrap().last_mut().unwrap();
                    assert_eq!(record.lease, 0);
                    record.lease = 7;
                }
                Fault::NameAssociation => {
                    let key = name_key("index0");
                    assert!(raw.current(&index_key(2)).is_some());
                    let record = raw.data.get_mut(&key).unwrap().last_mut().unwrap();
                    let mut body = record.value[12..record.value.len() - 32].to_vec();
                    let offset = 17 + usize::from(body[16]);
                    assert_eq!(&body[offset..], &1u64.to_be_bytes());
                    body[offset..].copy_from_slice(&2u64.to_be_bytes());
                    record.value = qcat(3, &body);
                }
                Fault::Descriptor => {
                    let schema = schema_key(1, 1);
                    let index = index_key(1);
                    let descriptor = SchemaDescriptor::from_schema(&simple_schema()).unwrap();
                    let mut bytes = descriptor.bytes().to_vec();
                    assert!(bytes.len() > 2);
                    assert!(bytes.pop().is_some());
                    let sha: [u8; 32] = Sha256::digest(&bytes).into();
                    let mut schema_body = Vec::new();
                    schema_body.extend_from_slice(&CID_BYTES);
                    schema_body.extend_from_slice(&1u64.to_be_bytes());
                    schema_body.extend_from_slice(&1u64.to_be_bytes());
                    schema_body
                        .extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
                    schema_body.extend_from_slice(&bytes);
                    schema_body.extend_from_slice(&sha);
                    // Both seeded records were written at the same synthetic
                    // revision. Replace their bytes there rather than creating
                    // a second MVCC version of the immutable schema record.
                    assert_eq!(
                        raw.current(&schema).unwrap().mod_revision,
                        raw.current(&index).unwrap().mod_revision
                    );
                    let record = raw.data.get_mut(&schema).unwrap().last_mut().unwrap();
                    assert_eq!(record.version, 1);
                    assert_eq!(record.create_revision, record.mod_revision);
                    record.value = qcat(4, &schema_body);
                    let record = raw.data.get_mut(&index).unwrap().last_mut().unwrap();
                    let mut body = record.value[12..record.value.len() - 32].to_vec();
                    // CID16, id8, name length1/name, lifecycle1, entry8, schema8.
                    let offset = 24 + 1 + usize::from(body[24]) + 1 + 8 + 8;
                    assert_eq!(&body[offset..offset + 32], descriptor.sha());
                    body[offset..offset + 32].copy_from_slice(&sha);
                    record.value = qcat(2, &body);
                }
            }
        }
        let before = model_image(&model.lock().unwrap());
        let txns = txn_invocations(&connector);
        let grants = grant_invocations(&connector);
        assert_eq!(
            snapshot_of(&connector, None, None).await.unwrap_err(),
            ControlError::CorruptMetadata,
            "{fault:?}"
        );
        assert_eq!(txn_invocations(&connector), txns);
        assert_eq!(grant_invocations(&connector), grants);
        assert_eq!(model_image(&model.lock().unwrap()), before);
        *model.lock().unwrap() = original;
        assert!(snapshot_of(&connector, None, None).await.is_ok());
        let view = read_view(&connector).await;
        assert_eq!(view.managed()[0].schema_sha(), &seeded[0].1);
        assert!(view.managed()[0].catalog_current());
    }
}

#[tokio::test]
async fn pinned_snapshot_no_latest_fallback() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let pinned = snapshot_of(&connector, None, None).await.unwrap();
    let pinned_revision = pinned.revision;
    assert_eq!(pinned.term.term, 0);
    // An external writer advances the term after the anchor.
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
        raw.put_at(at, b"/quervant/v1/control/term".to_vec(), term, 0);
    }
    assert_eq!(pinned.term.term, 0, "old snapshot retains its pinned view");
    let fresh = snapshot_of(&connector, None, None).await.unwrap();
    assert_eq!(fresh.term.term, 1);
    assert!(fresh.revision > pinned_revision);
    // Compact away the pinned revision; the old view fails, the next succeeds.
    model.lock().unwrap().compact(pinned_revision + 1);
    assert!(
        snapshot_of(&connector, None, None).await.is_ok(),
        "a fresh snapshot after compaction is at the current revision"
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    // Force a pinned read below the floor through the D02 anchor is not possible
    // after a fresh admit; assert the model-level compaction contract instead.
    let spec = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(pinned_revision));
    assert_eq!(
        store.range(deadline(), spec).await.unwrap_err(),
        ControlError::SnapshotExpired
    );
}

#[tokio::test]
async fn catalog_schema_reset_reconciliation() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    replace_schema_in_place(
        &mut model.lock().unwrap(),
        1,
        "alpha",
        1,
        &simple_schema_u64(),
    );
    let view = read_view(&connector).await;
    assert!(!view.managed()[0].catalog_current());
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::CatalogInvalidated)
    );
    let changed = coord.tick().await.unwrap();
    assert!(matches!(changed, CoordinatorTick::Changed { .. }));
    let view = read_view(&connector).await;
    assert_eq!(view.managed()[0].schema_version().get(), 2);
    assert!(view.managed()[0].catalog_current());
    assert!(view.managed()[0].shards()[0].writer().is_none());
    assert!(view.managed()[0].shards()[0].readers().is_empty());
}

#[tokio::test]
async fn guard_races_and_pinning() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let saved = connector.model.lock().unwrap().clone();
    let before = model_image(&saved);
    let writes = [(
        state_key(),
        qctl(2, NATIVE, &f4_state_tail(2, 1, 2, None)),
        0,
    )];
    let expected = f6_desired_spec(&before, &[1], &writes);
    let script = connector.script();
    script.push(
        ScriptInvocation::Txn(expected.clone()),
        ScriptAction::BeforeTxn(Box::new(|model| {
            let key = state_key();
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
    let (spec, pre, external, reply) = connector.race_witness().expect("race witness");
    assert!(!reply.succeeded);
    assert_ne!(pre, external);
    assert_eq!(pre.0 + 1, external.0);
    assert_eq!(spec, expected);
    assert_eq!(pre, before);
    assert_eq!(external, model_image(&connector.model.lock().unwrap()));
    let mut replay = saved;
    assert!(replay.txn(&expected).unwrap().succeeded);
    assert_delta_image(&before, &model_image(&replay), &writes, &[]);
    // Next operation works after the bounded exact recheck.
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_delta_image(
        &external,
        &model_image(&connector.model.lock().unwrap()),
        &writes,
        &[],
    );
    // Captured pinned range is unaffected by a later external mutation.
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let spec = RangeSpec::exact(b"/quervant/v1/control/state".to_vec(), Some(revision));
    let captured_value = connector
        .model
        .lock()
        .unwrap()
        .current(&state_key())
        .unwrap()
        .value
        .clone();
    connector.script().push(
        ScriptInvocation::Range(spec.clone()),
        ScriptAction::CaptureRangeThen(Box::new(|model| {
            let at = model.revision + 1;
            model.put_at(at, b"/quervant/v1/control/term".to_vec(), vec![9], 0);
        })),
    );
    let reply = store.range(deadline(), spec).await.unwrap();
    assert_eq!(reply.pairs[0].value, captured_value);
    connector.script().assert_done();
}

#[tokio::test]
async fn guard_isolation_and_pinning() {
    let mkey = b"/quervant/v1/catalog/meta".to_vec();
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

    fn changed(mut model: Model, mutate: impl FnOnce(&mut Model)) -> Model {
        mutate(&mut model);
        model
    }
    let mutations: Vec<(&str, Model)> = vec![
        (
            "meta value",
            changed(pre.clone(), |model| {
                let versions = model
                    .data
                    .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                    .unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "term value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&term_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "meta mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(b"/quervant/v1/catalog/meta".as_slice())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "term mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&term_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "state value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&state_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "leader value",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&leader_key()).unwrap();
                versions.last_mut().unwrap().value[12] ^= 0xff;
            }),
        ),
        (
            "leader mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&leader_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "leader lease",
            changed(pre.clone(), |model| {
                let versions = model.data.get_mut(&leader_key()).unwrap();
                versions.last_mut().unwrap().lease = 102;
            }),
        ),
        (
            "live lease",
            changed(pre.clone(), |model| {
                let versions = model
                    .data
                    .get_mut(&live_key(NodeId::new(1).unwrap()))
                    .unwrap();
                versions.last_mut().unwrap().lease = 102;
            }),
        ),
        (
            "state mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&state_key())
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "leader deleted",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.delete_at(at, &leader_key());
            }),
        ),
        (
            "epoch mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&epoch_key(NodeId::new(1).unwrap()))
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "live mod",
            changed(pre.clone(), |model| {
                let at = model.revision + 1;
                model.revision = at;
                model
                    .data
                    .get_mut(&live_key(NodeId::new(1).unwrap()))
                    .unwrap()
                    .last_mut()
                    .unwrap()
                    .mod_revision = at;
            }),
        ),
        (
            "epoch2 present",
            changed(pre.clone(), |model| {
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
            }),
        ),
        (
            "live2 present",
            changed(pre.clone(), |model| {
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
            }),
        ),
    ];
    let expected_indices: std::collections::BTreeMap<&str, &[usize]> = [
        ("meta value", &[1usize][..]),
        ("meta mod", &[0][..]),
        ("term value", &[3][..]),
        ("term mod", &[2][..]),
        ("state mod", &[4][..]),
        ("state value", &[5][..]),
        ("leader deleted", &[6, 7, 8][..]),
        ("leader value", &[7][..]),
        ("leader mod", &[6][..]),
        ("leader lease", &[8][..]),
        ("epoch mod", &[9][..]),
        ("live mod", &[10][..]),
        ("live lease", &[11][..]),
        ("epoch2 present", &[12][..]),
        ("live2 present", &[13][..]),
    ]
    .into_iter()
    .collect();
    for (label, mut candidate) in mutations {
        let before = model_image(&candidate);
        let failed: Vec<usize> = spec
            .compares
            .iter()
            .enumerate()
            .filter(|(_, compare)| !candidate.compare_holds(compare))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            failed, expected_indices[label],
            "{label} exact discriminator"
        );
        let reply = candidate.txn(&spec).unwrap();
        assert!(!reply.succeeded, "{label} must fail the prepared guard");
        assert_eq!(model_image(&candidate), before, "{label} writes nothing");
    }

    // Pinned snapshot: M is captured at R, then an external valid state update
    // advances R. The pinned view retains the old managed schema and revision.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut setup = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    setup.tick().await.unwrap();
    setup
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    setup.manage_index(id1(), policy_one()).await.unwrap();
    let r = model.lock().unwrap().revision;
    let meta_value = model.lock().unwrap().current(&mkey).unwrap().value.clone();
    let updated_state = qctl(
        2,
        NATIVE,
        &f4_state_tail(3, 1, 1, Some(f4_managed_tail(None, &[]))),
    );
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(mkey.clone(), None)),
        ScriptAction::CaptureRangeThen(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, state_key(), updated_state.clone(), 0);
        })),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let pinned = store.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(pinned.revision, r);
    assert_eq!(pinned.term.term, 1);
    assert_eq!(pinned.state.state_rev, 2, "pinned pre-update state");
    let entry = pinned
        .catalog_entries
        .get(&id1())
        .and_then(|entry| entry.as_ref())
        .expect("pinned managed entry");
    assert_eq!(entry.index_id(), id1());
    let _ = meta_value;
    connector.script().assert_done();
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let fresh = store.snapshot(deadline(), None, None).await.unwrap();
    assert_eq!(fresh.state.state_rev, 3, "fresh view sees the update");
    assert_eq!(fresh.catalog_entries.len(), 1);

    // Compaction after the captured anchor yields SnapshotExpired.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let r = model.lock().unwrap().revision;
    connector.script().push(
        ScriptInvocation::Range(RangeSpec::exact(mkey.clone(), None)),
        ScriptAction::CaptureRangeThen(Box::new(move |model| {
            let at = model.revision + 1;
            let term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
            model.put_at(at, term_key(), term, 0);
            model.compact(r + 1);
        })),
    );
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert_eq!(
        store.snapshot(deadline(), None, None).await.unwrap_err(),
        ControlError::SnapshotExpired
    );
    connector.script().assert_done();
}

#[tokio::test]
async fn pin_schema_and_compaction() {
    for compact in [false, true] {
        let (model, connector, r, before) = f6_pin_setup().await;
        let mut external = model.lock().unwrap().clone();
        replace_schema_in_place(&mut external, 1, "alpha", 1, &simple_schema_u64());
        if compact {
            external.compact(r + 1);
        }
        let external_image = model_image(&external);
        assert_eq!(external_image.0, r + 1);
        let changed = [meta_key(), index_key(1), schema_key(1, 2)];
        for (key, pair) in &before.1 {
            if !changed.contains(key) {
                assert_eq!(external_image.1.get(key), Some(pair));
            }
        }
        assert_eq!(external_image.1.len(), before.1.len() + 1);
        connector.script().push(
            ScriptInvocation::Range(RangeSpec::exact(meta_key(), None)),
            ScriptAction::CaptureRangeThen(Box::new(move |model| {
                replace_schema_in_place(model, 1, "alpha", 1, &simple_schema_u64());
                if compact {
                    model.compact(r + 1);
                }
            })),
        );
        let start = connector.invocations().len();
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let result = store.snapshot(deadline(), None, None).await;
        assert_eq!(model_image(&model.lock().unwrap()), external_image);
        connector.script().assert_done();
        if compact {
            assert_eq!(result.unwrap_err(), ControlError::SnapshotExpired);
            f6_pin_check_calls(&connector, start, &f6_pin_ranges(r, 1)[..2]);
        } else {
            let pinned = result.unwrap();
            assert_eq!(pinned.revision, r);
            assert_eq!(pinned.term.term, 1);
            assert_eq!(pinned.state_pair, before.1[&state_key()]);
            assert_eq!(pinned.guard.meta_bytes, before.1[&meta_key()].value);
            let entry = pinned
                .catalog_entries
                .get(&id1())
                .and_then(|entry| entry.as_ref())
                .expect("pinned entry");
            assert_eq!(entry.schema_version().get(), 1);
            assert_eq!(
                entry.schema_sha(),
                SchemaDescriptor::from_schema(&simple_schema())
                    .unwrap()
                    .sha()
            );
            let view = pinned.to_view().unwrap();
            let managed = &view.managed()[0];
            assert_eq!(managed.schema_version().get(), 1);
            assert_eq!(
                managed.schema_sha(),
                SchemaDescriptor::from_schema(&simple_schema())
                    .unwrap()
                    .sha()
            );
            assert!(managed.catalog_current());
            let reader = &managed.shards()[0].readers()[0];
            assert_eq!(reader.assignment().assignment_revision().get(), 3);
            assert_eq!(reader.assignment().incarnation().get(), 1);
            assert_eq!(
                reader.observed(),
                ObservedReader::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x71; 32]
                }
            );
            f6_pin_check_calls(&connector, start, &f6_pin_ranges(r, 1));
        }
        let start = connector.invocations().len();
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        let fresh = store.snapshot(deadline(), None, None).await.unwrap();
        assert_eq!(fresh.revision, r + 1);
        assert_eq!(fresh.term.term, 1);
        assert_eq!(fresh.state_pair, before.1[&state_key()]);
        assert_eq!(fresh.guard.meta_bytes, external_image.1[&meta_key()].value);
        let entry = fresh
            .catalog_entries
            .get(&id1())
            .and_then(|entry| entry.as_ref())
            .expect("fresh entry");
        assert_eq!(entry.schema_version().get(), 2);
        assert_eq!(
            entry.schema_sha(),
            SchemaDescriptor::from_schema(&simple_schema_u64())
                .unwrap()
                .sha()
        );
        let view = fresh.to_view().unwrap();
        let managed = &view.managed()[0];
        assert_eq!(managed.schema_version().get(), 1);
        assert_eq!(
            managed.schema_sha(),
            SchemaDescriptor::from_schema(&simple_schema())
                .unwrap()
                .sha()
        );
        assert!(!managed.catalog_current());
        let reader = &managed.shards()[0].readers()[0];
        assert_eq!(reader.assignment().assignment_revision().get(), 3);
        assert_eq!(reader.assignment().incarnation().get(), 1);
        assert_eq!(reader.observed(), ObservedReader::NotObserved);
        assert_eq!(model_image(&model.lock().unwrap()), external_image);
        f6_pin_check_calls(&connector, start, &f6_pin_ranges(r + 1, 2));
        if compact {
        } else {
        }
    }
}
