//! Control-plane admission tests.

use super::*;

#[test]
fn identity_profile_policy_bounds() {
    assert_eq!(NodeId::new(0).unwrap_err(), ControlError::InvalidInput);
    assert!(NodeId::new(1).is_ok());
    assert!(CoordinatorId::new(1).is_ok());
    assert_eq!(NodeId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(
        NodeId::parse("000000000000000A").unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeId::new(u64::MAX).unwrap().to_string(),
        "ffffffffffffffff"
    );

    assert_eq!(
        LeadershipTerm::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(Incarnation::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(
        AssignmentRevision::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    let cap = LeadershipTerm::new(VERSION_CAP).unwrap();
    assert_eq!(cap.checked_next().unwrap_err(), ControlError::LimitExceeded);

    assert_eq!(
        FailureDomain::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(RoleMask::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::new(4).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::BOTH.get(), 3);

    assert_eq!(
        NodeCapacity::new(33, 0, 0, 12, 16).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeCapacity::new(1, 0, 0, 0, 16).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeCapacity::new(1, 0, 1, 12, 4097).unwrap_err(),
        ControlError::InvalidInput
    );
    // Bootstrap slots above reader slots are rejected at profile level.
    assert_eq!(
        NodeProfile::new(
            NodeId::new(9).unwrap(),
            FailureDomain::new(1).unwrap(),
            RoleMask::READER,
            NodeCapacity::new(1, 0, 2, 12, 16).unwrap(),
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );

    let reader_only = profile(1, 1, RoleMask::READER, 2, 0, 1);
    assert!(reader_only.roles().has_reader());
    let writer_only = profile(2, 2, RoleMask::WRITER, 0, 2, 0);
    assert!(writer_only.roles().has_writer());
    assert_eq!(
        NodeProfile::new(
            NodeId::new(3).unwrap(),
            FailureDomain::new(1).unwrap(),
            RoleMask::READER,
            NodeCapacity::new(2, 0, 0, 12, 16).unwrap(),
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );

    assert_eq!(
        PlacementPolicy::new(0, 2, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(3, 2, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(2, 0, 3, 3, 4).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        PlacementPolicy::new(2, 2, 3, 3, 4097).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(PlacementPolicy::new(2, 2, 3, 3, 4).unwrap(), policy());
}

#[test]
fn literal_codec_and_corruption() {
    let term0 = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
    assert_eq!(hexstring(&term0), TERM0);
    assert_eq!(
        codec::decode_term(&term0, &CID_BYTES, NATIVE).unwrap(),
        TermRecord { term: 0 }
    );
    let term1 = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 1 });
    assert_eq!(hexstring(&term1), TERM1);

    let state0 = codec::encode_state(&CID_BYTES, NATIVE, &StateRecord::empty());
    assert_eq!(hexstring(&state0), STATE0);
    assert_eq!(
        codec::decode_state(&state0, &CID_BYTES, NATIVE).unwrap(),
        StateRecord::empty()
    );

    let leader = LeaderRecord {
        term: LeadershipTerm::new(1).unwrap(),
        coordinator_id: CoordinatorId::new(1).unwrap(),
        lease_id: 100,
    };
    assert_eq!(
        hexstring(&codec::encode_leader(&CID_BYTES, NATIVE, leader)),
        LEADER1
    );
    assert_eq!(
        codec::decode_leader(&hex(LEADER1), &CID_BYTES, NATIVE).unwrap(),
        leader
    );

    let epoch = EpochRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
    };
    assert_eq!(
        hexstring(&codec::encode_epoch(&CID_BYTES, NATIVE, epoch)),
        EPOCH1
    );
    assert_eq!(
        codec::decode_epoch(&hex(EPOCH1), &CID_BYTES, NATIVE).unwrap(),
        epoch
    );

    let live = LiveRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        lease_id: 101,
        report_seq: 0,
        advert: advert(RoleMask::BOTH),
        reports: Vec::new(),
    };
    assert_eq!(
        hexstring(&codec::encode_live(&CID_BYTES, NATIVE, &live)),
        LIVE1
    );
    assert_eq!(
        codec::decode_live(&hex(LIVE1), &CID_BYTES, NATIVE).unwrap(),
        live
    );

    let live_ready = LiveRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        lease_id: 101,
        report_seq: 2,
        advert: advert(RoleMask::BOTH),
        reports: vec![StoredReport {
            index_id: id1(),
            shard: 0,
            assignment_rev: AssignmentRevision::new(4).unwrap(),
            report: ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        }],
    };
    assert_eq!(
        hexstring(&codec::encode_live(&CID_BYTES, NATIVE, &live_ready)),
        LIVE_READY
    );
    assert_eq!(
        codec::decode_live(&hex(LIVE_READY), &CID_BYTES, NATIVE).unwrap(),
        live_ready
    );

    let profile_a = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    let managed = ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha(),
        shard_count: 1,
        routing_hash: 1,
        routing_version: 1,
        policy: policy(),
        shards: vec![ShardRecord {
            shard_number: 0,
            writer: None,
            readers: Vec::new(),
        }],
    };
    let state = StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile_a,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed.clone()],
    };
    assert_eq!(
        hexstring(&codec::encode_state(&CID_BYTES, NATIVE, &state)),
        STATE_PROFILE_MANAGED
    );
    assert_eq!(
        codec::decode_state(&hex(STATE_PROFILE_MANAGED), &CID_BYTES, NATIVE).unwrap(),
        state
    );

    // Every truncation and an extra byte fail closed.
    for cut in 0..term0.len() {
        assert!(
            codec::decode_term(&term0[..cut], &CID_BYTES, NATIVE).is_err(),
            "cut={cut}"
        );
    }
    let mut extra = term0.clone();
    extra.push(0);
    assert!(codec::decode_term(&extra, &CID_BYTES, NATIVE).is_err());
    // Magic, reserved, length and checksum corruption.
    let mut bad_magic = term0.clone();
    bad_magic[0] ^= 0xff;
    assert!(codec::decode_term(&bad_magic, &CID_BYTES, NATIVE).is_err());
    let mut bad_reserved = term0.clone();
    bad_reserved[7] = 1;
    let fixed = resign(&bad_reserved);
    assert!(codec::decode_term(&fixed, &CID_BYTES, NATIVE).is_err());
    let mut bad_len = term0.clone();
    bad_len[8..12].copy_from_slice(&99u32.to_be_bytes());
    assert!(codec::decode_term(&bad_len, &CID_BYTES, NATIVE).is_err());
    let mut bad_checksum = term0.clone();
    let last = bad_checksum.len() - 1;
    bad_checksum[last] ^= 0xff;
    assert!(codec::decode_term(&bad_checksum, &CID_BYTES, NATIVE).is_err());
    // Unknown format with a valid checksum is UnsupportedFormat.
    let mut future = term0.clone();
    future[4..6].copy_from_slice(&2u16.to_be_bytes());
    let future = resign(&future);
    assert_eq!(
        codec::decode_term(&future, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::UnsupportedFormat
    );
    // Wrong body identity.
    assert_eq!(
        codec::decode_term(&term0, &[0x22; 16], NATIVE).unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        codec::decode_term(&term0, &CID_BYTES, NATIVE ^ 1).unwrap_err(),
        ControlError::WrongCluster
    );
}

#[tokio::test]
async fn corrupt_live_record_fails_closed() {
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
    // Corrupt the live record body while preserving the QCTL envelope bounds.
    {
        let mut raw = model.lock().unwrap();
        let key = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
        let versions = raw.data.get_mut(&key).unwrap();
        let last = versions.len() - 1;
        let mut value = versions[last].value.clone();
        value[12] ^= 0xff; // body starts at offset 12
        versions[last].value = value;
    }
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    assert!(store.snapshot(deadline(), None, None).await.is_err());
}

#[test]
fn control_txn_bounds_and_key_policy() {
    let ok = ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(ok.validate().is_ok());

    // The accepted contract rejects an empty write set or compare set.
    assert_eq!(
        ControlTxn {
            compares: ok.compares.clone(),
            writes: Vec::new(),
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: Vec::new(),
            writes: ok.writes.clone(),
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Four distinct writes exceed the accepted write bound.
    let writes4 = ControlTxn {
        compares: ok.compares.clone(),
        writes: (0..4)
            .map(|index| ControlWrite::Put {
                key: format!("/quervant/v1/control/w{index}").into_bytes(),
                value: vec![1],
                lease: None,
            })
            .collect(),
    };
    assert_eq!(
        writes4.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Canonical durable keys isolate the write-count bound.
    let canonical = |keys: &[Vec<u8>]| ControlTxn {
        compares: ok.compares.clone(),
        writes: keys
            .iter()
            .map(|key| ControlWrite::Put {
                key: key.clone(),
                value: vec![1],
                lease: None,
            })
            .collect(),
    };
    let t = term_key();
    let st = state_key();
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    assert!(
        canonical(&[t.clone(), st.clone(), e1.clone()])
            .validate()
            .is_ok()
    );
    assert_eq!(
        canonical(&[t, st, e1, e2]).validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Exact aggregate 262144 boundary with four canonical compare keys and one Put.
    let keys = [
        meta_key(),
        term_key(),
        state_key(),
        epoch_key(NodeId::new(1).unwrap()),
    ];
    let write_key = state_key();
    let base = keys.iter().map(Vec::len).sum::<usize>() + write_key.len() + 1;
    assert!(base < 262_144);
    let last = 262_144usize - base - 3 * 65_536;
    assert!(last > 0 && last <= 65_536, "last={last}");
    let make = |last_len: usize| ControlTxn {
        compares: keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                ControlCompare::ValueEq(
                    key.clone(),
                    vec![0u8; if index == 3 { last_len } else { 65_536 }],
                )
            })
            .collect(),
        writes: vec![ControlWrite::Put {
            key: write_key.clone(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(make(last).validate().is_ok());
    assert_eq!(
        make(last + 1).validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Value boundary and empty key.
    let max_value = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![0u8; 65_536],
            lease: None,
        }],
    };
    assert!(max_value.validate().is_ok());
    let over_value = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![0u8; 65_537],
            lease: None,
        }],
    };
    assert_eq!(
        over_value.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let empty_key = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: Vec::new(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(
        empty_key.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    let too_many = ControlTxn {
        compares: (0..=MAX_CONTROL_COMPARES)
            .map(|index| {
                ControlCompare::VersionEq(format!("/quervant/v1/control/k{index}").into_bytes(), 0)
            })
            .collect(),
        writes: ok.writes.clone(),
    };
    assert_eq!(
        too_many.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Leased write on a durable key is rejected.
    let leased_durable = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/control/state".to_vec(),
            value: vec![1],
            lease: Some(7),
        }],
    };
    assert_eq!(
        leased_durable.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Writes outside the control prefix are rejected.
    let foreign = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![ControlWrite::Put {
            key: b"/quervant/v1/catalog/meta".to_vec(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(
        foreign.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Prefix compare is only allowed on the control root.
    let bad_prefix = ControlTxn {
        compares: vec![ControlCompare::PrefixVersionZero(b"/quervant/v1/".to_vec())],
        writes: ok.writes.clone(),
    };
    assert_eq!(
        bad_prefix.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Duplicate written keys are rejected.
    let duplicate = ControlTxn {
        compares: ok.compares.clone(),
        writes: vec![
            ControlWrite::Put {
                key: b"/quervant/v1/control/state".to_vec(),
                value: vec![1],
                lease: None,
            },
            ControlWrite::DeleteExact(b"/quervant/v1/control/state".to_vec()),
        ],
    };
    assert_eq!(
        duplicate.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn txn_presend_bounds() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let before = model_image(&connector.model.lock().unwrap());
    let e1 = epoch_key(NodeId::new(1).unwrap());
    let e2 = epoch_key(NodeId::new(2).unwrap());
    let writes = [term_key(), state_key(), e1.clone(), e2]
        .into_iter()
        .map(|key| ControlWrite::Put {
            key,
            value: vec![1],
            lease: None,
        })
        .collect::<Vec<_>>();
    let guard = vec![ControlCompare::VersionEq(leader_key(), 1)];
    for count in 1..=3 {
        assert!(
            ControlTxn {
                compares: guard.clone(),
                writes: writes[..count].to_vec(),
            }
            .validate()
            .is_ok()
        );
    }
    let over_count = ControlTxn {
        compares: guard,
        writes,
    };
    let keys = [meta_key(), term_key(), state_key(), e1];
    let write_key = state_key();
    let key_bytes = keys.iter().map(Vec::len).sum::<usize>() + write_key.len();
    let last = 262_144 - key_bytes - 3 * 65_536 - 1;
    assert!(last > 0 && last < 65_536);
    let make = |last_len: usize| ControlTxn {
        compares: keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                ControlCompare::ValueEq(
                    key.clone(),
                    vec![0u8; if index == 3 { last_len } else { 65_536 }],
                )
            })
            .collect(),
        writes: vec![ControlWrite::Put {
            key: write_key.clone(),
            value: vec![1],
            lease: None,
        }],
    };
    assert_eq!(key_bytes + 3 * 65_536 + last + 1, 262_144);
    assert!(make(last).validate().is_ok());
    let over_bytes = make(last + 1);
    for spec in [over_count, over_bytes] {
        assert_eq!(spec.validate().unwrap_err(), ControlError::CorruptMetadata);
        let invokes = connector.invocations().len();
        let polls = connector.calls().len();
        assert_eq!(
            store.submit(deadline(), spec, before.0).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        assert_eq!(connector.invocations().len(), invokes);
        assert_eq!(connector.calls().len(), polls);
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    }
}

#[tokio::test]
async fn range_response_admission() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let term_key = b"/quervant/v1/control/term".to_vec();
    let cases = [
        (RangeFault::WrongKey, ControlError::CorruptMetadata),
        (RangeFault::TwoPairs, ControlError::CorruptMetadata),
        (RangeFault::More, ControlError::CorruptMetadata),
        (RangeFault::WrongNative, ControlError::WrongCluster),
        (RangeFault::ZeroHeader, ControlError::Unavailable),
        (RangeFault::InvalidMetadata, ControlError::CorruptMetadata),
    ];
    for (fault, expected) in cases {
        connector.set_faults(Faults {
            range: Some((term_key.clone(), fault)),
            ..Faults::default()
        });
        assert_eq!(
            snapshot_of(&connector, None, None).await.unwrap_err(),
            expected,
            "fault {fault:?}"
        );
    }
    connector.set_faults(Faults::default());
    // D02 leased meta is rejected through the real bridge.
    {
        let mut raw = model.lock().unwrap();
        let lease = raw.grant(15).id;
        let at = raw.revision + 1;
        let meta = raw
            .current(b"/quervant/v1/catalog/meta")
            .unwrap()
            .value
            .clone();
        raw.put_at(at, b"/quervant/v1/catalog/meta".to_vec(), meta, lease);
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn control_record_relationships() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    // Term KV version must equal term+1.
    {
        let mut raw = model.lock().unwrap();
        let versions = raw
            .data
            .get_mut(b"/quervant/v1/control/term".as_slice())
            .unwrap();
        versions.last_mut().unwrap().version += 1;
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Restore a fresh fixture for the remaining relationships.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    // Only one of T/S present is corruption; both absent is NotInitialized.
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
        raw.delete_at(at, b"/quervant/v1/control/state");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::NotInitialized
    );
    // Orphan control keys with no T/S are corruption, never auto-init.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.delete_at(at, b"/quervant/v1/control/term");
        raw.delete_at(at, b"/quervant/v1/control/state");
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Leader term must agree with the durable term.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let lease = raw.current(b"/quervant/v1/control/leader").unwrap().lease;
        let leader = LeaderRecord {
            term: LeadershipTerm::new(2).unwrap(),
            coordinator_id: CoordinatorId::new(1).unwrap(),
            lease_id: lease,
        };
        let bytes = codec::encode_leader(&CID_BYTES, NATIVE, leader);
        raw.put_at(at, b"/quervant/v1/control/leader".to_vec(), bytes, lease);
    }
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[test]
fn state_structure_relationships() {
    let profile_a = profile(1, 1, RoleMask::READER, 2, 0, 1);
    let profile_b = profile(2, 1, RoleMask::READER, 2, 0, 1);
    let shard = |readers: Vec<ReaderRecord>| ShardRecord {
        shard_number: 0,
        writer: None,
        readers,
    };
    let managed = |shards: Vec<ShardRecord>| ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: [1; 32],
        shard_count: u32::try_from(shards.len()).unwrap(),
        routing_hash: 1,
        routing_version: 1,
        policy: policy(),
        shards,
    };
    let reader = |node: u64, rev: u64| ReaderRecord {
        node_id: NodeId::new(node).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(rev).unwrap(),
        mode: ReaderMode::Assign,
    };
    // Duplicate failure domains.
    let duplicate_domain = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![
            ProfileRecord {
                profile: profile_a,
                mode: NodeMode::Enabled,
            },
            ProfileRecord {
                profile: profile_b,
                mode: NodeMode::Enabled,
            },
        ],
        managed: vec![managed(vec![shard(vec![reader(1, 1), reader(2, 1)])])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &duplicate_domain);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Missing profile for an assignment.
    let missing_profile = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile_a,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed(vec![shard(vec![reader(2, 1)])])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &missing_profile);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Resource overbooking.
    let single_slot = profile(1, 1, RoleMask::READER, 1, 0, 1);
    let overbooked = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: single_slot,
            mode: NodeMode::Enabled,
        }],
        managed: vec![managed(vec![
            shard(vec![reader(1, 1)]),
            shard(vec![reader(1, 1)]),
        ])],
    };
    let bytes = codec::encode_state(&CID_BYTES, NATIVE, &overbooked);
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Shard sequence gap.
    let mut gap = managed(vec![shard(vec![])]);
    gap.shard_count = 2;
    gap.shards.push(ShardRecord {
        shard_number: 0,
        writer: None,
        readers: vec![],
    });
    let bytes = codec::encode_state(
        &CID_BYTES,
        NATIVE,
        &StateRecord {
            state_rev: 1,
            last_writing_term: 1,
            profiles: vec![],
            managed: vec![gap],
        },
    );
    assert_eq!(
        codec::decode_state(&bytes, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn orphan_node_keys_fail_closed() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        let epoch = codec::encode_epoch(
            &CID_BYTES,
            NATIVE,
            EpochRecord {
                node_id: NodeId::new(30).unwrap(),
                incarnation: Incarnation::new(1).unwrap(),
            },
        );
        raw.put_at(at, epoch_key(NodeId::new(30).unwrap()), epoch, 0);
    }
    assert_eq!(
        coord
            .configure_node(wide_profile(30, 30, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn state_revision_and_term_caps() {
    // Desired state at VERSION_CAP: any new change is LimitExceeded.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        (VERSION_CAP + 1) as i64,
    );
    let image = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(txn_invocations(&connector), txns, "no Txn at cap");
    assert_eq!(
        image,
        model_image(&connector.model.lock().unwrap()),
        "cap rejection writes nothing"
    );

    // CAP-1 accepts the last legal successor, then refuses the next change.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let capped = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store
            .snapshot(deadline(), None, None)
            .await
            .unwrap()
            .state
            .state_rev
    };
    assert_eq!(capped, VERSION_CAP);
    assert_eq!(
        coord
            .configure_node(profile(3, 3, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );

    // The scheduler path cannot mint CAP+1 either.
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
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: state.managed.clone(),
        },
        (VERSION_CAP + 1) as i64,
    );
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LimitExceeded);

    // Term: CAP-1 admits its last legal election. Resignation preserves
    // the durable CAP term and a fresh election cannot allocate a lease.
    let (model, _) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    {
        let mut raw = model.lock().unwrap();
        let at = raw.revision + 1;
        raw.put_at(
            at,
            term_key(),
            qctl(1, NATIVE, &f4_u64b(VERSION_CAP - 1)),
            0,
        );
        raw.data
            .get_mut(&term_key())
            .unwrap()
            .last_mut()
            .unwrap()
            .version = VERSION_CAP as i64;
    }
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == VERSION_CAP)
    );
    let acquired_image = model_image(&model.lock().unwrap());
    assert_delta_image(
        &before,
        &acquired_image,
        &f6_election_writes(VERSION_CAP, 1, 100),
        &[],
    );
    assert_eq!(acquired_image.1[&term_key()].version, i64::MAX);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(read_view(&connector).await.term(), VERSION_CAP);
    assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
    let resigned = model_image(&model.lock().unwrap());
    assert_delta_image(&acquired_image, &resigned, &[], &[leader_key()]);
    let mut fresh = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(2).unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(fresh.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), resigned);

    // Incarnation: actual final legal re-registration, then exact refusal.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    {
        let mut raw = model.lock().unwrap();
        let lease = raw
            .current(&live_key(NodeId::new(1).unwrap()))
            .unwrap()
            .lease;
        raw.expire(lease);
        let at = raw.revision + 1;
        let bytes = codec::encode_epoch(
            &CID_BYTES,
            NATIVE,
            EpochRecord {
                node_id: NodeId::new(1).unwrap(),
                incarnation: Incarnation::new(VERSION_CAP - 1).unwrap(),
            },
        );
        raw.put_at(at, epoch_key(NodeId::new(1).unwrap()), bytes, 0);
        let versions = raw
            .data
            .get_mut(&epoch_key(NodeId::new(1).unwrap()))
            .unwrap();
        versions.last_mut().unwrap().version = (VERSION_CAP - 1) as i64;
    }
    let mut fresh = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let n = NodeId::new(1).unwrap();
    let before = model_image(&model.lock().unwrap());
    let grants = grant_invocations(&connector);
    let txns = txn_invocations(&connector);
    assert!(
        matches!(fresh.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == VERSION_CAP)
    );
    let registered = model_image(&model.lock().unwrap());
    let epoch = [f4_u64b(1), f4_u64b(VERSION_CAP)].concat();
    let live = [
        f4_u64b(1),
        f4_u64b(VERSION_CAP),
        f4_u64b(102),
        f4_u64b(0),
        vec![1],
        f4_u16b(1),
        f4_u16b(0),
        vec![0],
    ]
    .concat();
    assert_delta_image(
        &before,
        &registered,
        &[
            (epoch_key(n), qctl(4, NATIVE, &epoch), 0),
            (live_key(n), qctl(5, NATIVE, &live), 102),
        ],
        &[],
    );
    assert_eq!(registered.1[&epoch_key(n)].version, VERSION_CAP as i64);
    assert_eq!(registered.1[&live_key(n)].version, 1);
    let view = read_view(&connector).await;
    assert_eq!(
        view.nodes()[0].live_incarnation().unwrap().get(),
        VERSION_CAP
    );
    assert_eq!(txn_invocations(&connector), txns + 1);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(fresh.leave().await.unwrap(), ChangeOutcome::Changed);
    let left = model_image(&model.lock().unwrap());
    assert_delta_image(&registered, &left, &[], &[live_key(n)]);
    let txns = txn_invocations(&connector);
    assert_eq!(fresh.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(grant_invocations(&connector), grants + 1);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&model.lock().unwrap()), left);
}

#[tokio::test]
async fn actual_response_and_lease_admission() {
    use super::super::etcd::checked_lease_header;
    for (fields, expected) in [
        (None, Err(KvFailure::InvalidResponse)),
        (Some((0, 1, 1)), Err(KvFailure::InvalidResponse)),
        (Some((1, 0, 1)), Err(KvFailure::InvalidResponse)),
        (Some((1, 1, 0)), Err(KvFailure::InvalidResponse)),
        (Some((1, 1, -1)), Err(KvFailure::InvalidResponse)),
        (Some((7, 2, 3)), Ok((7, 3))),
    ] {
        assert_eq!(checked_kv_header(fields), expected);
    }
    assert_eq!(
        checked_lease_header(None, 7),
        Err(ControlError::LeaseUncertain)
    );
    assert_eq!(
        checked_lease_header(Some((8, 1, 1)), 7),
        Err(ControlError::WrongCluster)
    );
    assert_eq!(
        checked_lease_header(Some((7, 0, 1)), 7),
        Err(ControlError::LeaseUncertain)
    );
    assert_eq!(checked_lease_header(Some((7, 1, 1)), 7), Ok((7, 1, 1)));

    let valid = LeaseReply {
        native: NATIVE,
        member: 1,
        revision: 1,
        id: 100,
        ttl: 15,
    };
    assert!(validate_lease_reply(valid, NATIVE, None).is_ok());
    assert_eq!(
        validate_lease_reply(valid, NATIVE, Some(101)).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(
            LeaseReply {
                native: NATIVE ^ 1,
                ..valid
            },
            NATIVE,
            None
        )
        .unwrap_err(),
        ControlError::WrongCluster
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { ttl: 14, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { id: 0, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );
    assert_eq!(
        validate_lease_reply(LeaseReply { member: 0, ..valid }, NATIVE, None).unwrap_err(),
        ControlError::LeaseUncertain
    );

    // Store routes malformed DTOs through the same validator.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    connector.script().push(
        ScriptInvocation::AnyGrant,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE ^ 1,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 15,
        }),
    );
    assert_eq!(
        store.grant(deadline()).await.unwrap_err(),
        ControlError::WrongCluster
    );
    connector.script().push(
        ScriptInvocation::AnyGrant,
        ScriptAction::Lease(LeaseReply {
            native: NATIVE,
            member: 1,
            revision: 1,
            id: 100,
            ttl: 14,
        }),
    );
    assert_eq!(
        store.grant(deadline()).await.unwrap_err(),
        ControlError::LeaseUncertain
    );
}

#[test]
fn control_txn_and_range_boundaries() {
    let compare = |key: &[u8]| {
        ControlTxn {
            compares: vec![ControlCompare::VersionEq(key.to_vec(), 0)],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate()
    };
    assert!(compare(b"/quervant/v1/control/term").is_ok());
    assert!(compare(b"/quervant/v1/control/state").is_ok());
    assert!(compare(b"/quervant/v1/control/leader").is_ok());
    assert!(compare(b"/quervant/v1/control/nodes/0000000000000001/epoch").is_ok());
    assert!(compare(b"/quervant/v1/control/nodes/0000000000000001/live").is_ok());
    for bad in [
        b"/quervant/v1/control/nodes/foo/live".as_slice(),
        b"/quervant/v1/control/nodes/000000000000000A/live".as_slice(),
        b"/quervant/v1/control/nodes/000000000000001/live".as_slice(),
        b"/quervant/v1/control/nodes/00000000000000001/live".as_slice(),
        b"/quervant/v1/control/other".as_slice(),
        b"/quervant/v1/catalog/indexes/0000000000000001".as_slice(),
    ] {
        assert_eq!(
            compare(bad).unwrap_err(),
            ControlError::CorruptMetadata,
            "{bad:?}"
        );
    }
    // Lease policy: only leader/live may be leased; deletes only leader/live.
    let leased = |key: &[u8], lease: Option<i64>| ControlTxn {
        compares: vec![ControlCompare::VersionEq(
            b"/quervant/v1/control/leader".to_vec(),
            0,
        )],
        writes: vec![ControlWrite::Put {
            key: key.to_vec(),
            value: vec![1],
            lease,
        }],
    };
    assert_eq!(
        leased(b"/quervant/v1/control/state", Some(1))
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        leased(b"/quervant/v1/control/live", Some(1))
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert!(
        leased(b"/quervant/v1/control/leader", Some(1))
            .validate()
            .is_ok()
    );
    assert_eq!(
        leased(b"/quervant/v1/control/leader", None)
            .validate()
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: vec![ControlCompare::VersionEq(
                b"/quervant/v1/control/term".to_vec(),
                0
            )],
            writes: vec![ControlWrite::DeleteExact(
                b"/quervant/v1/control/term".to_vec()
            )],
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        ControlTxn {
            compares: vec![ControlCompare::LeaseEq(
                b"/quervant/v1/control/term".to_vec(),
                1
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
    // 96 distinct canonical compares are allowed; 97 are not.
    let mut compares: Vec<ControlCompare> = (1..=96u64)
        .map(|node| {
            ControlCompare::VersionEq(
                format!("/quervant/v1/control/nodes/{node:016x}/epoch").into_bytes(),
                0,
            )
        })
        .collect();
    let spec = ControlTxn {
        compares: compares.clone(),
        writes: vec![ControlWrite::Put {
            key: state_key(),
            value: vec![1],
            lease: None,
        }],
    };
    assert!(spec.validate().is_ok());
    compares.push(ControlCompare::VersionEq(
        b"/quervant/v1/control/nodes/0000000000000097/epoch".to_vec(),
        0,
    ));
    assert_eq!(
        ControlTxn {
            compares,
            writes: spec.writes
        }
        .validate()
        .unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn control_context_and_codec() {
    fn mutate_record(model: &mut Model, key: &[u8], mutate: impl FnOnce(&mut Vec<u8>)) {
        let versions = model.data.get_mut(key).unwrap();
        let last = versions.last_mut().unwrap();
        mutate(&mut last.value);
        let signed = resign(&last.value);
        last.value = signed;
    }

    // last_writing_term beyond the durable term.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: 2,
            last_writing_term: 2,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        3,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A zero coordinator id in a well-framed leader body is corruption, not input.
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &leader_key(),
        |value| {
            value[12 + 24 + 8..12 + 24 + 16].fill(0);
        },
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A zero node id in an epoch body is corruption.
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
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &epoch_key(NodeId::new(1).unwrap()),
        |value| value[12 + 24..12 + 32].fill(0),
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Advertised roles outside the immutable profile.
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
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &live_key(NodeId::new(1).unwrap()),
        |value| value[12 + 56] = 3,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // A future assignment incarnation is corruption.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let mut state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    state.state_rev += 1;
    state.last_writing_term = 1;
    state.managed[0].shards[0].readers[0].incarnation = Incarnation::new(2).unwrap();
    state.managed[0].shards[0].readers[0].assignment_rev =
        AssignmentRevision::new(state.state_rev).unwrap();
    force_state(
        &mut connector.model.lock().unwrap(),
        &state,
        (state.state_rev + 1) as i64,
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );

    // An exact Released report while the assignment is still Assign is corruption.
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
    node.report(ReportRequest::new(id1(), 0, rev, inc, ReaderReport::Bootstrapping).unwrap())
        .await
        .unwrap();
    mutate_record(
        &mut connector.model.lock().unwrap(),
        &live_key(NodeId::new(1).unwrap()),
        |value| {
            // V body: common24 + node8 + inc8 + lease8 + seq8 + roles1 + major2
            // + minor2 + count1 = 62; report phase at 62+20.
            let phase = 12 + 62 + 20;
            value[phase] = 3;
            value[phase + 1..phase + 9].fill(0);
            value[phase + 9..phase + 41].fill(0);
        },
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[test]
fn range_txn_and_codec_bounds() {
    // Empty record values are invalid; 65536 is the structural maximum.
    for (len, expected) in [
        (0usize, Some(ControlError::CorruptMetadata)),
        (65_536, None),
        (65_537, Some(ControlError::CorruptMetadata)),
    ] {
        let value = vec![0u8; len];
        let compare = ControlTxn {
            compares: vec![ControlCompare::ValueEq(
                b"/quervant/v1/control/leader".to_vec(),
                value.clone(),
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: vec![1],
                lease: None,
            }],
        }
        .validate();
        match expected {
            None => assert!(compare.is_ok(), "ValueEq {len}"),
            Some(error) => assert_eq!(compare.unwrap_err(), error),
        }
        let put = ControlTxn {
            compares: vec![ControlCompare::VersionEq(
                b"/quervant/v1/control/leader".to_vec(),
                0,
            )],
            writes: vec![ControlWrite::Put {
                key: state_key(),
                value: value.clone(),
                lease: None,
            }],
        }
        .validate();
        match expected {
            None => assert!(put.is_ok(), "Put {len}"),
            Some(error) => assert_eq!(put.unwrap_err(), error),
        }
    }
    // A zero logical CID is malformed known content, not a foreign cluster.
    let mut term = codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: 0 });
    term[12..28].fill(0);
    let term = resign(&term);
    assert_eq!(
        codec::decode_term(&term, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn store_range_admission() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let revision = connector.model.lock().unwrap().revision;
    let key = b"/quervant/v1/control/term".to_vec();
    let spec = RangeSpec::exact(key.clone(), Some(revision));
    let pair = KvPair {
        key: key.clone(),
        value: vec![1],
        create_revision: 1,
        mod_revision: revision,
        version: 1,
        lease: 0,
    };
    let cases = [
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            None,
        ),
        (
            RangeReply {
                native_cluster_id: 0,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            Some(ControlError::Unavailable),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE ^ 1,
                revision,
                pairs: vec![pair.clone()],
                more: false,
            },
            Some(ControlError::WrongCluster),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: 0,
                pairs: vec![],
                more: false,
            },
            Some(ControlError::Unavailable),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    value: Vec::new(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    key: b"/quervant/v1/control/other".to_vec(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone(), pair.clone()],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision - 1,
                pairs: vec![KvPair {
                    mod_revision: revision - 1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    create_revision: 0,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    create_revision: revision,
                    mod_revision: revision - 1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    version: 0,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    lease: -1,
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    value: vec![0u8; 65_537],
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![KvPair {
                    key: Vec::new(),
                    ..pair.clone()
                }],
                more: false,
            },
            Some(ControlError::CorruptMetadata),
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![pair.clone()],
                more: true,
            },
            Some(ControlError::CorruptMetadata),
        ),
    ];
    for (reply, expected) in cases {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply),
        );
        match expected {
            None => assert!(store.range(deadline(), spec.clone()).await.is_ok()),
            Some(error) => {
                assert_eq!(
                    store.range(deadline(), spec.clone()).await.unwrap_err(),
                    error
                )
            }
        }
        connector.script().assert_done();
    }
}

#[tokio::test]
async fn counter_and_inventory_caps() {
    // set_mode at cap is rejected; CAP-1 commits exactly CAP.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        (VERSION_CAP + 1) as i64,
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(txn_invocations(&connector), txns);
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let state = {
        let backend = connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap().state
    };
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: state.profiles.clone(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let view = read_view(&connector).await;
    assert_eq!(view.state_revision(), VERSION_CAP);
    assert_eq!(view.nodes()[0].mode(), NodeMode::Draining);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
}

#[tokio::test]
async fn record_context_and_pruning() {
    let mut model = Model::new();
    let indexes = seed_indexes(&mut model, &[(1, 1), (2, 1)]);
    let model = Arc::new(Mutex::new(model));
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord
        .manage_index(indexes[0].0, policy_one())
        .await
        .unwrap();
    coord
        .manage_index(indexes[1].0, policy_one())
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    for _ in 0..12 {
        let view = read_view(&connector).await;
        let placed = view
            .managed()
            .iter()
            .filter(|managed| {
                managed
                    .shards()
                    .first()
                    .is_some_and(|shard| !shard.readers().is_empty())
            })
            .count();
        if placed == 2 {
            break;
        }
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()
            .iter()
            .filter(|managed| managed
                .shards()
                .first()
                .is_some_and(|shard| !shard.readers().is_empty()))
            .count(),
        2,
        "both indexes have readers"
    );
    report_ready_for(&connector, &mut node, indexes[0].0).await;
    report_ready_for(&connector, &mut node, indexes[1].0).await;
    let state_before = model
        .lock()
        .unwrap()
        .current(&state_key())
        .unwrap()
        .value
        .clone();
    replace_schema_index1(&mut model.lock().unwrap(), &simple_schema_u64());
    let view = read_view(&connector).await;
    assert!(
        !view
            .managed()
            .iter()
            .find(|managed| managed.index_id() == indexes[0].0)
            .unwrap()
            .catalog_current()
    );
    // A matching no-op on beta leaves the whole V (including stale alpha) intact.
    let beta_view = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == indexes[1].0)
        .unwrap();
    let beta = beta_view.shards()[0].readers()[0].assignment();
    let before_live = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    node.report(
        ReportRequest::new(
            indexes[1].0,
            0,
            beta.assignment_revision(),
            beta.incarnation(),
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        before_live,
        model
            .lock()
            .unwrap()
            .current(&live_key(NodeId::new(1).unwrap()))
            .unwrap()
            .value
            .clone(),
        "no-op preserves stale rows"
    );
    // An accepted beta advance prunes only the invalidated alpha report.
    node.report(
        ReportRequest::new(
            indexes[1].0,
            0,
            beta.assignment_revision(),
            beta.incarnation(),
            ReaderReport::ReportedReady {
                generation: 8,
                manifest_digest: [0x72; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let live = model
        .lock()
        .unwrap()
        .current(&live_key(NodeId::new(1).unwrap()))
        .unwrap()
        .value
        .clone();
    let decoded = codec::decode_live(&live, &CID_BYTES, NATIVE).unwrap();
    assert_eq!(decoded.reports.len(), 1);
    assert_eq!(decoded.reports[0].index_id, indexes[1].0);
    assert!(matches!(
        decoded.reports[0].report,
        ReaderReport::ReportedReady { generation: 8, .. }
    ));
    assert_eq!(
        state_before,
        model
            .lock()
            .unwrap()
            .current(&state_key())
            .unwrap()
            .value
            .clone(),
        "pruning does not write S"
    );
    // One reconcile resets only alpha.
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let beta_view = view
        .managed()
        .iter()
        .find(|managed| managed.index_id() == indexes[1].0)
        .unwrap();
    assert!(beta_view.catalog_current());
    assert_eq!(beta_view.shards()[0].readers().len(), 1);
}

#[test]
fn all_kind_corruption() {
    fn mutate(frame: &[u8], offset: usize, value: u8) -> Vec<u8> {
        let mut out = frame.to_vec();
        out[offset] = value;
        resign(&out)
    }
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile_tail() -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(1));
        out.push(3);
        out.push(1);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn managed_tail() -> Vec<u8> {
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
        out.push(1);
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.push(1);
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.extend(u64b(1));
        out.push(1);
        out
    }
    let term = qctl(1, NATIVE, &0u64.to_be_bytes());
    let mut state_tail = Vec::new();
    state_tail.extend(u64b(1));
    state_tail.extend(u64b(1));
    state_tail.push(1);
    state_tail.extend(profile_tail());
    state_tail.push(1);
    state_tail.extend(managed_tail());
    let state = qctl(2, NATIVE, &state_tail);
    let leader = qctl(
        3,
        NATIVE,
        &[1u64.to_be_bytes(), 1u64.to_be_bytes(), 100u64.to_be_bytes()].concat(),
    );
    let epoch = qctl(
        4,
        NATIVE,
        &[1u64.to_be_bytes(), 1u64.to_be_bytes()].concat(),
    );
    let mut live_tail = Vec::new();
    live_tail.extend(u64b(1));
    live_tail.extend(u64b(1));
    live_tail.extend(u64b(101));
    live_tail.extend(u64b(1));
    live_tail.push(3);
    live_tail.extend(u16b(1));
    live_tail.extend(u16b(0));
    live_tail.push(1);
    live_tail.extend(u64b(1));
    live_tail.extend(u32b(0));
    live_tail.extend(u64b(1));
    live_tail.push(2);
    live_tail.extend(u64b(7));
    live_tail.extend_from_slice(&[0x71; 32]);
    let live = qctl(5, NATIVE, &live_tail);
    type DecodeFn = fn(&[u8], &[u8; 16], u64) -> ControlResult<()>;
    let kinds: [(&[u8], DecodeFn, u8); 5] = [
        (
            &term,
            |bytes, cid, native| codec::decode_term(bytes, cid, native).map(|_| ()),
            1,
        ),
        (
            &state,
            |bytes, cid, native| codec::decode_state(bytes, cid, native).map(|_| ()),
            2,
        ),
        (
            &leader,
            |bytes, cid, native| codec::decode_leader(bytes, cid, native).map(|_| ()),
            3,
        ),
        (
            &epoch,
            |bytes, cid, native| codec::decode_epoch(bytes, cid, native).map(|_| ()),
            4,
        ),
        (
            &live,
            |bytes, cid, native| codec::decode_live(bytes, cid, native).map(|_| ()),
            5,
        ),
    ];
    for (frame, decode, kind) in kinds {
        if let Err(error) = decode(frame, &CID_BYTES, NATIVE) {
            panic!("kind={kind} baseline decode error: {error:?}");
        }
        for cut in 0..frame.len() {
            assert_eq!(
                decode(&frame[..cut], &CID_BYTES, NATIVE).unwrap_err(),
                ControlError::CorruptMetadata,
                "kind={kind} cut={cut}"
            );
        }
        let mut extra = frame.to_vec();
        extra.push(0);
        assert_eq!(
            decode(&extra, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut magic = frame.to_vec();
        magic[0] ^= 0xff;
        assert_eq!(
            decode(&magic, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut length = frame.to_vec();
        length[8..12].copy_from_slice(&(u32::MAX).to_be_bytes());
        assert_eq!(
            decode(&length, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let reserved = mutate(frame, 7, 1);
        assert_eq!(
            decode(&reserved, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut checksum = frame.to_vec();
        let last = checksum.len() - 1;
        checksum[last] ^= 0x01;
        assert_eq!(
            decode(&checksum, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let wrong_kind = mutate(frame, 6, if kind == 1 { 2 } else { 1 });
        assert_eq!(
            decode(&wrong_kind, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::CorruptMetadata
        );
        let mut version = frame.to_vec();
        version[4..6].copy_from_slice(&2u16.to_be_bytes());
        let version = resign(&version);
        assert_eq!(
            decode(&version, &CID_BYTES, NATIVE).unwrap_err(),
            ControlError::UnsupportedFormat
        );
    }
    // A valid-checksum frame at the size cap is rejected before body decode.
    let body_len = 32_769 - 44;
    let mut body = vec![0u8; body_len];
    body[..16].copy_from_slice(&CID_BYTES);
    body[16..24].copy_from_slice(&NATIVE.to_be_bytes());
    let frame = qctl(1, NATIVE, &body[24..]);
    assert_eq!(frame.len(), 32_769);
    assert_eq!(
        codec::decode_term(&frame, &CID_BYTES, NATIVE).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn managed_inventory_cap() {
    let mut model = Model::new();
    let specs: Vec<(u64, u32)> = (1..=17u64).map(|id| (id, 1)).collect();
    let indexes = seed_indexes(&mut model, &specs);
    let connector = FakeConnector::new(Arc::new(Mutex::new(model)));
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    for index in &indexes[..16] {
        assert_eq!(
            coord.manage_index(index.0, policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
    }
    let before = read_view(&connector).await.state_revision();
    assert_eq!(
        coord
            .manage_index(indexes[16].0, policy_one())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        read_view(&connector).await.state_revision(),
        before,
        "no partial write"
    );
}

#[tokio::test]
async fn remaining_caps() {
    // Configure: CAP-1 -> CAP; a new profile is refused, an identical one is not.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: Vec::new(),
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    let p = profile(1, 1, RoleMask::READER, 2, 0, 1);
    assert_eq!(
        coord.configure_node(p).await.unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(VERSION_CAP, 1, &[f6_profile(1, 1, 1, 2, 0, 1, 1)], None),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord.configure_node(p).await.unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);

    // SetMode: exercise the final valid transition before refusal.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: vec![ProfileRecord {
                profile: p,
                mode: NodeMode::Enabled,
            }],
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    let n = NodeId::new(1).unwrap();
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Draining).await.unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(VERSION_CAP, 1, &[f6_profile(1, 1, 1, 2, 0, 1, 2)], None),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Enabled).await.unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord.set_node_mode(n, NodeMode::Draining).await.unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);

    // Manage: use two genuinely admitted D02 entries, not an invalid ID.
    let mut raw = Model::new();
    let indexes = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
    let (connector, mut coord) = acquired(Arc::new(Mutex::new(raw))).await;
    force_state(
        &mut connector.model.lock().unwrap(),
        &StateRecord {
            state_rev: VERSION_CAP - 1,
            last_writing_term: 1,
            profiles: vec![ProfileRecord {
                profile: p,
                mode: NodeMode::Enabled,
            }],
            managed: Vec::new(),
        },
        VERSION_CAP as i64,
    );
    let before = model_image(&connector.model.lock().unwrap());
    assert_eq!(
        coord
            .manage_index(indexes[0].0, policy_one())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f6_state(
                VERSION_CAP,
                1,
                &[f6_profile(1, 1, 1, 2, 0, 1, 1)],
                Some(f4_managed_tail(None, &[])),
            ),
        ),
        0,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord
            .manage_index(indexes[1].0, policy_one())
            .await
            .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        coord
            .manage_index(indexes[0].0, policy_one())
            .await
            .unwrap(),
        ChangeOutcome::Unchanged
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);

    // Report: valid prior Ready7, CAP-1 -> CAP for Ready8; Ready9 refuses.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(connector.clone(), n, advert(RoleMask::BOTH));
    node.tick().await.unwrap();
    coord.tick().await.unwrap();
    coord.tick().await.unwrap();
    let request = |report| {
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(4).unwrap(),
            Incarnation::new(1).unwrap(),
            report,
        )
        .unwrap()
    };
    assert_eq!(
        node.report(request(ReaderReport::Bootstrapping))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        node.report(request(ReaderReport::ReportedReady {
            generation: 7,
            manifest_digest: [0x71; 32]
        }))
        .await
        .unwrap(),
        ChangeOutcome::Changed
    );
    let key = live_key(n);
    {
        let mut raw = connector.model.lock().unwrap();
        let record = raw.current(&key).unwrap();
        assert_eq!(record.lease, 101);
        let mut live = codec::decode_live(&record.value, &CID_BYTES, NATIVE).unwrap();
        live.report_seq = VERSION_CAP - 1;
        let at = raw.revision + 1;
        raw.put_at(
            at,
            key.clone(),
            codec::encode_live(&CID_BYTES, NATIVE, &live),
            101,
        );
        raw.data.get_mut(&key).unwrap().last_mut().unwrap().version = VERSION_CAP as i64;
    }
    let before = model_image(&connector.model.lock().unwrap());
    let ready8 = request(ReaderReport::ReportedReady {
        generation: 8,
        manifest_digest: [0x72; 32],
    });
    assert_eq!(node.report(ready8).await.unwrap(), ChangeOutcome::Changed);
    let after = model_image(&connector.model.lock().unwrap());
    let writes = [(
        key.clone(),
        qctl(
            5,
            NATIVE,
            &f4_live_tail(101, VERSION_CAP, &[(0, 4, 2, 8, [0x72; 32])]),
        ),
        101,
    )];
    assert_delta_image(&before, &after, &writes, &[]);
    assert_eq!(after.1[&key].version, i64::MAX);
    assert_eq!(
        read_view(&connector).await.managed()[0].shards()[0].readers()[0].observed(),
        ObservedReader::ReportedReady {
            generation: 8,
            manifest_digest: [0x72; 32]
        }
    );
    let txns = txn_invocations(&connector);
    assert_eq!(
        node.report(request(ReaderReport::ReportedReady {
            generation: 9,
            manifest_digest: [0x73; 32]
        }))
        .await
        .unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(node.report(ready8).await.unwrap(), ChangeOutcome::Unchanged);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), after);
}

#[test]
fn record_context_negatives() {
    fn u16b(v: u16) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u32b(v: u32) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn u64b(v: u64) -> Vec<u8> {
        v.to_be_bytes().to_vec()
    }
    fn profile(id: u64, domain: u32, mode: u8) -> Vec<u8> {
        let mut out = u64b(id);
        out.extend(u32b(domain));
        out.push(3);
        out.push(mode);
        out.push(2);
        out.push(2);
        out.push(1);
        out.extend(u16b(12));
        out.extend(u16b(16));
        out
    }
    fn managed(id: u64) -> Vec<u8> {
        let sha = *SchemaDescriptor::from_schema(&simple_schema())
            .unwrap()
            .sha();
        let mut out = u64b(id);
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
        out.push(0);
        out.push(0);
        out
    }
    fn state(profiles: &[Vec<u8>], managed: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.push(u8::try_from(profiles.len()).unwrap());
        for p in profiles {
            out.extend_from_slice(p);
        }
        out.push(u8::try_from(managed.len()).unwrap());
        for m in managed {
            out.extend_from_slice(m);
        }
        out
    }
    fn report(shard: u32, rev: u64, phase: u8, generation: u64, digest: [u8; 32]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u32b(shard));
        out.extend(u64b(rev));
        out.push(phase);
        out.extend(u64b(generation));
        out.extend_from_slice(&digest);
        out
    }
    fn live(reports: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u64b(1);
        out.extend(u64b(1));
        out.extend(u64b(101));
        out.extend(u64b(2));
        out.push(3);
        out.extend(u16b(1));
        out.extend(u16b(0));
        out.push(u8::try_from(reports.len()).unwrap());
        for r in reports {
            out.extend_from_slice(r);
        }
        out
    }
    let decode_state = |tail: Vec<u8>| {
        codec::decode_state(&qctl(2, NATIVE, &tail), &CID_BYTES, NATIVE).map(|_| ())
    };
    let decode_live =
        |tail: Vec<u8>| codec::decode_live(&qctl(5, NATIVE, &tail), &CID_BYTES, NATIVE).map(|_| ());

    assert!(decode_state(state(&[profile(1, 1, 1), profile(2, 2, 1)], &[managed(1)])).is_ok());
    assert_eq!(
        decode_state(state(&[profile(2, 2, 1), profile(1, 1, 1)], &[managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_state(state(&[profile(1, 1, 1)], &[managed(2), managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_state(state(&[profile(1, 1, 0)], &[managed(1)])).unwrap_err(),
        ControlError::CorruptMetadata
    );

    let ready7 = report(0, 1, 2, 7, [0x71; 32]);
    let ready8 = report(0, 2, 2, 8, [0x72; 32]);
    assert!(decode_live(live(&[ready7.clone(), report(1, 1, 2, 7, [0x73; 32])])).is_ok());
    assert_eq!(
        decode_live(live(&[report(1, 1, 2, 7, [0x73; 32]), ready7.clone()])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_live(live(&[ready7.clone(), ready8])).unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(
        decode_live(live(&[report(0, 1, 0, 0, [0u8; 32])])).unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn range_prefix_and_headers() {
    let (connector, _coord) = acquired(model_with_catalog(1).0).await;
    let backend = connector.connect(0, deadline()).await.unwrap();
    let mut store = Store::new(backend, cid(), NATIVE);
    let before = model_image(&connector.model.lock().unwrap());
    let revision = before.0;
    let txns = txn_invocations(&connector);
    let prefix = b"/quervant/v1/control/".to_vec();
    let spec = RangeSpec::prefix(&prefix, Some(revision), 2);
    let pair = |key: &[u8]| KvPair {
        key: key.to_vec(),
        value: vec![1],
        create_revision: 1,
        mod_revision: revision,
        version: 1,
        lease: 0,
    };
    // Sorted pair and empty result are admitted.
    for reply in [
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/state"),
                pair(b"/quervant/v1/control/term"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: Vec::new(),
            more: false,
        },
    ] {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply.clone()),
        );
        assert_eq!(store.range(deadline(), spec.clone()).await.unwrap(), reply);
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
    let invalid = [
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/term"),
                pair(b"/quervant/v1/control/state"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/state"),
                pair(b"/quervant/v1/control/state"),
            ],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![pair(b"/quervant/v1/catalog/meta")],
            more: false,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![pair(b"/quervant/v1/control/state")],
            more: true,
        },
        RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs: vec![
                pair(b"/quervant/v1/control/a"),
                pair(b"/quervant/v1/control/b"),
                pair(b"/quervant/v1/control/c"),
            ],
            more: false,
        },
    ];
    for reply in invalid {
        connector.script().push(
            ScriptInvocation::Range(spec.clone()),
            ScriptAction::RangeReply(reply),
        );
        assert_eq!(
            store.range(deadline(), spec.clone()).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
    // Header/relation negatives on an exact read.
    let exact = RangeSpec::exact(b"/quervant/v1/control/term".to_vec(), Some(revision));
    for (reply, expected) in [
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: -1,
                pairs: Vec::new(),
                more: false,
            },
            ControlError::Unavailable,
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision - 1,
                pairs: vec![KvPair {
                    mod_revision: revision - 1,
                    ..pair(b"/quervant/v1/control/term")
                }],
                more: false,
            },
            ControlError::CorruptMetadata,
        ),
        (
            RangeReply {
                native_cluster_id: NATIVE,
                revision: revision + 1,
                pairs: vec![KvPair {
                    mod_revision: revision + 1,
                    ..pair(b"/quervant/v1/control/term")
                }],
                more: false,
            },
            ControlError::CorruptMetadata,
        ),
    ] {
        connector.script().push(
            ScriptInvocation::Range(exact.clone()),
            ScriptAction::RangeReply(reply),
        );
        assert_eq!(
            store.range(deadline(), exact.clone()).await.unwrap_err(),
            expected
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }

    let latest = RangeSpec::exact(term_key(), None);
    for pairs in [vec![], vec![pair(&term_key())]] {
        let reply = RangeReply {
            native_cluster_id: NATIVE,
            revision,
            pairs,
            more: false,
        };
        connector.script().push(
            ScriptInvocation::Range(latest.clone()),
            ScriptAction::RangeReply(reply.clone()),
        );
        assert_eq!(
            store.range(deadline(), latest.clone()).await.unwrap(),
            reply
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }

    // Keep the overlong returned key within the requested prefix so only
    // the key-length bound is violated.
    let mut long_key = prefix.clone();
    long_key.resize(257, b'x');
    for (request, bad_pair) in [
        (spec, pair(&long_key)),
        (
            latest,
            KvPair {
                value: vec![1; 65_537],
                ..pair(&term_key())
            },
        ),
    ] {
        connector.script().push(
            ScriptInvocation::Range(request.clone()),
            ScriptAction::RangeReply(RangeReply {
                native_cluster_id: NATIVE,
                revision,
                pairs: vec![bad_pair],
                more: false,
            }),
        );
        assert_eq!(
            store.range(deadline(), request).await.unwrap_err(),
            ControlError::CorruptMetadata
        );
        connector.script().assert_done();
        assert_eq!(model_image(&connector.model.lock().unwrap()), before);
        assert_eq!(txn_invocations(&connector), txns);
    }
}

#[test]
fn constructors_and_error_map() {
    // IDs.
    for id in [0u64, 1, u64::MAX] {
        if id == 0 {
            assert_eq!(NodeId::new(id).unwrap_err(), ControlError::InvalidInput);
            assert_eq!(
                CoordinatorId::new(id).unwrap_err(),
                ControlError::InvalidInput
            );
        } else {
            assert_eq!(NodeId::new(id).unwrap().get(), id);
            assert_eq!(CoordinatorId::new(id).unwrap().get(), id);
        }
    }
    assert_eq!(NodeId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(NodeId::parse("ffffffffffffffff").unwrap().get(), u64::MAX);
    assert_eq!(CoordinatorId::parse("0000000000000001").unwrap().get(), 1);
    assert_eq!(
        CoordinatorId::parse("ffffffffffffffff").unwrap().get(),
        u64::MAX
    );
    for text in [
        "0000000000000000",
        "000000000000001",
        "00000000000000001",
        "000000000000000A",
        "000000000000000g",
    ] {
        assert_eq!(
            NodeId::parse(text).unwrap_err(),
            ControlError::InvalidInput,
            "{text}"
        );
        assert_eq!(
            CoordinatorId::parse(text).unwrap_err(),
            ControlError::InvalidInput,
            "{text}"
        );
    }
    macro_rules! bounded_identity {
        ($kind:ident) => {
            for invalid in [0, VERSION_CAP + 1] {
                assert_eq!($kind::new(invalid).unwrap_err(), ControlError::InvalidInput);
            }
            for valid in [1, VERSION_CAP - 1, VERSION_CAP] {
                assert_eq!($kind::new(valid).unwrap().get(), valid);
            }
            assert_eq!(
                $kind::new(VERSION_CAP - 1)
                    .unwrap()
                    .checked_next()
                    .unwrap()
                    .get(),
                VERSION_CAP
            );
            assert_eq!(
                $kind::new(VERSION_CAP).unwrap().checked_next().unwrap_err(),
                ControlError::LimitExceeded
            );
        };
    }
    bounded_identity!(LeadershipTerm);
    bounded_identity!(Incarnation);
    bounded_identity!(AssignmentRevision);

    // Capacity/profile.
    let capacity = NodeCapacity::new(2, 2, 1, 12, 16).unwrap();
    assert_eq!(
        (
            capacity.reader_slots(),
            capacity.writer_slots(),
            capacity.bootstrap_slots(),
            capacity.memory_units(),
            capacity.disk_units()
        ),
        (2, 2, 1, 12, 16)
    );
    for (r, w, b, m, d) in [
        (33, 2, 1, 12, 16),
        (2, 33, 1, 12, 16),
        (2, 2, 33, 12, 16),
        (2, 2, 1, 0, 16),
        (2, 2, 1, 12, 0),
        (2, 2, 1, 4097, 16),
        (2, 2, 1, 12, 4097),
    ] {
        assert_eq!(
            NodeCapacity::new(r, w, b, m, d).unwrap_err(),
            ControlError::InvalidInput
        );
    }
    assert_eq!(
        FailureDomain::new(0).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(RoleMask::new(0).unwrap_err(), ControlError::InvalidInput);
    assert_eq!(RoleMask::new(4).unwrap_err(), ControlError::InvalidInput);
    for (roles, r, w, b) in [
        (RoleMask::BOTH, 0, 2, 1),
        (RoleMask::BOTH, 2, 0, 1),
        (RoleMask::BOTH, 2, 2, 0),
        (RoleMask::BOTH, 1, 2, 2),
        (RoleMask::READER, 2, 1, 1),
        (RoleMask::WRITER, 1, 2, 0),
        (RoleMask::WRITER, 0, 2, 1),
    ] {
        assert_eq!(
            NodeProfile::new(
                NodeId::new(1).unwrap(),
                FailureDomain::new(1).unwrap(),
                roles,
                NodeCapacity::new(r, w, b, 12, 16).unwrap(),
            )
            .unwrap_err(),
            ControlError::InvalidInput
        );
    }
    let both = profile(1, 1, RoleMask::BOTH, 2, 2, 1);
    assert_eq!(both.node_id().get(), 1);
    assert_eq!(both.roles(), RoleMask::BOTH);
    assert_eq!(both.capacity().reader_slots(), 2);

    // Policy.
    let policy = PlacementPolicy::new(2, 2, 3, 3, 4).unwrap();
    assert_eq!(
        (
            policy.readers(),
            policy.reader_mem(),
            policy.reader_disk(),
            policy.writer_mem(),
            policy.writer_disk()
        ),
        (2, 2, 3, 3, 4)
    );
    for (t, rm, rd, wm, wd) in [
        (0, 2, 3, 3, 4),
        (3, 2, 3, 3, 4),
        (2, 0, 3, 3, 4),
        (2, 4097, 3, 3, 4),
        (2, 2, 0, 3, 4),
        (2, 2, 4097, 3, 4),
        (2, 2, 3, 0, 4),
        (2, 2, 3, 4097, 4),
        (2, 2, 3, 3, 0),
        (2, 2, 3, 3, 4097),
    ] {
        assert_eq!(
            PlacementPolicy::new(t, rm, rd, wm, wd).unwrap_err(),
            ControlError::InvalidInput
        );
    }

    // Status map.
    use crate::catalog::kv::KvFailure;
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::deadline_exceeded("x")),
        KvFailure::Deadline
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::permission_denied("x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::unauthenticated("x")),
        KvFailure::PermissionDenied
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::unavailable("x")),
        KvFailure::Unavailable
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::out_of_range(
            "etcdserver: mvcc: required revision has been compacted"
        )),
        KvFailure::Compacted
    );
    assert_eq!(
        crate::catalog::etcd::map_status(&tonic::Status::out_of_range("other")),
        KvFailure::InvalidResponse
    );
    let denied = crate::catalog::etcd::map_status(&tonic::Status::permission_denied(
        "F6-private-upstream-sentinel",
    ));
    assert_eq!(denied, KvFailure::PermissionDenied);
    assert!(!format!("{denied:?}").contains("F6-private-upstream-sentinel"));
    assert!(
        !ControlError::PermissionDenied
            .to_string()
            .contains("F6-private-upstream-sentinel")
    );
}
