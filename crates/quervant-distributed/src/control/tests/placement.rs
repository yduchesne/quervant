//! Control-plane placement tests.

use super::*;
use crate::enrollment::EnrollmentEntry;
use sha2::{Digest, Sha256};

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

// ===========================================================================
// D05-D2 guarded replacement and placement reconciliation (T1–T11).
// ===========================================================================

use crate::publication::{CommittedGeneration, PublicationPointer};

/// One independent native guarded-placement rig.
struct D2Rig {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    placement: Arc<TestPlacement>,
    roster: EnrollmentRoster,
    profiles: Vec<NodeProfile>,
    nodes: BTreeMap<u64, NodeDriver<FakeConnector>>,
    shard: LogicalShardId,
}

fn d2_roster(ids: &[u64]) -> EnrollmentRoster {
    let entries = ids
        .iter()
        .map(|id| {
            EnrollmentEntry::new(
                format!("d2-node-{id:016x}"),
                [u8::try_from(id % 251 + 1).unwrap(); 32],
                NodeId::new(*id).unwrap(),
                Incarnation::new(1).unwrap(),
                crate::service::ServiceRole::SearchNode,
            )
            .unwrap()
        })
        .collect();
    EnrollmentRoster::new(cid(), NATIVE, entries).unwrap()
}

impl D2Rig {
    async fn start(ids: &[u64], reader_slots: u8, target: u8) -> Self {
        let profiles: Vec<NodeProfile> = ids
            .iter()
            .map(|id| {
                profile(
                    *id,
                    u32::try_from(*id).unwrap(),
                    RoleMask::BOTH,
                    reader_slots,
                    2,
                    reader_slots.min(2),
                )
            })
            .collect();
        Self::start_profiles(profiles, ids, target).await
    }

    async fn start_profiles(profiles: Vec<NodeProfile>, roster_ids: &[u64], target: u8) -> Self {
        let (model, _seed) = model_with_catalog(1);
        let shard = crate::catalog::RoutingTopology::new(1)
            .unwrap()
            .shard(cid(), id1(), 0)
            .unwrap();
        seed_normal_gate(&mut model.lock().unwrap(), shard);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let roster = d2_roster(roster_ids);
        let placement = TestPlacement::new();
        placement.set_pointer(shard, PublicationPointer::initial(shard));
        let mut coord = guarded_coord(
            connector.clone(),
            roster.clone(),
            &profiles,
            placement.clone(),
        );
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        for candidate in &profiles {
            assert_eq!(
                coord.configure_node(*candidate).await.unwrap(),
                ChangeOutcome::Changed
            );
        }
        let mut nodes = BTreeMap::new();
        for candidate in &profiles {
            let id = candidate.node_id().get();
            let mut driver = NodeDriver::new(
                connector.clone(),
                NodeId::new(id).unwrap(),
                advert(RoleMask::BOTH),
            );
            assert!(matches!(
                driver.tick().await.unwrap(),
                NodeTick::Registered { .. }
            ));
            nodes.insert(id, driver);
        }
        assert_eq!(
            coord.bootstrap_enrollment().await.unwrap(),
            ChangeOutcome::Changed
        );
        for id in roster_ids {
            assert_eq!(
                coord
                    .enrol_node(NodeId::new(*id).unwrap(), Incarnation::new(1).unwrap())
                    .await
                    .unwrap(),
                ChangeOutcome::Changed
            );
        }
        let policy = if target == 1 { policy_one() } else { policy() };
        assert_eq!(
            coord.manage_index(id1(), policy).await.unwrap(),
            ChangeOutcome::Changed
        );
        Self {
            model,
            connector,
            coord,
            placement,
            roster,
            profiles,
            nodes,
            shard,
        }
    }

    fn next_revision(&self) -> u64 {
        current_state(&self.model).state_rev + 1
    }

    fn seed_rows(&self, writer: Option<u64>, readers: &[(u64, ReaderMode)]) -> u64 {
        self.seed_rows_inc(
            writer.map(|node| (node, 1)),
            &readers
                .iter()
                .map(|(node, mode)| (*node, 1, *mode))
                .collect::<Vec<_>>(),
        )
    }

    fn seed_rows_inc(&self, writer: Option<(u64, u64)>, readers: &[(u64, u64, ReaderMode)]) -> u64 {
        let revision = self.next_revision();
        rewrite_state(&self.model, |state| {
            state.last_writing_term = state.last_writing_term.max(1);
            let managed = &mut state.managed[0];
            let shard = &mut managed.shards[0];
            shard.writer = writer.map(|(node, incarnation)| WriterRecord {
                node_id: NodeId::new(node).unwrap(),
                incarnation: Incarnation::new(incarnation).unwrap(),
                assignment_rev: AssignmentRevision::new(revision).unwrap(),
            });
            shard.readers = readers
                .iter()
                .map(|(node, incarnation, mode)| ReaderRecord {
                    node_id: NodeId::new(*node).unwrap(),
                    incarnation: Incarnation::new(*incarnation).unwrap(),
                    assignment_rev: AssignmentRevision::new(revision).unwrap(),
                    mode: *mode,
                })
                .collect();
            shard.readers.sort_by_key(|reader| reader.node_id);
        });
        let state = current_state(&self.model);
        super::super::codec::validate_state_structure(&state)
            .unwrap_or_else(|error| panic!("seeded state invalid: {error:?} {state:?}"));
        revision
    }

    /// Append one deterministic reader row at a new state revision without
    /// touching any existing assignment revision or report.
    fn append_reader(&self, node: u64, incarnation: u64, mode: ReaderMode) -> u64 {
        let revision = self.next_revision();
        rewrite_state(&self.model, |state| {
            state.last_writing_term = state.last_writing_term.max(1);
            let shard = &mut state.managed[0].shards[0];
            shard.readers.push(ReaderRecord {
                node_id: NodeId::new(node).unwrap(),
                incarnation: Incarnation::new(incarnation).unwrap(),
                assignment_rev: AssignmentRevision::new(revision).unwrap(),
                mode,
            });
            shard.readers.sort_by_key(|reader| reader.node_id);
        });
        let state = current_state(&self.model);
        super::super::codec::validate_state_structure(&state)
            .unwrap_or_else(|error| panic!("appended state invalid: {error:?} {state:?}"));
        revision
    }

    fn managed(&self) -> ManagedRecord {
        current_state(&self.model).managed[0].clone()
    }

    async fn report(&mut self, node: u64, revision: u64, report: ReaderReport) {
        let driver = self.nodes.get_mut(&node).expect("node");
        let _ = driver
            .report(
                ReportRequest::new(
                    id1(),
                    0,
                    AssignmentRevision::new(revision).unwrap(),
                    Incarnation::new(1).unwrap(),
                    report,
                )
                .unwrap(),
            )
            .await
            .unwrap_or_else(|error| {
                panic!("fixture report node={node} rev={revision} report={report:?}: {error:?}")
            });
    }

    async fn report_empty(&mut self, node: u64, revision: u64) {
        self.report(node, revision, ReaderReport::Bootstrapping)
            .await;
        self.report(node, revision, ReaderReport::ReportedEmpty)
            .await;
    }

    async fn report_ready(&mut self, node: u64, revision: u64, generation: u64, digest: u8) {
        self.report(node, revision, ReaderReport::Bootstrapping)
            .await;
        self.report(
            node,
            revision,
            ReaderReport::ReportedReady {
                generation,
                manifest_digest: [digest; 32],
            },
        )
        .await;
    }

    async fn report_released(&mut self, node: u64, revision: u64) {
        self.report(node, revision, ReaderReport::Released).await;
    }

    fn probe_empty(&self, node: u64, revision: u64) {
        self.probe_target(node, revision, SlotTarget::Empty);
    }

    fn probe_committed(&self, node: u64, revision: u64, committed: CommittedGeneration) {
        self.probe_target(node, revision, SlotTarget::Committed(committed));
    }

    fn probe_target(&self, node: u64, revision: u64, target: SlotTarget) {
        let assignment = Assignment::new(
            self.shard,
            AssignmentRole::Reader,
            NodeId::new(node).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(revision).unwrap(),
        )
        .unwrap();
        let managed = self.managed();
        self.placement
            .set_probe(slot_binding(&managed, assignment, target));
    }

