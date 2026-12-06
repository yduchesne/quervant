//! Control-plane placement tests.

use super::*;

#[tokio::test]
async fn priority_and_stickiness() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 2))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();

    // Drive to a fully satisfied placement; the first writer must be A.
    let mut first_writer = None;
    for _ in 0..6 {
        match coord.tick().await.unwrap() {
            CoordinatorTick::Changed { .. } => {
                if first_writer.is_none() {
                    first_writer = read_view(&connector).await.managed()[0].shards()[0].writer();
                }
            }
            _ => break,
        }
    }
    let view = read_view(&connector).await;
    assert_eq!(
        view.managed()[0].shards()[0].writer().unwrap().node_id(),
        NodeId::new(1).unwrap()
    );
    assert_eq!(first_writer.unwrap().node_id(), NodeId::new(1).unwrap());
    // Stable once fully satisfied.
    let before = connector.txn_calls();
    let stable = coord.tick().await.unwrap();
    assert!(matches!(stable, CoordinatorTick::Stable { .. }));
    assert_eq!(connector.txn_calls(), before);
    // With alpha's writer already present, beta's missing writer takes
    // precedence over alpha's first missing reader (global P0 before P1).
    use super::super::scheduler::{Step, apply_step, choose_step};
    let mut raw = Model::new();
    let indexes = seed_indexes(&mut raw, &[(1, 1), (2, 1)]);
    let model = Arc::new(Mutex::new(raw));
    let (connector, mut coord) = acquired(model.clone()).await;
    for id in 1..=2 {
        assert_eq!(
            coord
                .configure_node(wide_profile(id, id as u32, RoleMask::BOTH, 2, 2, 2))
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    for (index, _) in &indexes {
        assert_eq!(
            coord.manage_index(*index, policy_one()).await.unwrap(),
            ChangeOutcome::Changed
        );
    }
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::BOTH),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 5)
    );
    let snap = snapshot_of(&connector, None, None).await.unwrap();
    assert_eq!(
        snap.state.managed[0].shards[0]
            .writer
            .unwrap()
            .node_id
            .get(),
        1
    );
    assert!(snap.state.managed[0].shards[0].readers.is_empty());
    assert!(snap.state.managed[1].shards[0].writer.is_none());
    let step = choose_step(&snap).unwrap().unwrap();
    assert_eq!(
        step,
        Step::AssignWriter {
            index: indexes[1].0,
            shard: 0,
            node: NodeId::new(2).unwrap(),
            incarnation: Incarnation::new(1).unwrap()
        }
    );
    let mut expected = snap.state.clone();
    expected.state_rev = 6;
    expected.managed[1].shards[0].writer = Some(WriterRecord {
        node_id: NodeId::new(2).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(6).unwrap(),
    });
    assert_eq!(apply_step(&snap, step).unwrap(), expected);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 6)
    );
    assert_eq!(
        snapshot_of(&connector, None, None).await.unwrap().state,
        expected
    );
    // Actual valid D02 schema change of beta preempts either missing reader.
    replace_schema_in_two_index_catalog(
        &mut model.lock().unwrap(),
        2,
        "index1",
        &simple_schema_u64(),
    );
    let snap = snapshot_of(&connector, None, None).await.unwrap();
    let sha = *SchemaDescriptor::from_schema(&simple_schema_u64())
        .unwrap()
        .sha();
    assert_eq!(snap.state, expected);
    assert_eq!(
        choose_step(&snap).unwrap(),
        Some(Step::ResetSchema {
            index: indexes[1].0,
            schema_version: SchemaVersion::new(2).unwrap(),
            schema_sha: sha,
        })
    );
}

#[tokio::test]
async fn resource_and_domain_constraints() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    // Two reader-capable nodes in the SAME domain cannot both host a shard.
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(
        readers.len(),
        1,
        "identical failure domains must not both host"
    );
}