    fn set_committed_pointer(&self, committed: CommittedGeneration) {
        let revision = committed.generation().get() + 2;
        self.placement.set_pointer(
            self.shard,
            PublicationPointer::test_normal(self.shard, revision, 1, Some(committed)),
        );
    }

    async fn snapshot(&self) -> super::super::store::Snapshot {
        let backend = self.connector.connect(0, deadline()).await.unwrap();
        let mut store = Store::new(backend, cid(), NATIVE);
        store.snapshot(deadline(), None, None).await.unwrap()
    }

    fn state_image(&self) -> (Vec<u8>, i64) {
        raw_state(&self.model)
    }

    /// Expire the observed leader lease so the next tick may re-elect. This is
    /// the same test-only lease action a real server applies at TTL expiry; it
    /// lets a deadline-interrupted tick be distinguished from a stale success.
    fn expire_leader_lease(&self) {
        let mut model = self.model.lock().unwrap();
        let pair = model.current(&leader_key()).expect("leader record");
        let leader = codec::decode_leader(&pair.value, &CID_BYTES, NATIVE).expect("leader decode");
        model.expire(leader.lease_id);
    }
}

fn d2_committed(generation: u64, digest: u8) -> CommittedGeneration {
    committed_descriptor(generation, digest)
}

fn d2_rows(state: &StateRecord) -> (Option<NodeId>, Vec<(NodeId, ReaderMode)>) {
    let shard = &state.managed[0].shards[0];
    (
        shard.writer.as_ref().map(|writer| writer.node_id),
        shard
            .readers
            .iter()
            .map(|reader| (reader.node_id, reader.mode))
            .collect(),
    )
}

#[tokio::test]
async fn placement_d2_t1_reports_require_a_positive_exact_owner_probe() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let committed = d2_committed(1, 0x71);
    rig.set_committed_pointer(committed);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    rig.report_ready(2, revision, 1, 0x71).await;
    let before = rig.state_image();
    let snapshot = rig.snapshot().await;
    // Independent negative control: the retained D03 predicate accepts the
    // matching report pair and would elect MarkDrain without any owner check.
    assert!(matches!(
        super::super::scheduler::choose_step(&snapshot).unwrap(),
        Some(super::super::scheduler::Step::MarkDrain { node, .. })
            if node == NodeId::new(2).unwrap()
    ));

    // The replacement owner is absent: no drain, no probe-retained evidence.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), before, "no desired transition");
    assert_eq!(rig.placement.probe_calls(), 1);
    assert_eq!(rig.placement.pointer_reads(), 1);

    // Installing the exact real owner target permits exactly one transition.
    rig.probe_committed(1, revision, committed);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Drain)
        ]
    );
}

#[tokio::test]
async fn placement_d2_t2_authority_advance_and_binding_divergence_defer() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let first = d2_committed(1, 0x71);
    rig.set_committed_pointer(first);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    rig.report_ready(2, revision, 1, 0x71).await;
    rig.probe_committed(1, revision, first);
    let before = rig.state_image();

    // CURRENT advances while the reports and local binding remain old.
    let second = d2_committed(2, 0x72);
    rig.set_committed_pointer(second);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), before);
    assert_eq!(
        rig.placement.pointer_reads(),
        1,
        "one bounded QPUB read before defer"
    );

    // A fresh report and matching physical open select the new authority.
    // A Ready-to-Ready update is the canonical transition; the Bootstrapping
    // opener is only valid before the first complete report.
    rig.report(
        1,
        revision,
        ReaderReport::ReportedReady {
            generation: 2,
            manifest_digest: [0x72; 32],
        },
    )
    .await;
    rig.report(
        2,
        revision,
        ReaderReport::ReportedReady {
            generation: 2,
            manifest_digest: [0x72; 32],
        },
    )
    .await;
    rig.probe_committed(1, revision, second);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(2).unwrap() && *mode == ReaderMode::Drain)
    );

    // Wrong schema/routing binding is refused even when the data identity looks
    // equal: seed the same target with a divergent routing binding.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    rig.set_committed_pointer(first);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    rig.report_ready(2, revision, 1, 0x71).await;
    let managed = rig.managed();
    let assignment = Assignment::new(
        rig.shard,
        AssignmentRole::Reader,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision).unwrap(),
    )
    .unwrap();
    let mut binding = slot_binding(&managed, assignment, SlotTarget::Committed(first));
    binding.schema_sha = [0x99; 32];
    rig.placement.set_probe(binding);
    let before = rig.state_image();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), before);
}

#[tokio::test]
async fn placement_d2_t3_duplicate_domain_revoked_and_unenrolled_candidates_are_skipped() {
    // Node 2 shares node 1's failure domain, so it is never a second reader.
    let profiles = vec![
        profile(1, 1, RoleMask::BOTH, 2, 2, 2),
        profile(2, 1, RoleMask::BOTH, 2, 2, 2),
        profile(3, 2, RoleMask::BOTH, 2, 2, 2),
    ];
    let mut rig = D2Rig::start_profiles(profiles, &[1, 2, 3], 2).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.probe_empty(1, revision);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, _)| *node == NodeId::new(3).unwrap())
    );
    assert!(
        !rows
            .iter()
            .any(|(node, _)| *node == NodeId::new(2).unwrap())
    );

    // A revoked exact candidate is excluded; the next distinct-domain
    // replacement is selected instead.
    let mut rig = D2Rig::start(&[1, 2, 3], 2, 1).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows(Some(3), &[(1, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    assert_eq!(
        rig.coord
            .revoke_node(NodeId::new(2).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(rows.len(), 2, "old draining reader plus one replacement");
    assert!(
        rows.iter()
            .any(|(node, _)| *node == NodeId::new(3).unwrap())
    );
    assert!(
        !rows
            .iter()
            .any(|(node, _)| *node == NodeId::new(2).unwrap())
    );

    // An unenrolled configured node is never assigned: the only remaining
    // writer candidate is excluded, so the draining intent is removed instead.
    let profiles = vec![
        profile(1, 1, RoleMask::BOTH, 2, 2, 2),
        profile(2, 2, RoleMask::BOTH, 2, 2, 2),
        profile(3, 3, RoleMask::BOTH, 2, 2, 2),
    ];
    let mut rig = D2Rig::start_profiles(profiles, &[1, 2], 1).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    assert_eq!(
        rig.coord
            .revoke_node(NodeId::new(2).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows(Some(1), &[]);
    let _ = revision;
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (writer, rows) = d2_rows(&current_state(&rig.model));
    assert!(writer.is_none(), "unenrolled node 3 is never assigned");
    assert!(rows.is_empty());
}

#[tokio::test]
async fn placement_d2_t4_empty_authority_excess_and_graceful_drain() {
    // P-1 excess with a canonical initial Empty pointer and real Empty owners.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    rig.probe_empty(1, revision);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(2).unwrap() && *mode == ReaderMode::Drain)
    );

    // Missing pointer never authorizes the same drain.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    rig.placement.remove_pointer(rig.shard);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    rig.probe_empty(1, revision);
    let before = rig.state_image();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), before);
    assert_eq!(rig.placement.probe_calls(), 0, "no probe without authority");

    // P3 graceful replacement: instal the replacement first, then drain.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows(Some(2), &[(1, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    // The node-1 profile change via `set_node_mode` increments the state, so
    // the seeded row already carries a fresh explicit revision.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let state = current_state(&rig.model);
    let (_, rows) = d2_rows(&state);
    assert_eq!(rows.len(), 2, "replacement installed before drain");
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(1).unwrap() && *mode == ReaderMode::Assign)
    );
    let replacement = rows
        .iter()
        .find(|(node, _)| *node != NodeId::new(1).unwrap())
        .map(|(node, _)| *node)
        .unwrap();
    let replacement_rev = state.managed[0].shards[0]
        .readers
        .iter()
        .find(|reader| reader.node_id == replacement)
        .unwrap()
        .assignment_rev
        .get();
    rig.report_empty(replacement.get(), replacement_rev).await;
    rig.probe_empty(replacement.get(), replacement_rev);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(1).unwrap() && *mode == ReaderMode::Drain)
    );
}

#[tokio::test]
async fn placement_d2_t5_physical_release_and_late_reports() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Drain)]);
    rig.report_released(1, revision).await;
    let before = rig.state_image();
    // Owner still holds a pin/operation/cleanup: no voluntary removal. Other
    // independent work may still progress, but the Drain row and its charge
    // remain exactly as before.
    let _ = rig.coord.tick().await.unwrap();
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(1).unwrap() && *mode == ReaderMode::Drain)
    );
    assert!(
        rows.len() <= 2,
        "the Drain charge is retained, never duplicated"
    );
    assert_ne!(rig.state_image().1, before.1, "no identical state rewrite");

    // The exact settled owner release permits exactly one removal.
    rig.placement.set_released(
        Assignment::new(
            rig.shard,
            AssignmentRole::Reader,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(revision).unwrap(),
        )
        .unwrap(),
    );
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        rows,
        vec![(NodeId::new(2).unwrap(), ReaderMode::Assign)],
        "exactly the retired row is removed; no charge refund or extra churn"
    );

    // A late Released for the old assignment cannot remove a new assignment.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let old = rig.seed_rows(Some(1), &[(1, ReaderMode::Drain)]);
    rig.report_released(1, old).await;
    rig.placement.set_released(
        Assignment::new(
            rig.shard,
            AssignmentRole::Reader,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(old).unwrap(),
        )
        .unwrap(),
    );
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let new = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    let before = rig.state_image();
    let stale = rig
        .nodes
        .get_mut(&1)
        .unwrap()
        .report(
            ReportRequest::new(
                id1(),
                0,
                AssignmentRevision::new(old).unwrap(),
                Incarnation::new(1).unwrap(),
                ReaderReport::Released,
            )
            .unwrap(),
        )
        .await;
    assert_eq!(stale.err(), Some(ControlError::StaleAssignment));
    assert_eq!(rig.state_image(), before);
    assert!(new < old + 3);
}

#[tokio::test]
async fn placement_d2_t6_capacity_saturation_defers_and_resumes_after_release() {
    let mut rig = D2Rig::start(&[1], 1, 2).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.probe_empty(1, revision);
    let before = rig.state_image();
    // The only reader slot is occupied: P2 cannot oversubscribe.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), before);
    assert_eq!(rig.placement.probe_calls(), 0, "stable work is not probed");

    // Actual release of the retired row frees exactly one slot.
    let drain = rig.seed_rows(Some(1), &[(1, ReaderMode::Drain)]);
    rig.report_released(1, drain).await;
    rig.placement.set_released(
        Assignment::new(
            rig.shard,
            AssignmentRole::Reader,
            NodeId::new(1).unwrap(),
            Incarnation::new(1).unwrap(),
            AssignmentRevision::new(drain).unwrap(),
        )
        .unwrap(),
    );
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let state = current_state(&rig.model);
    let (_, rows) = d2_rows(&state);
    assert_eq!(rows, vec![(NodeId::new(1).unwrap(), ReaderMode::Assign)]);
    let managed = &state.managed[0];
    for reader in &managed.shards[0].readers {
        let profile = state.profile(reader.node_id).unwrap().profile;
        assert!(u32::from(profile.capacity().reader_slots()) >= 1);
    }
}

#[tokio::test]
async fn placement_d2_t6b_four_pending_readers_block_new_admission() {
    let ids = [1u64, 2, 3, 4, 5];
    let profiles: Vec<NodeProfile> = ids
        .iter()
        .map(|id| profile(*id, u32::try_from(*id).unwrap(), RoleMask::BOTH, 2, 2, 2))
        .collect();
    let managed = ManagedRecord {
        index_id: id1(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: [0x11; 32],
        shard_count: 5,
        routing_hash: 1,
        routing_version: 1,
        policy: policy_one(),
        shards: (0..5)
            .map(|shard| ShardRecord {
                shard_number: shard,
                writer: None,
                readers: if shard < 4 {
                    vec![ReaderRecord {
                        node_id: NodeId::new(u64::from(shard) + 1).unwrap(),
                        incarnation: Incarnation::new(1).unwrap(),
                        assignment_rev: AssignmentRevision::new(1).unwrap(),
                        mode: ReaderMode::Assign,
                    }]
                } else {
                    Vec::new()
                },
            })
            .collect(),
    };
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
        managed: vec![managed],
    };
    let mut live = BTreeMap::new();
    for id in ids {
        live.insert(id, 0);
    }
    let snapshot = synthetic_snapshot(state, &live, &[]);
    let view = snapshot.to_view().unwrap();
    let charges = super::super::placement::physical_charges(&snapshot).unwrap();
    let capacity = test_capacity_roster(&profiles);
    let prepared = capacity.prepare(&view, charges).unwrap();
    let plan = super::super::placement::GuardedPlan::new(&snapshot).unwrap();
    let candidates = plan
        .candidates(
            &prepared,
            &snapshot.state.managed[0],
            &snapshot.state.managed[0].shards[4],
            AssignmentRole::Reader,
            false,
        )
        .unwrap();
    assert!(
        candidates.is_empty(),
        "four cluster-wide pending readers block a fifth admission"
    );
}

#[tokio::test]
async fn placement_d2_t7_revocation_and_lost_leadership_never_commit_stale_evidence() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    rig.probe_empty(1, revision);
    let before = rig.state_image();
    // Append the canonical denial immediately before the real CAS. The
    // decision already checked the binding; only the absent-denial compare
    // can catch the race.
    let denial = crate::enrollment::denial_key(
        &CID_BYTES,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
    );
    let script = rig.connector.script();
    let mut body = vec![u8::try_from("d2-node-0000000000000001".len()).unwrap()];
    body.extend_from_slice(b"d2-node-0000000000000001");
    body.extend_from_slice(&[2u8; 32]);
    body.extend_from_slice(&1u64.to_be_bytes());
    body.extend_from_slice(&1u64.to_be_bytes());
    body.push(4);
    let denial_value = qenr_with_tail(3, &body);
    script.push(
        ScriptInvocation::AnyTxn,
        ScriptAction::BeforeTxn(Box::new(move |model| {
            let at = model.revision + 1;
            model.put_at(at, denial.clone(), denial_value.clone(), 0);
        })),
    );
    assert_eq!(rig.coord.tick().await.err(), Some(ControlError::Conflict));
    assert_eq!(rig.state_image(), before, "no stale desired write");
    assert_eq!(rig.placement.probe_calls(), 1);
}

#[tokio::test]
async fn placement_d2_t8_failover_rebuilds_authority_and_old_leader_cannot_write() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    rig.probe_empty(1, revision);
    assert_eq!(rig.coord.resign().await.unwrap(), ChangeOutcome::Changed);
    let before = rig.state_image();
    let mut successor = guarded_coord(
        rig.connector.clone(),
        rig.roster.clone(),
        &rig.profiles,
        rig.placement.clone(),
    );
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    // The old leader has no live session and observes the successor; it cannot
    // replay its old probe or submit a delayed write.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Standby
    ));
    assert_eq!(rig.state_image(), before);
    assert!(matches!(
        successor.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(2).unwrap() && *mode == ReaderMode::Drain)
    );
}