#[tokio::test]
async fn activate_before_drain() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(3, 3, RoleMask::READER, 2, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    let mut c = NodeDriver::new(
        connector.clone(),
        NodeId::new(3).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    c.tick().await.unwrap();
    for _ in 0..3 {
        let _ = coord.tick().await.unwrap();
    }
    // Two target readers assigned on A/B.
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(readers.len(), 2);
    // Mark A draining, then ensure no reader is marked Drain until replacement
    // reports the matching tuple.
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    for _ in 0..2 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    let readers = view.managed()[0].shards()[0].readers();
    assert_eq!(
        readers.len(),
        3,
        "a spare should be added before draining the old reader"
    );
    assert!(
        readers
            .iter()
            .all(|reader| reader.desired_mode() == ReaderMode::Assign)
    );
}

#[tokio::test]
async fn bootstrap_pending_budget() {
    let (model, _seed) = model_with_catalog(3);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    for id in 1..=3u64 {
        coord
            .configure_node(wide_profile(id, id as u32, RoleMask::READER, 3, 0, 2))
            .await
            .unwrap();
    }
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..3)
        .map(|index| {
            NodeDriver::new(
                connector.clone(),
                NodeId::new(index as u64 + 1).unwrap(),
                advert(RoleMask::READER),
            )
        })
        .collect();
    for node in &mut nodes {
        node.tick().await.unwrap();
    }
    drive_ready(&mut coord, 12).await;
    let view = read_view(&connector).await;
    let mut pending = 0;
    for managed in view.managed() {
        for shard in managed.shards() {
            pending += shard
                .readers()
                .iter()
                .filter(|reader| {
                    reader.desired_mode() == ReaderMode::Assign
                        && !matches!(reader.observed(), ObservedReader::ReportedReady { .. })
                })
                .count();
        }
    }
    assert_eq!(pending as u32, super::super::types::MAX_PENDING_BOOTSTRAP);
    let placements = |view: &ControlView| {
        view.managed()[0]
            .shards()
            .iter()
            .enumerate()
            .flat_map(|(shard, entry)| {
                entry.readers().iter().map(move |reader| {
                    (
                        shard,
                        reader.assignment().node_id().get(),
                        reader.assignment().assignment_revision().get(),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let pending_count = |view: &ControlView| {
        view.managed()[0]
            .shards()
            .iter()
            .flat_map(|shard| shard.readers())
            .filter(|reader| {
                reader.desired_mode() == ReaderMode::Assign
                    && !matches!(reader.observed(), ObservedReader::ReportedReady { .. })
            })
            .count()
    };
    assert_eq!(
        placements(&view),
        vec![(0, 1, 5), (0, 2, 8), (1, 2, 6), (2, 3, 7)]
    );
    assert_eq!(pending_count(&view), 4);
    let before = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    let request = |rev, report| {
        ReportRequest::new(
            id1(),
            0,
            AssignmentRevision::new(rev).unwrap(),
            Incarnation::new(1).unwrap(),
            report,
        )
        .unwrap()
    };
    assert_eq!(
        nodes[0]
            .report(request(8, ReaderReport::Bootstrapping))
            .await
            .unwrap_err(),
        ControlError::StaleAssignment
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    assert_eq!(
        nodes[0]
            .report(request(5, ReaderReport::Bootstrapping))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(pending_count(&read_view(&connector).await), 4);
    assert_eq!(
        nodes[0]
            .report(request(
                5,
                ReaderReport::ReportedReady {
                    generation: 7,
                    manifest_digest: [0x71; 32]
                }
            ))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(pending_count(&read_view(&connector).await), 3);
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 9)
    );
    let view = read_view(&connector).await;
    assert_eq!(
        placements(&view),
        vec![(0, 1, 5), (0, 2, 8), (1, 1, 9), (1, 2, 6), (2, 3, 7)]
    );
    assert_eq!(pending_count(&view), 4);
    let before = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert!(matches!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);
    // A single node with boot_slots=1 hosts at most one bootstrapping reader.
    let (model, _seed) = model_with_catalog(2);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(wide_profile(1, 1, RoleMask::READER, 3, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    node.tick().await.unwrap();
    drive_ready(&mut coord, 10).await;
    let view = read_view(&connector).await;
    let placed: usize = view
        .managed()
        .iter()
        .flat_map(|managed| managed.shards())
        .map(|shard| shard.readers().len())
        .sum();
    assert_eq!(
        placed, 1,
        "per-node bootstrap slots bound the pending readers"
    );
}

#[tokio::test]
async fn deterministic_candidate_ties() {
    for order in [[1u64, 2, 3], [3, 2, 1], [2, 1, 3]] {
        let (model, _seed) = model_with_catalog(1);
        let connector = FakeConnector::new(model);
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        coord.tick().await.unwrap();
        for id in order {
            coord
                .configure_node(profile(id, id as u32, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
        }
        coord.manage_index(id1(), policy()).await.unwrap();
        let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..3)
            .map(|index| {
                NodeDriver::new(
                    connector.clone(),
                    NodeId::new(index as u64 + 1).unwrap(),
                    advert(RoleMask::BOTH),
                )
            })
            .collect();
        for node in &mut nodes {
            node.tick().await.unwrap();
        }
        let _ = coord.tick().await.unwrap();
        let view = read_view(&connector).await;
        assert_eq!(
            view.managed()[0].shards()[0]
                .writer()
                .unwrap()
                .node_id()
                .get(),
            1,
            "id tie-break is independent of configuration order {order:?}"
        );
    }

    // Used-slot scoring: an already-loaded node loses to a free node.
    let (model, _seed) = model_with_catalog(2);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy()).await.unwrap();
    let mut nodes: Vec<NodeDriver<FakeConnector>> = (0..2)
        .map(|index| {
            NodeDriver::new(
                connector.clone(),
                NodeId::new(index as u64 + 1).unwrap(),
                advert(RoleMask::BOTH),
            )
        })
        .collect();
    for node in &mut nodes {
        node.tick().await.unwrap();
    }
    for _ in 0..4 {
        let _ = coord.tick().await.unwrap();
    }
    let view = read_view(&connector).await;
    // Writers for shard 0 and shard 1 must land on different nodes.
    let writers: Vec<u64> = view.managed()[0]
        .shards()
        .iter()
        .filter_map(|shard| shard.writer().map(|writer| writer.node_id().get()))
        .collect();
    assert_eq!(writers, vec![1, 2]);
}

#[test]
fn finite_small_scheduler_oracle() {
    use super::super::scheduler::{Role, select_candidate};
    let domain_sets = [[1u32, 1, 2], [1, 2, 3]];
    let role_sets = [
        [RoleMask::BOTH, RoleMask::BOTH, RoleMask::BOTH],
        [RoleMask::READER, RoleMask::BOTH, RoleMask::WRITER],
        [RoleMask::WRITER, RoleMask::READER, RoleMask::BOTH],
        [RoleMask::READER, RoleMask::READER, RoleMask::READER],
    ];
    let capacity_sets = [(1u8, 1u8, 1u8), (1, 2, 1), (2, 1, 2)];
    let mut valid = 0usize;
    let mut compared = 0usize;
    for domains in domain_sets {
        for live_mask in 0u8..8 {
            for roles in role_sets {
                for (reader_slots, writer_slots, boot) in capacity_sets {
                    for existing in [None, Some(1u64), Some(2), Some(3)] {
                        if let Some(node) = existing {
                            let index = usize::try_from(node - 1).unwrap();
                            if !roles[index].has_reader() {
                                continue;
                            }
                        }
                        let mut profiles = Vec::new();
                        for index in 0..3 {
                            let roles_for_node = roles[index];
                            let reader = if roles_for_node.has_reader() {
                                reader_slots
                            } else {
                                0
                            };
                            let writer = if roles_for_node.has_writer() {
                                writer_slots
                            } else {
                                0
                            };
                            let boot_slots = if roles_for_node.has_reader() { boot } else { 0 };
                            profiles.push(
                                NodeProfile::new(
                                    NodeId::new(index as u64 + 1).unwrap(),
                                    FailureDomain::new(domains[index]).unwrap(),
                                    roles_for_node,
                                    NodeCapacity::new(reader, writer, boot_slots, 12, 16).unwrap(),
                                )
                                .unwrap(),
                            );
                        }
                        let mut live = BTreeMap::new();
                        for index in 0..3 {
                            if live_mask & (1 << index) != 0 {
                                live.insert(index as u64 + 1, 1);
                            }
                        }
                        let policy = PlacementPolicy::new(2, 2, 3, 3, 4).unwrap();
                        let mut readers = Vec::new();
                        if let Some(node) = existing {
                            readers.push(ReaderRecord {
                                node_id: NodeId::new(node).unwrap(),
                                incarnation: Incarnation::new(1).unwrap(),
                                assignment_rev: AssignmentRevision::new(1).unwrap(),
                                mode: ReaderMode::Assign,
                            });
                        }
                        let state = StateRecord {
                            state_rev: 1,
                            last_writing_term: 1,
                            profiles: profiles
                                .iter()
                                .map(|profile| ProfileRecord {
                                    profile: *profile,
                                    mode: NodeMode::Enabled,
                                })
                                .collect(),
                            managed: vec![ManagedRecord {
                                index_id: id1(),
                                schema_version: SchemaVersion::new(1).unwrap(),
                                schema_sha: [1; 32],
                                shard_count: 1,
                                routing_hash: 1,
                                routing_version: 1,
                                policy,
                                shards: vec![ShardRecord {
                                    shard_number: 0,
                                    writer: None,
                                    readers,
                                }],
                            }],
                        };
                        let snapshot = synthetic_snapshot(state, &live, &[]);
                        let managed = &snapshot.state.managed[0];
                        let shard = &managed.shards[0];
                        let actual =
                            select_candidate(&snapshot, managed, shard, Role::Reader, false)
                                .map(|(node, _)| node.get());
                        let expected = oracle_select_reader(&profiles, &live, existing, policy);
                        assert_eq!(
                            actual,
                            expected,
                            "domains={domains:?} live={live_mask} roles={roles:?}                              caps={:?} existing={existing:?}",
                            (reader_slots, writer_slots, boot)
                        );
                        compared += 1;
                        if actual.is_some() {
                            valid += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(compared >= 768 - 200, "compared={compared}");
    assert!(valid >= 100, "valid={valid}");
    println!("d03_u23 compared={compared} valid={valid}");
}

#[test]
fn drain_cancellation_and_writer_intent() {
    use super::super::scheduler::{Step, apply_step, choose_step};
    // Two Assign readers over target=1 after an old node is re-enabled: the
    // deterministic highest node id is marked Drain only with matching reports.
    let profiles = vec![
        ProfileRecord {
            profile: profile(1, 1, RoleMask::READER, 2, 0, 1),
            mode: NodeMode::Enabled,
        },
        ProfileRecord {
            profile: profile(2, 2, RoleMask::READER, 2, 0, 1),
            mode: NodeMode::Enabled,
        },
    ];
    let readers = vec![
        ReaderRecord {
            node_id: NodeId::new(1).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            assignment_rev: AssignmentRevision::new(1).unwrap(),
            mode: ReaderMode::Assign,
        },
        ReaderRecord {
            node_id: NodeId::new(2).unwrap(),
            incarnation: Incarnation::new(1).unwrap(),
            assignment_rev: AssignmentRevision::new(2).unwrap(),
            mode: ReaderMode::Assign,
        },
    ];
    let state = StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: profiles.clone(),
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: None,
                readers,
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    live.insert(2u64, 1u32);
    let reports = [(1u64, 0u32, 1u64, 7u64), (1, 0, 2, 7)];
    let snapshot = synthetic_snapshot(state.clone(), &live, &reports);
    assert!(matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::MarkDrain { node, .. }) if node.get() == 2
    ));
    // A different digest at the same generation is not a matching Ready.
    let mut mismatch = synthetic_snapshot(state.clone(), &live, &reports);
    let live1 = mismatch
        .nodes
        .get_mut(&NodeId::new(1).unwrap())
        .unwrap()
        .live
        .as_mut()
        .unwrap();
    let report = live1
        .reports
        .iter_mut()
        .find(|r| r.assignment_rev.get() == 1)
        .unwrap();
    report.report = ReaderReport::ReportedReady {
        generation: 7,
        manifest_digest: [0x72; 32],
    };
    assert_eq!(choose_step(&mismatch).unwrap(), None);
    let step = choose_step(&snapshot).unwrap().unwrap();
    assert_eq!(
        step,
        Step::MarkDrain {
            index: id1(),
            shard: 0,
            node: NodeId::new(2).unwrap(),
            rev: AssignmentRevision::new(2).unwrap()
        }
    );
    let mut expected = state.clone();
    expected.state_rev = 3;
    expected.managed[0].shards[0].readers[1].mode = ReaderMode::Drain;
    assert_eq!(apply_step(&snapshot, step).unwrap(), expected);
    // Without matching reports the extra reader is retained.
    let snapshot = synthetic_snapshot(state, &live, &[]);
    assert!(choose_step(&snapshot).unwrap().is_none());

    // A draining writer with no eligible alternative is removed (intent only).
    let state = StateRecord {
        state_rev: 1,
        last_writing_term: 1,
        profiles: vec![ProfileRecord {
            profile: profile(1, 1, RoleMask::WRITER, 0, 1, 0),
            mode: NodeMode::Draining,
        }],
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy_one(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer: Some(WriterRecord {
                    node_id: NodeId::new(1).unwrap(),
                    incarnation: Incarnation::new(1).unwrap(),
                    assignment_rev: AssignmentRevision::new(1).unwrap(),
                }),
                readers: vec![],
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    let snapshot = synthetic_snapshot(state, &live, &[]);
    assert!(matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveWriter { .. })
    ));
}

#[test]
fn membership_and_stale_observations() {
    let profiles = vec![ProfileRecord {
        profile: profile(1, 1, RoleMask::BOTH, 2, 2, 1),
        mode: NodeMode::Enabled,
    }];
    let base = |readers: Vec<ReaderRecord>, writer: Option<WriterRecord>| StateRecord {
        state_rev: 2,
        last_writing_term: 1,
        profiles: profiles.clone(),
        managed: vec![ManagedRecord {
            index_id: id1(),
            schema_version: SchemaVersion::new(1).unwrap(),
            schema_sha: [1; 32],
            shard_count: 1,
            routing_hash: 1,
            routing_version: 1,
            policy: policy(),
            shards: vec![ShardRecord {
                shard_number: 0,
                writer,
                readers,
            }],
        }],
    };
    let mut live = BTreeMap::new();
    live.insert(1u64, 1u32);
    // Missing writer and under-target readers.
    let snapshot = synthetic_snapshot(base(vec![], None), &live, &[]);
    let view = snapshot.to_view().unwrap();
    let diagnostics = view.managed()[0].shards()[0].diagnostics();
    assert!(diagnostics.contains(&Diagnostic::MissingWriterIntent));
    assert!(diagnostics.contains(&Diagnostic::UnderTargetReaders));
    // Missing live membership makes a present writer ineligible.
    let writer = Some(WriterRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(1).unwrap(),
    });
    let snapshot = synthetic_snapshot(base(vec![], writer), &BTreeMap::new(), &[]);
    let view = snapshot.to_view().unwrap();
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::WriterIntentIneligible)
    );
    // A stale incarnation (live inc2) is an observation, not corruption.
    let stale_reader = ReaderRecord {
        node_id: NodeId::new(1).unwrap(),
        incarnation: Incarnation::new(1).unwrap(),
        assignment_rev: AssignmentRevision::new(1).unwrap(),
        mode: ReaderMode::Assign,
    };
    let snapshot = synthetic_snapshot(base(vec![stale_reader], None), &live, &[]);
    // Rewrite the live incarnation to 2 while the assignment stays at 1.
    let mut snapshot = snapshot;
    if let Some(obs) = snapshot.nodes.get_mut(&NodeId::new(1).unwrap()) {
        let live_record = obs.live.as_mut().unwrap();
        live_record.incarnation = Incarnation::new(2).unwrap();
        obs.epoch.as_mut().unwrap().incarnation = Incarnation::new(2).unwrap();
        obs.live_pair = Some(synthetic_pair(
            live_key(NodeId::new(1).unwrap()),
            codec::encode_live(&CID_BYTES, NATIVE, live_record),
        ));
    }
    let view = snapshot.to_view().unwrap();
    assert_eq!(
        view.managed()[0].shards()[0].readers()[0].observed(),
        ObservedReader::NotObserved
    );
    assert!(
        view.managed()[0].shards()[0]
            .diagnostics()
            .contains(&Diagnostic::WaitingForReports)
    );
    // Catalog invalidation is explicit.
    let snapshot = synthetic_snapshot(base(vec![], None), &live, &[]);
    let mut snapshot = snapshot;
    snapshot.catalog_entries.insert(id1(), None);
    let view = snapshot.to_view().unwrap();
    assert!(!view.managed()[0].catalog_current());
    assert_eq!(
        view.managed()[0].shards()[0].diagnostics(),
        &[Diagnostic::CatalogInvalidated]
    );
}

#[test]
fn candidate_role_format_and_domain() {
    use super::super::scheduler::{Role, select_candidate};
    let fixture = vec![
        (1, 1, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (2, 2, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (3, 3, RoleMask::READER, 2, 0, 1, 12, 16),
        (4, 4, RoleMask::BOTH, 2, 2, 1, 12, 16),
        (5, 1, RoleMask::BOTH, 2, 2, 1, 12, 16),
    ];
    let all_live = [1u64, 2, 3, 4, 5];
    let snapshot = candidate_snapshot(fixture.clone(), &all_live, None);
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    // Lowest id wins among distinct-domain reader candidates.
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(1)
    );
    // A writer may colocate with a reader and does not constrain domains.
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Writer, false)
            .map(|(node, _)| node.get()),
        Some(1)
    );
    // An existing reader on domain 1 excludes both node 1 and node 5.
    let snapshot = candidate_snapshot(fixture.clone(), &all_live, Some(1));
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    assert_eq!(
        select_candidate(&snapshot, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(2)
    );
    // A draining node is never a new candidate.
    let mut draining = candidate_snapshot(fixture.clone(), &all_live, None);
    draining.state.profiles[0].mode = NodeMode::Draining;
    draining.state.profiles[1].mode = NodeMode::Draining;
    let managed = &draining.state.managed[0];
    let shard = &managed.shards[0];
    assert_eq!(
        select_candidate(&draining, managed, shard, Role::Reader, false)
            .map(|(node, _)| node.get()),
        Some(3)
    );
    // An incompatible advertised core format is ineligible, with no relaxation.
    let mut incompatible = candidate_snapshot(fixture.clone(), &[2], None);
    if let Some(obs) = incompatible.nodes.get_mut(&NodeId::new(2).unwrap()) {
        let live = obs.live.as_mut().unwrap();
        live.advert = Advertisement::new(RoleMask::BOTH, 2, 0).unwrap();
        obs.live_pair = Some(synthetic_pair(
            live_key(NodeId::new(2).unwrap()),
            codec::encode_live(&CID_BYTES, NATIVE, live),
        ));
    }
    let managed = &incompatible.state.managed[0];
    let shard = &managed.shards[0];
    assert!(
        select_candidate(&incompatible, managed, shard, Role::Reader, false).is_none(),
        "no relaxed placement when the only candidate has an incompatible format"
    );
    // A writer-only profile cannot host a reader.
    let writer_only = vec![(1, 1, RoleMask::WRITER, 0, 2, 0, 12, 16)];
    let snapshot = candidate_snapshot(writer_only, &[1], None);
    let managed = &snapshot.state.managed[0];
    let shard = &managed.shards[0];
    assert!(select_candidate(&snapshot, managed, shard, Role::Reader, false).is_none());
}

#[tokio::test]
async fn unobserved_drain_release() {
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    coord.tick().await.unwrap();
    coord
        .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord
        .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
        .await
        .unwrap();
    coord.manage_index(id1(), policy_one()).await.unwrap();
    let mut a = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::READER),
    );
    let mut b = NodeDriver::new(
        connector.clone(),
        NodeId::new(2).unwrap(),
        advert(RoleMask::READER),
    );
    a.tick().await.unwrap();
    b.tick().await.unwrap();
    drive_ready(&mut coord, 4).await;
    let view = read_view(&connector).await;
    let a_token = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 1)
        .expect("A assigned")
        .assignment();
    assert_eq!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .find(|reader| reader.assignment().node_id().get() == 1)
            .unwrap()
            .observed(),
        ObservedReader::NotObserved
    );
    coord
        .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
        .await
        .unwrap();
    drive_ready(&mut coord, 4).await;
    let view = read_view(&connector).await;
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .any(|reader| reader.assignment().node_id().get() == 2)
    );
    let b_token = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 2)
        .unwrap()
        .assignment();
    b.report(
        ReportRequest::new(
            id1(),
            0,
            b_token.assignment_revision(),
            b_token.incarnation(),
            ReaderReport::Bootstrapping,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    b.report(
        ReportRequest::new(
            id1(),
            0,
            b_token.assignment_revision(),
            b_token.incarnation(),
            ReaderReport::ReportedReady {
                generation: 7,
                manifest_digest: [0x71; 32],
            },
        )
        .unwrap(),
    )
    .await
    .unwrap();
    coord.tick().await.unwrap();
    let view = read_view(&connector).await;
    let a_row = view.managed()[0].shards()[0]
        .readers()
        .iter()
        .find(|reader| reader.assignment().node_id().get() == 1)
        .expect("A retained");
    assert_eq!(a_row.desired_mode(), ReaderMode::Drain);
    assert_eq!(
        a_row.assignment().assignment_revision(),
        a_token.assignment_revision()
    );
    assert_eq!(a_row.observed(), ObservedReader::NotObserved);
    let released = ReportRequest::new(
        id1(),
        0,
        a_token.assignment_revision(),
        a_token.incarnation(),
        ReaderReport::Released,
    )
    .unwrap();
    assert_eq!(a.report(released).await.unwrap(), ChangeOutcome::Changed);
    assert_eq!(a.report(released).await.unwrap(), ChangeOutcome::Unchanged);
    coord.tick().await.unwrap();
    let view = read_view(&connector).await;
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .all(|reader| reader.assignment().node_id().get() != 1)
    );
    assert!(
        view.managed()[0].shards()[0]
            .readers()
            .iter()
            .any(|reader| reader.assignment().node_id().get() == 2)
    );
}

#[tokio::test]
async fn cap_scheduler() {
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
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
    let mut state = snapshot_of(&connector, None, None).await.unwrap().state;
    state.state_rev = VERSION_CAP - 1;
    state.last_writing_term = 1;
    force_state(
        &mut connector.model.lock().unwrap(),
        &state,
        VERSION_CAP as i64,
    );
    let initial = model_image(&connector.model.lock().unwrap());
    let changed = coord.tick().await.unwrap();
    assert!(matches!(
        changed,
        CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == VERSION_CAP
    ));
    let before = model_image(&connector.model.lock().unwrap());
    let writes = [(
        state_key(),
        qctl(
            2,
            NATIVE,
            &f4_state_tail(
                VERSION_CAP,
                1,
                1,
                Some(f4_managed_tail(Some((1, 1, VERSION_CAP)), &[])),
            ),
        ),
        0,
    )];
    assert_delta_image(&initial, &before, &writes, &[]);
    assert_eq!(before.1[&state_key()].version, i64::MAX);
    assert_eq!(read_view(&connector).await.state_revision(), VERSION_CAP);
    let txns = txn_invocations(&connector);
    assert_eq!(coord.tick().await.unwrap_err(), ControlError::LimitExceeded);
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), before);

    // An already satisfied state at CAP is Stable, not LimitExceeded.
    let (connector, mut coord) = acquired(model_with_catalog(1).0).await;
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
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 3)
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { state_revision, .. } if state_revision.get() == 4)
    );
    let mut satisfied = snapshot_of(&connector, None, None).await.unwrap().state;
    satisfied.state_rev = VERSION_CAP;
    force_state(&mut connector.model.lock().unwrap(), &satisfied, i64::MAX);
    let capped = model_image(&connector.model.lock().unwrap());
    let txns = txn_invocations(&connector);
    assert_eq!(
        coord.tick().await.unwrap(),
        CoordinatorTick::Stable {
            term: LeadershipTerm::new(1).unwrap()
        }
    );
    assert_eq!(txn_invocations(&connector), txns);
    assert_eq!(model_image(&connector.model.lock().unwrap()), capped);
}