#[tokio::test]
async fn placement_d2_t9_validator_decodes_successor_and_matches_denials() {
    use crate::control::backend::DesiredTxn;
    // One canonical successor with two encoded participants. The validator must
    // derive exactly these participants from the state write it would commit.
    let seed = D2Rig::start(&[1, 2], 2, 1).await;
    let _ = seed.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    let state = current_state(&seed.model);
    let value = crate::control::codec::encode_state(&CID_BYTES, NATIVE, &state);
    let participants = vec![
        (NodeId::new(1).unwrap(), Incarnation::new(1).unwrap()),
        (NodeId::new(2).unwrap(), Incarnation::new(1).unwrap()),
    ];
    assert_eq!(
        crate::control::codec::participant_incarnations(&state).unwrap(),
        participants,
        "the canonical successor actually encodes both participants"
    );
    let denials: Vec<Vec<u8>> = participants
        .iter()
        .map(|(node, incarnation)| crate::enrollment::denial_key(&CID_BYTES, *node, *incarnation))
        .collect();
    let state_key_value = state_key();
    let write = vec![ControlWrite::Put {
        key: state_key_value.clone(),
        value: value.clone(),
        lease: None,
    }];
    let base = |compares| DesiredTxn {
        cluster: CID_BYTES,
        native: NATIVE,
        compares,
        writes: write.clone(),
    };
    let exact = base(vec![
        ControlCompare::VersionEq(denials[0].clone(), 0),
        ControlCompare::VersionEq(denials[1].clone(), 0),
        ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
    ]);
    assert!(exact.validate().is_ok());

    for compares in [
        // The pre-fix negative control: a canonical two-participant successor
        // paired with a claimed guard list that omits one encoded participant.
        vec![
            ControlCompare::VersionEq(denials[0].clone(), 0),
            ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
        ],
        // extra denial for a non-participant
        vec![
            ControlCompare::VersionEq(denials[0].clone(), 0),
            ControlCompare::VersionEq(denials[1].clone(), 0),
            ControlCompare::VersionEq(
                crate::enrollment::denial_key(
                    &CID_BYTES,
                    NodeId::new(3).unwrap(),
                    Incarnation::new(1).unwrap(),
                ),
                0,
            ),
            ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
        ],
        // unrelated enrollment key
        vec![
            ControlCompare::VersionEq(denials[0].clone(), 0),
            ControlCompare::VersionEq(denials[1].clone(), 0),
            ControlCompare::VersionEq(
                crate::enrollment::principal_key(&CID_BYTES, b"d2-node-1").unwrap(),
                0,
            ),
            ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
        ],
        // malformed denial compare (non-absence)
        vec![
            ControlCompare::VersionEq(denials[0].clone(), 0),
            ControlCompare::ValueEq(denials[1].clone(), vec![1]),
            ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
        ],
        // wrong incarnation for an encoded participant
        vec![
            ControlCompare::VersionEq(denials[0].clone(), 0),
            ControlCompare::VersionEq(
                crate::enrollment::denial_key(
                    &CID_BYTES,
                    NodeId::new(2).unwrap(),
                    Incarnation::new(2).unwrap(),
                ),
                0,
            ),
            ControlCompare::ModRevisionEq(state_key_value.clone(), 1),
        ],
    ] {
        assert!(
            base(compares).validate().is_err(),
            "a mismatched denial guard set is rejected before any backend call"
        );
    }

    // Placeholder/non-state values, foreign identity, extra or leased writes and
    // malformed frames are rejected by the same validator.
    for bad in [
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: exact.compares.clone(),
            writes: vec![ControlWrite::Put {
                key: state_key_value.clone(),
                value: vec![1],
                lease: None,
            }],
        },
        DesiredTxn {
            cluster: [0x99; 16],
            native: NATIVE,
            ..exact.clone()
        },
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE + 1,
            ..exact.clone()
        },
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: exact.compares.clone(),
            writes: vec![
                write[0].clone(),
                ControlWrite::Put {
                    key: leader_key(),
                    value: vec![7],
                    lease: Some(1),
                },
            ],
        },
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: exact.compares.clone(),
            writes: vec![ControlWrite::Put {
                key: state_key_value.clone(),
                value: value.clone(),
                lease: Some(1),
            }],
        },
        DesiredTxn {
            cluster: CID_BYTES,
            native: NATIVE,
            compares: exact.compares.clone(),
            writes: vec![ControlWrite::DeleteExact(state_key_value.clone())],
        },
        {
            let mut malformed = value.clone();
            let last = malformed.len() - 1;
            malformed[last] ^= 0x01;
            DesiredTxn {
                cluster: CID_BYTES,
                native: NATIVE,
                compares: exact.compares.clone(),
                writes: vec![ControlWrite::Put {
                    key: state_key_value.clone(),
                    value: malformed,
                    lease: None,
                }],
            }
        },
    ] {
        assert!(bad.validate().is_err());
    }

    // A valid D05 write commits one state CAS and never writes enrollment/QPUB.
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let _revision = rig.seed_rows(None, &[]);
    let qpub_reads = rig.placement.pointer_reads();
    let enrollment_before = enrollment_keys(&rig.model);
    let before_txns = rig.connector.txn_calls();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert_eq!(rig.connector.txn_calls(), before_txns + 1, "one state CAS");
    assert_eq!(enrollment_keys(&rig.model), enrollment_before);
    assert_eq!(rig.placement.pointer_reads(), qpub_reads);
}

#[tokio::test]
async fn placement_d2_t10_stable_replay_work_counts_and_fresh_authority() {
    use super::super::scheduler::{Step, choose_step};
    use super::Call;

    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let committed = d2_committed(1, 0x71);
    rig.set_committed_pointer(committed);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    rig.probe_committed(1, revision, committed);

    // Count the actual fake-backend work of one stable tick, then require the
    // next hundred quiet ticks to repeat exactly that bounded work.
    let work = || {
        let calls = rig.connector.calls();
        let count =
            |predicate: fn(&Call) -> bool| calls.iter().filter(|call| predicate(call)).count();
        (
            rig.connector.connects().len(),
            count(|call| matches!(call, Call::Range)),
            count(|call| matches!(call, Call::Renew(_))),
            count(|call| matches!(call, Call::Txn(_))),
        )
    };
    let baseline_before = work();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    let baseline_after = work();
    let per_tick = (
        baseline_after.0 - baseline_before.0,
        baseline_after.1 - baseline_before.1,
        baseline_after.2 - baseline_before.2,
        baseline_after.3 - baseline_before.3,
    );
    assert_eq!(
        per_tick.0, 1,
        "one fresh snapshot admission per stable tick"
    );
    assert_eq!(per_tick.2, 1, "one leadership renewal per stable tick");
    assert_eq!(per_tick.3, 0, "no desired write on a stable tick");
    assert!(
        per_tick.1 as i64 <= crate::catalog::kv::MAX_RANGE_PAIRS,
        "pinned/paged snapshot reads stay within the fixture bound: {per_tick:?}"
    );

    let txn_calls = rig.connector.txn_calls();
    let live_before = raw_live(&rig.model, NodeId::new(1).unwrap());
    let state_before = rig.state_image();
    let qpub_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();
    let hundred_before = work();
    for _ in 0..100 {
        assert!(matches!(
            rig.coord.tick().await.unwrap(),
            CoordinatorTick::Stable { .. }
        ));
    }
    let hundred_after = work();
    assert_eq!(
        (
            hundred_after.0 - hundred_before.0,
            hundred_after.1 - hundred_before.1,
            hundred_after.2 - hundred_before.2,
            hundred_after.3 - hundred_before.3,
        ),
        (
            per_tick.0 * 100,
            per_tick.1 * 100,
            per_tick.2 * 100,
            per_tick.3 * 100,
        ),
        "100 stable ticks repeat the single-tick control work exactly"
    );
    assert_eq!(rig.connector.txn_calls(), txn_calls, "zero desired writes");
    assert_eq!(rig.placement.pointer_reads(), qpub_before, "zero QPUB GETs");
    assert_eq!(
        rig.placement.probe_calls(),
        probes_before,
        "zero local probes/physical opens"
    );
    assert_eq!(rig.state_image(), state_before, "zero placement churn");
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_before,
        "zero report rewrites"
    );

    // Preserve node 1's exact assignment revision, report and installed probe.
    // Node 2 joins only as the deterministic excess candidate at a new revision.
    let excess_rev = rig.append_reader(2, 1, ReaderMode::Assign);
    rig.report_empty(2, excess_rev).await;
    let actionable_before = rig.state_image();
    let snapshot = rig.snapshot().await;
    assert_eq!(
        choose_step(&snapshot).unwrap(),
        Some(Step::MarkDrain {
            index: id1(),
            shard: 0,
            node: NodeId::new(2).unwrap(),
            rev: AssignmentRevision::new(excess_rev).unwrap(),
        }),
        "the retained D03 report-only scheduler would drain the excess candidate"
    );

    // Advance CURRENT while the old report and owner remain. The attempt must
    // read fresh authority, refuse MarkDrain and leave desired/live bytes alone.
    let advanced = d2_committed(2, 0x72);
    rig.set_committed_pointer(advanced);
    let reads_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        1,
        "the stale report is compared with one fresh CURRENT read"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        0,
        "no physical probe runs for a stale authority report"
    );
    assert_eq!(rig.state_image(), actionable_before, "no stale drain write");
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_before,
        "the actionable old report is retained"
    );

    // Only the exact new report and physical probe unlock one drain. A ready ->
    // ready replacement advances the generation without a Bootstrapping opener.
    rig.report(
        1,
        revision,
        ReaderReport::ReportedReady {
            generation: 2,
            manifest_digest: [0x72; 32],
        },
    )
    .await;
    rig.probe_committed(1, revision, advanced);
    let reads_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        2,
        "the successful decision performs the pre/post CURRENT comparison"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        1,
        "exactly the configured replacement target is probed"
    );
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(2).unwrap() && *mode == ReaderMode::Drain),
        "the fresh exact evidence authorizes one MarkDrain"
    );

    // A separate membership-denial branch keeps the same still-actionable old
    // report but revokes node 1's enrolment. The report remains sufficient for
    // the D03 report-only scheduler, yet the guarded path refuses to drain and
    // never assigns the revoked incarnation.
    let mut denied = D2Rig::start(&[1, 2], 2, 1).await;
    denied.set_committed_pointer(committed);
    let revision = denied.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    denied.report_ready(1, revision, 1, 0x71).await;
    denied.probe_committed(1, revision, committed);
    let excess_rev = denied.append_reader(2, 1, ReaderMode::Assign);
    denied.report_empty(2, excess_rev).await;
    assert!(matches!(
        choose_step(&denied.snapshot().await).unwrap(),
        Some(Step::MarkDrain { node, .. }) if node == NodeId::new(2).unwrap()
    ));
    assert_eq!(
        denied
            .coord
            .revoke_node(NodeId::new(1).unwrap(), Incarnation::new(1).unwrap())
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let denied_before = denied.state_image();
    let denied_reads = denied.placement.pointer_reads();
    assert!(matches!(
        denied.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(denied.state_image(), denied_before, "no drain write");
    assert_eq!(
        denied.placement.pointer_reads(),
        denied_reads,
        "a denied participant is refused before any QPUB read"
    );
    let (_, rows) = d2_rows(&current_state(&denied.model));
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
        ],
        "no revoked incarnation is assigned and no excess is drained"
    );
}

#[tokio::test]
async fn placement_d2_t11_d03_mode_and_roster_only_mode_never_bypass_guards() {
    // A D03-only fixture keeps its historical scheduling behavior.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model);
    bootstrap(&connector).await;
    let mut d03 = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
    assert!(matches!(
        d03.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    d03.configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    d03.manage_index(id1(), policy_one()).await.unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    assert!(matches!(
        d03.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));

    // A roster-bearing Coordinator without the complete D05 placement inputs
    // may elect, renew and run admin operations, but never schedules a desired
    // change. The D03 positive control above proves the same fixture would.
    let (model, _seed) = model_with_catalog(1);
    let connector = FakeConnector::new(model.clone());
    bootstrap(&connector).await;
    let roster = d2_roster(&[1]);
    let mut roster_only = CoordinatorDriver::with_enrollment(
        connector.clone(),
        CoordinatorId::new(1).unwrap(),
        roster,
    )
    .unwrap();
    assert!(matches!(
        roster_only.tick().await.unwrap(),
        CoordinatorTick::Acquired { .. }
    ));
    roster_only
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    let mut node = NodeDriver::new(
        connector.clone(),
        NodeId::new(1).unwrap(),
        advert(RoleMask::BOTH),
    );
    node.tick().await.unwrap();
    roster_only.manage_index(id1(), policy_one()).await.unwrap();
    let before = raw_state(&model);
    for _ in 0..4 {
        assert!(matches!(
            roster_only.tick().await.unwrap(),
            CoordinatorTick::Stable { .. }
        ));
    }
    assert_eq!(raw_state(&model), before, "no ungated desired change");
}

fn qenr_with_tail(kind: u8, tail: &[u8]) -> Vec<u8> {
    let mut frame = b"QENR".to_vec();
    frame.extend_from_slice(&1u16.to_be_bytes());
    frame.push(kind);
    frame.push(0);
    let mut body = CID_BYTES.to_vec();
    body.extend_from_slice(&NATIVE.to_be_bytes());
    body.extend_from_slice(tail);
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(&body);
    let mut hasher = Sha256::new();
    hasher.update(b"quervant-enrollment-record-v1\0");
    hasher.update(&frame);
    frame.extend_from_slice(&hasher.finalize());
    frame
}

fn enrollment_keys(model: &Arc<Mutex<Model>>) -> Vec<Vec<u8>> {
    let model = model.lock().unwrap();
    model
        .data
        .keys()
        .filter(|key| key.starts_with(b"/quervant/v1/enrollment/"))
        .cloned()
        .collect()
}

#[tokio::test]
async fn placement_d2_pointer_reader_is_bounded_and_fail_closed() {
    use crate::control::placement::{ObjectStorePointerReader, PointerReader};
    use crate::publication::pointer_key;
    use quervant_objectstore::{FakeObjectStore, FaultKind};

    let shard = crate::catalog::RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), id1(), 0)
        .unwrap();
    let key = pointer_key(shard).unwrap();
    let store = Arc::new(FakeObjectStore::immutable());
    let reader = ObjectStorePointerReader::new(Arc::clone(&store));
    assert_eq!(
        reader.read(shard).await.err(),
        Some(ControlError::MissingAuthority),
        "a missing pointer never becomes an inferred Empty authority"
    );

    let initial = PublicationPointer::initial(shard);
    store.insert_raw(&key, &initial.encode().unwrap());
    assert_eq!(reader.read(shard).await.unwrap(), initial);

    // Malformed and oversized bytes are rejected before decoding.
    store.insert_raw(&key, b"garbage");
    assert_eq!(
        reader.read(shard).await.err(),
        Some(ControlError::InvalidAuthority)
    );
    store.insert_raw(&key, &[0u8; 513]);
    assert_eq!(
        reader.read(shard).await.err(),
        Some(ControlError::InvalidAuthority)
    );

    // Provider transport faults are unavailable, never a positive authority.
    let faulted = Arc::new(FakeObjectStore::immutable());
    let faulted_reader = ObjectStorePointerReader::new(Arc::clone(&faulted));
    faulted.insert_raw(&key, &initial.encode().unwrap());
    faulted.set_get_fault(FaultKind::Timeout);
    assert_eq!(
        faulted_reader.read(shard).await.err(),
        Some(ControlError::Unavailable)
    );
    faulted.set_get_fault(FaultKind::ReadInterrupt);
    assert_eq!(
        faulted_reader.read(shard).await.err(),
        Some(ControlError::Unavailable)
    );

    // The request identity is validated before a probe can run.
    let assignment = Assignment::new(
        shard,
        AssignmentRole::Reader,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    assert_eq!(
        crate::control::placement::SlotProbeRequest::new(0, assignment, None).err(),
        Some(ControlError::InvalidInput)
    );
    let writer = Assignment::new(
        shard,
        AssignmentRole::WriterIntent,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(1).unwrap(),
    )
    .unwrap();
    assert_eq!(
        crate::control::placement::SlotProbeRequest::new(NATIVE, writer, None).err(),
        Some(ControlError::InvalidInput)
    );
}

#[tokio::test]
async fn placement_d2_t3b_draining_writer_is_replaced_through_guarded_eligibility() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows(Some(1), &[]);
    let _ = revision;
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (writer, _) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        writer,
        Some(NodeId::new(2).unwrap()),
        "the draining writer intent moves to an eligible enrolled node"
    );
}

#[tokio::test]
async fn placement_d2_t4b_target_two_requires_two_distinct_probed_others() {
    let mut rig = D2Rig::start(&[1, 2, 3], 3, 2).await;
    let revision = rig.seed_rows(
        Some(1),
        &[
            (1, ReaderMode::Assign),
            (2, ReaderMode::Assign),
            (3, ReaderMode::Assign),
        ],
    );
    for node in 1..=3 {
        rig.report_empty(node, revision).await;
    }
    rig.probe_empty(1, revision);
    rig.probe_empty(2, revision);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert_eq!(
        rig.placement.probe_calls(),
        2,
        "exactly the configured target of other readers is probed"
    );
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| { *node == NodeId::new(3).unwrap() && *mode == ReaderMode::Drain })
    );
    assert_eq!(
        rows.iter()
            .filter(|(_, mode)| *mode == ReaderMode::Assign)
            .count(),
        2
    );
}

#[tokio::test]
async fn placement_d2_t11b_guarded_metadata_cleanup_and_alternate_steps() {
    let mut rig = D2Rig::start(&[1, 2, 3], 2, 1).await;
    // A lost live observation (epoch retained) is metadata cleanup.
    assert_eq!(
        rig.nodes.get_mut(&3).unwrap().leave().await.unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows_inc(Some((3, 1)), &[]);
    let _ = revision;
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert!(d2_rows(&current_state(&rig.model)).0.is_none());

    // The same lost-membership rule applies to a reader row.
    let revision = rig.seed_rows_inc(Some((1, 1)), &[(3, 1, ReaderMode::Assign)]);
    let _ = revision;
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (writer, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(writer, Some(NodeId::new(1).unwrap()));
    assert!(rows.is_empty());

    // A divergent managed schema binding is reset from the catalog anchor.
    rewrite_state(&rig.model, |state| {
        state.last_writing_term = state.last_writing_term.max(1);
        state.managed[0].schema_sha = [0x99; 32];
        state.managed[0].shards[0].writer = None;
        state.managed[0].shards[0].readers.clear();
    });
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let state = current_state(&rig.model);
    assert_eq!(
        state.managed[0].schema_sha,
        *rig.snapshot()
            .await
            .catalog_entry(id1())
            .unwrap()
            .schema_sha()
    );
    assert!(d2_rows(&state).0.is_none());

    // A draining writer with no eligible candidate removes only the intent.
    for id in 1..=2 {
        assert_eq!(
            rig.coord
                .set_node_mode(NodeId::new(id).unwrap(), NodeMode::Draining)
                .await
                .unwrap(),
            ChangeOutcome::Changed
        );
    }
    let revision = rig.seed_rows(Some(1), &[]);
    let _ = revision;
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert!(d2_rows(&current_state(&rig.model)).0.is_none());
}

#[tokio::test]
async fn placement_d2_t5b_released_probe_must_name_the_exact_assignment() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Drain)]);
    rig.report_released(1, revision).await;
    let exact = Assignment::new(
        rig.shard,
        AssignmentRole::Reader,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision).unwrap(),
    )
    .unwrap();
    let stale = Assignment::new(
        rig.shard,
        AssignmentRole::Reader,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision - 1).unwrap(),
    )
    .unwrap();
    rig.placement.set_released_assignment(exact, stale);
    let _ = rig.coord.tick().await.unwrap();
    assert!(
        d2_rows(&current_state(&rig.model))
            .1
            .iter()
            .any(|(_, mode)| *mode == ReaderMode::Drain)
    );
    // Only the exact released assignment removes the row.
    rig.placement.set_released(exact);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    assert!(
        !d2_rows(&current_state(&rig.model))
            .1
            .iter()
            .any(|(_, mode)| *mode == ReaderMode::Drain)
    );
}

#[tokio::test]
async fn placement_d2_t2b_authority_errors_and_changes_defer_without_probes() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    rig.probe_empty(1, revision);
    let before = rig.state_image();
    for error in [
        ControlError::MissingAuthority,
        ControlError::InvalidAuthority,
        ControlError::Unavailable,
    ] {
        rig.placement.push_pointer_result(Err(error));
        let outcome = rig.coord.tick().await.unwrap();
        assert!(
            matches!(outcome, CoordinatorTick::Stable { .. }),
            "unexpected outcome for {error:?}: {outcome:?}"
        );
        assert_eq!(rig.state_image(), before);
        assert_eq!(rig.placement.probe_calls(), 0, "no probe without authority");
    }
    // Authority that changes between the two reads invalidates the evidence.
    let first = PublicationPointer::initial(rig.shard);
    let second = PublicationPointer::test_normal(rig.shard, 3, 1, Some(d2_committed(1, 0x71)));
    rig.placement.push_pointer_result(Ok(first));
    rig.placement.push_pointer_result(Ok(second));
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.placement.probe_calls(), 1);
    assert_eq!(rig.state_image(), before);

    // A malformed recovery gate also defers without a probe or write.
    {
        let mut model = rig.model.lock().unwrap();
        let at = model.revision + 1;
        model.put_at(
            at,
            quervant_distributed::catalog::store::recovery_key(rig.shard),
            b"malformed".to_vec(),
            0,
        );
    }
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.placement.probe_calls(), 1);
    assert_eq!(rig.state_image(), before);
}

// ===========================================================================
// D05-D2 F1 — every guarded pointer/probe observation is deadline-bounded.
// ===========================================================================

/// Count only transactions that write the canonical desired state key.
fn d2_state_cas_calls(rig: &D2Rig) -> usize {
    use super::ControlWrite as Write;
    rig.connector
        .calls()
        .iter()
        .filter(|call| match call {
            super::Call::Txn(spec) => spec.writes.iter().any(|write| match write {
                Write::Put { key, .. } | Write::DeleteExact(key) => {
                    key.as_slice() == state_key().as_slice()
                }
            }),
            _ => false,
        })
        .count()
}

/// Build the P-1 excess fixture: node 1 is the exact target, node 2 is excess.
async fn d2_f1_excess_rig() -> D2Rig {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let committed = d2_committed(1, 0x71);
    rig.set_committed_pointer(committed);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    rig.probe_committed(1, revision, committed);
    let excess = rig.append_reader(2, 1, ReaderMode::Assign);
    rig.report_empty(2, excess).await;
    rig
}

async fn d2_f1_drive_changed(rig: &mut D2Rig) {
    // A deadline consumes the tick's local session. Expire the observed leader
    // lease exactly as the server would, then re-elect from fresh state.
    rig.expire_leader_lease();
    for _ in 0..4 {
        match rig.coord.tick().await.unwrap() {
            CoordinatorTick::Changed { .. } => return,
            CoordinatorTick::Acquired { .. } | CoordinatorTick::Stable { .. } => {}
            other => panic!("unexpected recovery tick: {other:?}"),
        }
    }
    panic!("the healthy retry never completed its single transition");
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_stalled_first_pointer_read_expires_and_drops() {
    let mut rig = d2_f1_excess_rig().await;
    let state_before = rig.state_image();
    let live_before = raw_live(&rig.model, NodeId::new(1).unwrap());
    let txns_before = rig.connector.txn_calls();
    let cas_before = d2_state_cas_calls(&rig);
    let witness = rig.placement.push_pointer_pending();

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "a stalled first CURRENT read expires at the active deadline"
    );
    assert_eq!(witness.count(), 1, "the stalled observation was dropped");
    assert_eq!(rig.state_image(), state_before, "no desired write");
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_before,
        "no report rewrite"
    );
    assert_eq!(rig.connector.txn_calls(), txns_before, "no desired CAS");
    let held = rig.placement.probe_calls();
    assert_eq!(held, 0, "the stalled authority read never probed");

    // The healthy retry completes exactly the one intended transition.
    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one state CAS");
    assert_eq!(
        rig.connector.txn_calls(),
        txns_before + 2,
        "election plus one state CAS"
    );
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(2).unwrap() && *mode == ReaderMode::Drain)
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_stalled_second_pointer_read_expires_after_probe() {
    let mut rig = d2_f1_excess_rig().await;
    let committed = d2_committed(1, 0x71);
    let pointer = PublicationPointer::test_normal(rig.shard, 3, 1, Some(committed));
    rig.placement.push_pointer_result(Ok(pointer));
    let witness = rig.placement.push_pointer_pending();
    let state_before = rig.state_image();
    let live_before = raw_live(&rig.model, NodeId::new(1).unwrap());
    let txns_before = rig.connector.txn_calls();
    let cas_before = d2_state_cas_calls(&rig);
    let reads_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "the first read and probe succeeded, then the second read stalled"
    );
    assert_eq!(witness.count(), 1, "the second observation was dropped");
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        2,
        "both CURRENT reads were attempted"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        1,
        "the probe actually succeeded before the second read stalled"
    );
    assert_eq!(rig.state_image(), state_before);
    assert_eq!(raw_live(&rig.model, NodeId::new(1).unwrap()), live_before);
    assert_eq!(rig.connector.txn_calls(), txns_before);

    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one state CAS");
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_stalled_p1_replacement_probe_expires_and_retains_rows() {
    let mut rig = d2_f1_excess_rig().await;
    let witness = rig.placement.stall_probe();
    let state_before = rig.state_image();
    let txns_before = rig.connector.txn_calls();
    let cas_before = d2_state_cas_calls(&rig);
    let reads_before = rig.placement.pointer_reads();

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "a stalled P-1 replacement probe expires at the active deadline"
    );
    assert_eq!(witness.count(), 1, "every child probe future was dropped");
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        1,
        "the pre-probe CURRENT read completed before the probe stalled"
    );
    assert_eq!(rig.state_image(), state_before, "both rows were retained");
    assert_eq!(rig.connector.txn_calls(), txns_before, "no desired CAS");
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
        ]
    );

    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one state CAS");
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_stalled_p3_replacement_probe_expires_and_retains_rows() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let committed = d2_committed(1, 0x71);
    rig.set_committed_pointer(committed);
    let revision = rig.seed_rows(Some(2), &[(1, ReaderMode::Assign), (2, ReaderMode::Assign)]);
    rig.report_ready(2, revision, 1, 0x71).await;
    rig.probe_committed(2, revision, committed);
    let witness = rig.placement.stall_probe();
    let state_before = rig.state_image();
    let txns_before = rig.connector.txn_calls();
    let cas_before = d2_state_cas_calls(&rig);

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "the P-3 target probe is bounded by the active deadline"
    );
    assert_eq!(
        witness.count(),
        1,
        "the stalled P-3 probe future was dropped"
    );
    assert_eq!(rig.state_image(), state_before);
    assert_eq!(rig.connector.txn_calls(), txns_before);
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
        ],
        "the draining reader and its replacement were both retained"
    );

    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one state CAS");
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(1).unwrap() && *mode == ReaderMode::Drain)
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_stalled_release_probe_expires_and_retains_charge() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Drain)]);
    rig.report_released(1, revision).await;
    let witness = rig.placement.stall_probe();
    let state_before = rig.state_image();
    let live_before = raw_live(&rig.model, NodeId::new(1).unwrap());
    let txns_before = rig.connector.txn_calls();
    let cas_before = d2_state_cas_calls(&rig);

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "the exact release probe is bounded by the active deadline"
    );
    assert_eq!(witness.count(), 1, "the stalled release probe was dropped");
    assert_eq!(
        rig.state_image(),
        state_before,
        "the Drain row was retained"
    );
    assert_eq!(raw_live(&rig.model, NodeId::new(1).unwrap()), live_before);
    assert_eq!(rig.connector.txn_calls(), txns_before, "no desired CAS");

    let exact = Assignment::new(
        rig.shard,
        AssignmentRole::Reader,
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision).unwrap(),
    )
    .unwrap();
    rig.placement.set_released(exact);
    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one state CAS");
    assert!(
        d2_rows(&current_state(&rig.model)).1.is_empty(),
        "only the exact settled release removed the row"
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_expired_and_ready_at_deadline_results_are_rejected() {
    use crate::control::backend::await_before;

    let witness = DropCounter::new();
    let held = witness.clone();
    let pending = async move {
        let _held = held;
        std::future::pending::<()>().await;
    };
    assert_eq!(
        await_before(tokio::time::Instant::now(), pending).await,
        Err(ControlError::Deadline),
        "an already-expired deadline is rejected before polling"
    );
    assert_eq!(witness.count(), 1, "the never-polled future was dropped");

    // A result that becomes ready exactly at the deadline is not accepted.
    let deadline = tokio::time::Instant::now();
    assert_eq!(
        await_before(deadline, async { 7 }).await,
        Err(ControlError::Deadline)
    );
}

// ===========================================================================
// D05-D2 F1 — a decisive negative releases unrelated pending probes.
// ===========================================================================

fn d2_assignment(rig: &D2Rig, node: u64, revision_value: u64) -> Assignment {
    Assignment::new(
        rig.shard,
        AssignmentRole::Reader,
        NodeId::new(node).unwrap(),
        Incarnation::new(1).unwrap(),
        AssignmentRevision::new(revision_value).unwrap(),
    )
    .unwrap()
}

/// Three exact Assign rows for a target-two P-1 excess with one missing writer.
async fn d2_f1_target_two_rig(writer: Option<u64>) -> (D2Rig, u64) {
    let mut rig = D2Rig::start(&[1, 2, 3], 3, 2).await;
    let revision = rig.seed_rows(
        writer,
        &[
            (1, ReaderMode::Assign),
            (2, ReaderMode::Assign),
            (3, ReaderMode::Assign),
        ],
    );
    rig.report_empty(1, revision).await;
    rig.report_empty(2, revision).await;
    (rig, revision)
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_target_two_prompt_negative_releases_pending_sibling() {
    let (mut rig, revision) = d2_f1_target_two_rig(None).await;
    // The first target is parked; the second returns a decisive Unavailable.
    rig.probe_empty(1, revision);
    let witness = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 1, revision));
    let state_before = rig.state_image();
    let live_one = raw_live(&rig.model, NodeId::new(1).unwrap());
    let live_two = raw_live(&rig.model, NodeId::new(2).unwrap());
    let reads_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();
    let requests_before = rig.placement.probe_requests().len();
    let cas_before = d2_state_cas_calls(&rig);
    let txns_before = rig.connector.txn_calls();

    let outcome = rig
        .coord
        .tick()
        .await
        .expect("a prompt negative must defer, never become a deadline");
    assert!(
        matches!(outcome, CoordinatorTick::Changed { .. }),
        "independent P0 recovery must proceed in the same tick: {outcome:?}"
    );
    assert_eq!(
        witness.count(),
        1,
        "the unfinished sibling probe future was dropped"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        2,
        "both exact target requests were polled before the negative completed"
    );
    assert_eq!(
        rig.placement.probe_requests()[requests_before..],
        [
            (NodeId::new(1).unwrap(), revision),
            (NodeId::new(2).unwrap(), revision)
        ],
        "both intended exact assignments were requested once"
    );
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        1,
        "the negative skipped the post-probe CURRENT read"
    );
    assert_eq!(
        d2_state_cas_calls(&rig),
        cas_before + 1,
        "exactly one independent recovery desired CAS"
    );
    assert_eq!(
        rig.connector.txn_calls(),
        txns_before + 1,
        "no extra election or desired transaction"
    );
    assert_ne!(rig.state_image(), state_before, "the writer was assigned");
    let (writer, rows) = d2_rows(&current_state(&rig.model));
    assert!(writer.is_some(), "P0 recovery installed a writer intent");
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
            (NodeId::new(3).unwrap(), ReaderMode::Assign),
        ],
        "no reader was drained and no row was otherwise rewritten"
    );
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_one,
        "the first target report is unchanged"
    );
    assert_eq!(
        raw_live(&rig.model, NodeId::new(2).unwrap()),
        live_two,
        "the negative target report is unchanged"
    );

    // A later tick drains only after both exact probes are positive.
    rig.probe_empty(2, revision);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(3).unwrap() && *mode == ReaderMode::Drain),
        "the later all-positive tick performed the single elective drain: {rows:?}"
    );
    assert_eq!(
        d2_state_cas_calls(&rig),
        cas_before + 2,
        "the recovery and drain are separate single CAS writes"
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_negative_first_does_not_invoke_an_unneeded_sibling() {
    let (mut rig, revision) = d2_f1_target_two_rig(None).await;
    let witness = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 2, revision));
    let probes_before = rig.placement.probe_calls();
    let requests_before = rig.placement.probe_requests().len();
    let cas_before = d2_state_cas_calls(&rig);
    let state_before = rig.state_image();

    // Node 1 is the first target and returns Unavailable immediately.
    let outcome = rig.coord.tick().await.expect("prompt negative tick");
    assert!(
        matches!(outcome, CoordinatorTick::Changed { .. }),
        "the negative still admits independent recovery: {outcome:?}"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        1,
        "the negative-first order never polled the pending sibling"
    );
    assert_eq!(
        rig.placement.probe_requests()[requests_before..],
        [(NodeId::new(1).unwrap(), revision)],
        "only the decisive exact request was observed"
    );
    assert_eq!(witness.count(), 0, "the unneeded sibling was never polled");
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1);
    assert_ne!(rig.state_image(), state_before);
    assert_eq!(
        d2_rows(&current_state(&rig.model)).1,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Assign),
            (NodeId::new(3).unwrap(), ReaderMode::Assign),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_mismatched_binding_stops_the_probe_batch() {
    let (mut rig, revision) = d2_f1_target_two_rig(None).await;
    let first = d2_assignment(&rig, 1, revision);
    let wrong = d2_assignment(&rig, 2, revision);
    let binding = slot_binding(&rig.managed(), wrong, SlotTarget::Empty);
    rig.placement
        .set_probe_result_for(first, SlotProbeResult::Empty(binding));
    let witness = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 2, revision));
    let probes_before = rig.placement.probe_calls();
    let cas_before = d2_state_cas_calls(&rig);

    let outcome = rig.coord.tick().await.expect("mismatched binding tick");
    assert!(
        matches!(outcome, CoordinatorTick::Changed { .. }),
        "a mismatched exact binding defers only the elective drain: {outcome:?}"
    );
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        1,
        "the mismatched first result released the pending sibling immediately"
    );
    assert_eq!(witness.count(), 0, "the unneeded sibling was never polled");
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1);
    assert!(
        !d2_rows(&current_state(&rig.model))
            .1
            .iter()
            .any(|(_, mode)| *mode == ReaderMode::Drain),
        "a mismatched binding never drains"
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_pending_only_target_two_expires_with_deadline() {
    let (mut rig, revision) = d2_f1_target_two_rig(None).await;
    let first = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 1, revision));
    let second = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 2, revision));
    let state_before = rig.state_image();
    let reads_before = rig.placement.pointer_reads();
    let probes_before = rig.placement.probe_calls();
    let cas_before = d2_state_cas_calls(&rig);
    let txns_before = rig.connector.txn_calls();

    assert_eq!(
        rig.coord.tick().await.unwrap_err(),
        ControlError::Deadline,
        "pending-only target probes expire with the typed deadline"
    );
    assert_eq!(first.count(), 1, "the first pending probe was dropped");
    assert_eq!(second.count(), 1, "the second pending probe was dropped");
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        2,
        "both pending probes were polled before expiry"
    );
    assert_eq!(
        rig.placement.pointer_reads() - reads_before,
        1,
        "only the pre-probe CURRENT read completed"
    );
    assert_eq!(rig.state_image(), state_before, "no stale desired write");
    assert_eq!(rig.connector.txn_calls(), txns_before, "no desired CAS");
    assert_eq!(d2_state_cas_calls(&rig), cas_before);
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_cancelled_target_two_tick_drops_probes_and_recovers_later() {
    let (mut rig, revision) = d2_f1_target_two_rig(None).await;
    let first = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 1, revision));
    let second = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 2, revision));
    let state_before = rig.state_image();
    let cas_before = d2_state_cas_calls(&rig);

    let cancelled = tokio::time::timeout(Duration::from_millis(250), rig.coord.tick()).await;
    assert!(
        cancelled.is_err(),
        "the tick was cancelled before its deadline"
    );
    assert_eq!(first.count(), 1, "cancellation dropped the first probe");
    assert_eq!(second.count(), 1, "cancellation dropped the second probe");
    assert_eq!(rig.state_image(), state_before, "no partial desired write");
    assert_eq!(d2_state_cas_calls(&rig), cas_before, "no desired CAS");

    let _ = rig
        .placement
        .clear_probe_stall_for(d2_assignment(&rig, 1, revision));
    let _ = rig
        .placement
        .clear_probe_stall_for(d2_assignment(&rig, 2, revision));
    rig.probe_empty(1, revision);
    rig.probe_empty(2, revision);
    d2_f1_drive_changed(&mut rig).await;
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1, "one fresh CAS");
    assert!(
        d2_rows(&current_state(&rig.model))
            .1
            .iter()
            .any(|(node, mode)| { *node == NodeId::new(3).unwrap() && *mode == ReaderMode::Drain }),
        "a fresh invocation drained only after both exact positives"
    );
}

#[tokio::test(start_paused = true)]
async fn placement_d2_f1_p3_negative_first_does_not_invoke_an_unneeded_sibling() {
    let mut rig = D2Rig::start(&[1, 2, 3], 3, 2).await;
    assert_eq!(
        rig.coord
            .set_node_mode(NodeId::new(1).unwrap(), NodeMode::Draining)
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let revision = rig.seed_rows(
        Some(2),
        &[
            (1, ReaderMode::Assign),
            (2, ReaderMode::Assign),
            (3, ReaderMode::Assign),
        ],
    );
    rig.report_empty(2, revision).await;
    rig.report_empty(3, revision).await;
    let witness = rig
        .placement
        .stall_probe_for(d2_assignment(&rig, 3, revision));
    let state_before = rig.state_image();
    let probes_before = rig.placement.probe_calls();
    let requests_before = rig.placement.probe_requests().len();
    let cas_before = d2_state_cas_calls(&rig);

    // The P-3 retirement route shares the same fail-fast evaluation: node 2 is
    // the first exact target and denies the drain without polling node 3.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(
        rig.placement.probe_calls() - probes_before,
        1,
        "the P-3 route did not wait for an irrelevant sibling"
    );
    assert_eq!(
        rig.placement.probe_requests()[requests_before..],
        [(NodeId::new(2).unwrap(), revision)]
    );
    assert_eq!(
        witness.count(),
        0,
        "the unneeded P-3 sibling was not polled"
    );
    assert_eq!(
        rig.state_image(),
        state_before,
        "rows and charges are retained"
    );
    assert_eq!(d2_state_cas_calls(&rig), cas_before);

    // Once both exact targets are positive the same route drains node 1.
    let _ = rig
        .placement
        .clear_probe_stall_for(d2_assignment(&rig, 3, revision));
    rig.probe_empty(2, revision);
    rig.probe_empty(3, revision);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert!(
        rows.iter()
            .any(|(node, mode)| *node == NodeId::new(1).unwrap() && *mode == ReaderMode::Drain),
        "the all-positive P-3 tick retired only the draining reader: {rows:?}"
    );
    assert_eq!(d2_state_cas_calls(&rig), cas_before + 1);
}

/// Disposable oracle for the real missing-owner negative: the same rows and
/// reports stay unchanged, and only a positive physical binding authorizes the
/// drain. The real-service acceptance case supplies that binding through the
/// actual local owner probe; this fixture proves the negative is not vacuous.
#[tokio::test]
async fn placement_d2_f1_missing_owner_negative_is_discriminating() {
    let mut rig = D2Rig::start(&[1, 2], 2, 1).await;
    let committed = d2_committed(1, 0x71);
    rig.set_committed_pointer(committed);
    let revision = rig.seed_rows(Some(1), &[(1, ReaderMode::Assign)]);
    rig.report_ready(1, revision, 1, 0x71).await;
    let excess = rig.append_reader(2, 1, ReaderMode::Assign);
    rig.report_empty(2, excess).await;
    let state_before = rig.state_image();
    let live_one = raw_live(&rig.model, NodeId::new(1).unwrap());
    let live_two = raw_live(&rig.model, NodeId::new(2).unwrap());

    // Exact report and authority, but no installed physical binding.
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Stable { .. }
    ));
    assert_eq!(rig.state_image(), state_before, "no drain without an owner");
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_one,
        "the exact report was not rewritten"
    );
    assert_eq!(raw_live(&rig.model, NodeId::new(2).unwrap()), live_two);

    // Fabricating the exact positive binding is the only changed condition and
    // is sufficient for the otherwise identical drain.
    rig.probe_committed(1, revision, committed);
    assert!(matches!(
        rig.coord.tick().await.unwrap(),
        CoordinatorTick::Changed { .. }
    ));
    let (_, rows) = d2_rows(&current_state(&rig.model));
    assert_eq!(
        rows,
        vec![
            (NodeId::new(1).unwrap(), ReaderMode::Assign),
            (NodeId::new(2).unwrap(), ReaderMode::Drain),
        ],
        "the positive binding closes exactly the missing-owner negative"
    );
    assert_eq!(
        raw_live(&rig.model, NodeId::new(1).unwrap()),
        live_one,
        "the positive control did not rewrite the report"
    );
}
