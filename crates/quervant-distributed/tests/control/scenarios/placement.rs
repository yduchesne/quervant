//! Real authenticated etcd: placement scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn deterministic_placement_reports_and_drain() {
    parent_watchdog(
        "deterministic_placement_reports_and_drain",
        180,
        async move {
            let mut fixture = ClusterFixture::start().await;
            let index = bootstrap_d02(&fixture, 1).await;
            bootstrap_control_or_panic(&fixture).await;

            async fn tick_exact(
                fixture: &mut ClusterFixture,
                coord: &mut Coordinator,
                profiles: &[Vec<u8>],
                managed: Option<Vec<u8>>,
                seq: u64,
            ) {
                let state_key = b"/quervant/v1/control/state".to_vec();
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                match coord.tick().await.unwrap() {
                    CoordinatorTick::Changed {
                        term,
                        state_revision,
                    } => {
                        assert_eq!(term.get(), 1);
                        assert_eq!(state_revision.get(), seq);
                    }
                    other => panic!("expected Changed({seq}): {other:?}"),
                }
                let after = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_raw_delta(
                    &before,
                    &after,
                    &[(
                        state_key,
                        qctl_record(2, fixture.native(), &state_body(seq, profiles, managed)),
                        0,
                    )],
                    &[],
                );
                let view = view(fixture, &fixture.pki.observer).await;
                assert_eq!(view.state_revision(), seq);
            }

            async fn report_exact(
                fixture: &mut ClusterFixture,
                node: &mut NodeAgent,
                request: ReportRequest,
                node_info: (u64, u8, u64, i64),
                report: (u64, u64, u8, u64, [u8; 32]),
            ) {
                let (node_id, roles, seq, lease) = node_info;
                let (rev, index, phase, generation, digest) = report;
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                let live = format!("/quervant/v1/control/nodes/{node_id:016x}/live").into_bytes();
                assert!(lease > 0);
                assert_eq!(before.records.get(&live).expect("live lease").lease, lease);
                assert_eq!(node.report(request).await.unwrap(), ChangeOutcome::Changed);
                let after = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_raw_delta(
                    &before,
                    &after,
                    &[(
                        live,
                        qctl_record(
                            5,
                            fixture.native(),
                            &live_report_body(
                                (node_id, 1, u64::try_from(lease).unwrap(), seq, roles),
                                (index, 0, rev, phase, generation, digest),
                            ),
                        ),
                        lease,
                    )],
                    &[],
                );
            }

            async fn report_no_write(
                fixture: &mut ClusterFixture,
                node: &mut NodeAgent,
                request: ReportRequest,
                expected: ControlResult<ChangeOutcome>,
            ) {
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_eq!(node.report(request).await, expected);
                assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            }

            async fn stable_exact(fixture: &mut ClusterFixture, coord: &mut Coordinator) {
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                assert!(matches!(
                    coord.tick().await.unwrap(),
                    CoordinatorTick::Stable { term } if term.get() == 1
                ));
                assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            }

            async fn renew_nodes(fixture: &mut ClusterFixture, nodes: &mut [NodeAgent]) {
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                for node in nodes {
                    assert!(matches!(
                        node.tick().await.unwrap(),
                        NodeTick::Renewed { incarnation } if incarnation.get() == 1
                    ));
                }
                assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            }

            let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
            assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            ));
            let state_key = b"/quervant/v1/control/state".to_vec();
            let a = profile_body(1, 1, 3, 2, 2, 1);
            let b = profile_body(2, 2, 3, 2, 2, 1);
            let c = profile_body(3, 3, 3, 2, 2, 1);
            let d = profile_body(4, 1, 1, 2, 0, 1);
            let mut before = fixture.root().snapshot(b"/quervant/v1/").await;
            coord
                .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(1, std::slice::from_ref(&a), None),
                    ),
                    0,
                )],
                &[],
            );
            before = after;
            coord
                .configure_node(profile(2, 2, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(2, &[a.clone(), b.clone()], None),
                    ),
                    0,
                )],
                &[],
            );
            before = after;
            coord
                .configure_node(profile(3, 3, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(3, &[a.clone(), b.clone(), c.clone()], None),
                    ),
                    0,
                )],
                &[],
            );
            before = after;
            coord
                .configure_node(profile(4, 1, RoleMask::READER, 2, 0, 1))
                .await
                .unwrap();
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(4, &[a.clone(), b.clone(), c.clone(), d.clone()], None),
                    ),
                    0,
                )],
                &[],
            );
            before = after;
            assert_eq!(
                coord.manage_index(index, policy()).await.unwrap(),
                ChangeOutcome::Changed
            );
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before,
                &after,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(
                            5,
                            &[a.clone(), b.clone(), c.clone(), d.clone()],
                            Some(managed_alpha_body()),
                        ),
                    ),
                    0,
                )],
                &[],
            );
            let before_noop = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                coord
                    .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                    .await
                    .unwrap(),
                ChangeOutcome::Unchanged
            );
            let after_noop = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(before_noop, after_noop, "no-op configure rewrites nothing");
            assert_eq!(
                coord
                    .configure_node(profile(1, 1, RoleMask::BOTH, 1, 2, 1))
                    .await
                    .unwrap_err(),
                ControlError::InvalidInput
            );
            assert_eq!(after_noop, fixture.root().snapshot(b"/quervant/v1/").await);
            assert_eq!(
                coord.manage_index(index, policy()).await.unwrap(),
                ChangeOutcome::Unchanged
            );
            assert_eq!(after_noop, fixture.root().snapshot(b"/quervant/v1/").await);

            let mut nodes: Vec<NodeAgent> = (0..4)
                .map(|position| {
                    let roles = if position == 3 {
                        RoleMask::READER
                    } else {
                        RoleMask::BOTH
                    };
                    node_agent(&fixture, position, roles)
                })
                .collect();
            let mut leases = [0i64; 4];
            for (position, node) in nodes.iter_mut().enumerate() {
                let id = u64::try_from(position).unwrap() + 1;
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                assert!(matches!(
                    node.tick().await.unwrap(),
                    NodeTick::Registered { incarnation } if incarnation.get() == 1
                ));
                let after = fixture.root().snapshot(b"/quervant/v1/").await;
                let epoch_key = format!("/quervant/v1/control/nodes/{id:016x}/epoch").into_bytes();
                let live_key = format!("/quervant/v1/control/nodes/{id:016x}/live").into_bytes();
                let lease = after.records.get(&live_key).expect("live lease").lease;
                assert!(lease > 0);
                leases[position] = lease;
                let roles = if position == 3 {
                    RoleMask::READER.get()
                } else {
                    RoleMask::BOTH.get()
                };
                assert_raw_delta(
                    &before,
                    &after,
                    &[
                        (
                            epoch_key,
                            qctl_record(
                                4,
                                fixture.native(),
                                &[id.to_be_bytes(), 1u64.to_be_bytes()].concat(),
                            ),
                            0,
                        ),
                        (
                            live_key,
                            qctl_record(
                                5,
                                fixture.native(),
                                &live_body(id, 1, u64::try_from(lease).unwrap(), roles),
                            ),
                            lease,
                        ),
                    ],
                    &[],
                );
            }
            let profiles = vec![
                profile_body_mode(1, 1, 3, 2, 2, 1, 1),
                profile_body_mode(2, 2, 3, 2, 2, 1, 1),
                profile_body_mode(3, 3, 3, 2, 2, 1, 1),
                profile_body_mode(4, 1, 1, 2, 0, 1, 1),
            ];
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles,
                Some(managed_alpha_rows(Some((1, 1, 6)), &[])),
                6,
            )
            .await;
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles,
                Some(managed_alpha_rows(Some((1, 1, 6)), &[(2, 1, 7, 1)])),
                7,
            )
            .await;
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles,
                Some(managed_alpha_rows(
                    Some((1, 1, 6)),
                    &[(2, 1, 7, 1), (3, 1, 8, 1)],
                )),
                8,
            )
            .await;
            stable_exact(&mut fixture, &mut coord).await;

            let placed = view(&fixture, &fixture.pki.observer).await;
            let shard = &placed.managed()[0].shards()[0];
            let writer = shard.writer().expect("writer intent");
            assert_eq!(writer.node_id().get(), 1);
            assert_eq!(writer.incarnation().get(), 1);
            assert_eq!(writer.assignment_revision().get(), 6);
            assert_eq!(
                shard
                    .readers()
                    .iter()
                    .map(|reader| (
                        reader.assignment().node_id().get(),
                        reader.assignment().incarnation().get(),
                        reader.assignment().assignment_revision().get(),
                        reader.desired_mode()
                    ))
                    .collect::<Vec<_>>(),
                vec![(2, 1, 7, ReaderMode::Assign), (3, 1, 8, ReaderMode::Assign)]
            );
            let mut reader_nodes: Vec<u64> = shard
                .readers()
                .iter()
                .map(|reader| reader.assignment().node_id().get())
                .collect();
            reader_nodes.sort_unstable();
            assert_eq!(reader_nodes, vec![2, 3]);
            let domains = reader_nodes
                .iter()
                .map(|id| {
                    placed
                        .nodes()
                        .iter()
                        .find(|node| node.profile().node_id().get() == *id)
                        .unwrap()
                        .profile()
                        .domain()
                        .get()
                })
                .collect::<Vec<_>>();
            assert_eq!(domains, vec![2, 3]);
            renew_nodes(&mut fixture, &mut nodes).await;

            let (rev_b, inc_b) = reader_assignment(&fixture, 0, 2).await;
            let (rev_c, inc_c) = reader_assignment(&fixture, 0, 3).await;
            let (mut node_b, mut node_c) = {
                let rest = std::mem::take(&mut nodes);
                let mut iter = rest.into_iter();
                let a = iter.next().expect("A");
                let b = iter.next().expect("B");
                let c = iter.next().expect("C");
                let d = iter.next().expect("D");
                nodes = vec![a, d];
                (b, c)
            };
            for (seq, phase, generation, digest, ready) in [
                (1u64, 1u8, 0u64, [0u8; 32], false),
                (2, 2, 7, [0x71; 32], true),
            ] {
                let request = if ready {
                    ReportRequest::new(
                        index,
                        0,
                        rev_b,
                        inc_b,
                        ReaderReport::ReportedReady {
                            generation: 7,
                            manifest_digest: [0x71; 32],
                        },
                    )
                    .unwrap()
                } else {
                    ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Bootstrapping).unwrap()
                };
                report_exact(
                    &mut fixture,
                    &mut node_b,
                    request,
                    (2, 3, seq, leases[1]),
                    (7, index.get(), phase, generation, digest),
                )
                .await;
            }
            for (seq, phase, generation, digest, ready) in [
                (1u64, 1u8, 0u64, [0u8; 32], false),
                (2, 2, 7, [0x71; 32], true),
            ] {
                let request = if ready {
                    ReportRequest::new(
                        index,
                        0,
                        rev_c,
                        inc_c,
                        ReaderReport::ReportedReady {
                            generation: 7,
                            manifest_digest: [0x71; 32],
                        },
                    )
                    .unwrap()
                } else {
                    ReportRequest::new(index, 0, rev_c, inc_c, ReaderReport::Bootstrapping).unwrap()
                };
                report_exact(
                    &mut fixture,
                    &mut node_c,
                    request,
                    (3, 3, seq, leases[2]),
                    (8, index.get(), phase, generation, digest),
                )
                .await;
            }
            nodes.insert(1, node_b);
            nodes.insert(2, node_c);
            renew_nodes(&mut fixture, &mut nodes).await;
            for (_case, report, expected) in [
                (
                    "R02-B-duplicate",
                    ReaderReport::ReportedReady {
                        generation: 7,
                        manifest_digest: [0x71; 32],
                    },
                    Ok(ChangeOutcome::Unchanged),
                ),
                (
                    "R02-B-digest",
                    ReaderReport::ReportedReady {
                        generation: 7,
                        manifest_digest: [0x72; 32],
                    },
                    Err(ControlError::InvalidTransition),
                ),
                (
                    "R02-B-lower",
                    ReaderReport::ReportedReady {
                        generation: 6,
                        manifest_digest: [0x71; 32],
                    },
                    Err(ControlError::InvalidTransition),
                ),
                (
                    "R02-B-early-release",
                    ReaderReport::Released,
                    Err(ControlError::InvalidTransition),
                ),
            ] {
                report_no_write(
                    &mut fixture,
                    &mut nodes[1],
                    ReportRequest::new(index, 0, rev_b, inc_b, report).unwrap(),
                    expected,
                )
                .await;
            }

            let profiles_b_drain = vec![
                profile_body_mode(1, 1, 3, 2, 2, 1, 1),
                profile_body_mode(2, 2, 3, 2, 2, 1, 2),
                profile_body_mode(3, 3, 3, 2, 2, 1, 1),
                profile_body_mode(4, 1, 1, 2, 0, 1, 1),
            ];
            let profiles_c_drain = vec![
                profile_body_mode(1, 1, 3, 2, 2, 1, 1),
                profile_body_mode(2, 2, 3, 2, 2, 1, 1),
                profile_body_mode(3, 3, 3, 2, 2, 1, 2),
                profile_body_mode(4, 1, 1, 2, 0, 1, 1),
            ];
            let state_key = b"/quervant/v1/control/state".to_vec();
            let before_mode = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                coord
                    .set_node_mode(NodeId::new(2).unwrap(), NodeMode::Draining)
                    .await
                    .unwrap(),
                ChangeOutcome::Changed
            );
            let after_mode = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before_mode,
                &after_mode,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(
                            9,
                            &profiles_b_drain,
                            Some(managed_alpha_rows(
                                Some((1, 1, 6)),
                                &[(2, 1, 7, 1), (3, 1, 8, 1)],
                            )),
                        ),
                    ),
                    0,
                )],
                &[],
            );
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles_b_drain,
                Some(managed_alpha_rows(
                    Some((1, 1, 6)),
                    &[(2, 1, 7, 1), (3, 1, 8, 1), (4, 1, 10, 1)],
                )),
                10,
            )
            .await;
            let draining = view(&fixture, &fixture.pki.observer).await;
            let shard = &draining.managed()[0].shards()[0];
            assert!(
                shard
                    .readers()
                    .iter()
                    .any(|reader| reader.assignment().node_id().get() == 4),
                "a distinct-domain spare (node 4) is added"
            );
            assert!(
                shard
                    .readers()
                    .iter()
                    .all(|reader| reader.desired_mode() == ReaderMode::Assign)
            );
            let d_rev_inc = shard
                .readers()
                .iter()
                .find(|reader| reader.assignment().node_id().get() == 4)
                .map(|reader| {
                    (
                        reader.assignment().assignment_revision(),
                        reader.assignment().incarnation(),
                    )
                })
                .unwrap();
            assert_eq!((d_rev_inc.0.get(), d_rev_inc.1.get()), (10, 1));
            assert_eq!(shard.readers().len(), 3);
            let domains = shard
                .readers()
                .iter()
                .map(|reader| {
                    draining
                        .nodes()
                        .iter()
                        .find(|node| node.profile().node_id() == reader.assignment().node_id())
                        .unwrap()
                        .profile()
                        .domain()
                        .get()
                })
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(domains, std::collections::BTreeSet::from([1, 2, 3]));
            stable_exact(&mut fixture, &mut coord).await;
            renew_nodes(&mut fixture, &mut nodes).await;
            // D's wrong tuple cannot start draining B.
            report_exact(
                &mut fixture,
                &mut nodes[3],
                ReportRequest::new(
                    index,
                    0,
                    d_rev_inc.0,
                    d_rev_inc.1,
                    ReaderReport::Bootstrapping,
                )
                .unwrap(),
                (4, 1, 1, leases[3]),
                (10, index.get(), 1, 0, [0u8; 32]),
            )
            .await;
            report_exact(
                &mut fixture,
                &mut nodes[3],
                ReportRequest::new(
                    index,
                    0,
                    d_rev_inc.0,
                    d_rev_inc.1,
                    ReaderReport::ReportedReady {
                        generation: 9,
                        manifest_digest: [0x72; 32],
                    },
                )
                .unwrap(),
                (4, 1, 2, leases[3]),
                (10, index.get(), 2, 9, [0x72; 32]),
            )
            .await;
            stable_exact(&mut fixture, &mut coord).await;
            let before_drain = view(&fixture, &fixture.pki.observer).await;
            let b = before_drain.managed()[0].shards()[0]
                .readers()
                .iter()
                .find(|reader| reader.assignment().node_id().get() == 2)
                .unwrap();
            assert_eq!(
                b.desired_mode(),
                ReaderMode::Assign,
                "wrong tuple does not drain"
            );
            // B and C advance to D's exact tuple, then B may drain with its token.
            report_exact(
                &mut fixture,
                &mut nodes[1],
                ReportRequest::new(
                    index,
                    0,
                    rev_b,
                    inc_b,
                    ReaderReport::ReportedReady {
                        generation: 9,
                        manifest_digest: [0x72; 32],
                    },
                )
                .unwrap(),
                (2, 3, 3, leases[1]),
                (7, index.get(), 2, 9, [0x72; 32]),
            )
            .await;
            report_exact(
                &mut fixture,
                &mut nodes[2],
                ReportRequest::new(
                    index,
                    0,
                    rev_c,
                    inc_c,
                    ReaderReport::ReportedReady {
                        generation: 9,
                        manifest_digest: [0x72; 32],
                    },
                )
                .unwrap(),
                (3, 3, 3, leases[2]),
                (8, index.get(), 2, 9, [0x72; 32]),
            )
            .await;
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles_b_drain,
                Some(managed_alpha_rows(
                    Some((1, 1, 6)),
                    &[(2, 1, 7, 2), (3, 1, 8, 1), (4, 1, 10, 1)],
                )),
                11,
            )
            .await;
            let drain_view = view(&fixture, &fixture.pki.observer).await;
            let b = drain_view.managed()[0].shards()[0]
                .readers()
                .iter()
                .find(|reader| reader.assignment().node_id().get() == 2)
                .unwrap();
            assert_eq!(b.desired_mode(), ReaderMode::Drain);
            assert_eq!(
                b.assignment().assignment_revision(),
                rev_b,
                "drain preserves token"
            );
            assert_eq!(b.assignment().incarnation(), inc_b);
            assert!(
                drain_view.managed()[0].shards()[0]
                    .readers()
                    .iter()
                    .filter(|reader| reader.desired_mode() == ReaderMode::Assign)
                    .count()
                    <= 2
            );
            assert_eq!(drain_view.managed()[0].shards()[0].readers().len(), 3);
            assert_eq!(
                drain_view.managed()[0].shards()[0]
                    .readers()
                    .iter()
                    .map(|reader| reader.observed())
                    .collect::<Vec<_>>(),
                vec![
                    quervant_distributed::control::ObservedReader::ReportedReady {
                        generation: 9,
                        manifest_digest: [0x72; 32]
                    };
                    3
                ]
            );
            renew_nodes(&mut fixture, &mut nodes).await;
            // Exact Released removes only the retiring row.
            report_exact(
                &mut fixture,
                &mut nodes[1],
                ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
                (2, 3, 4, leases[1]),
                (7, index.get(), 3, 0, [0u8; 32]),
            )
            .await;
            report_no_write(
                &mut fixture,
                &mut nodes[1],
                ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
                Ok(ChangeOutcome::Unchanged),
            )
            .await;
            tick_exact(
                &mut fixture,
                &mut coord,
                &profiles_b_drain,
                Some(managed_alpha_rows(
                    Some((1, 1, 6)),
                    &[(3, 1, 8, 1), (4, 1, 10, 1)],
                )),
                12,
            )
            .await;
            let after_release = view(&fixture, &fixture.pki.observer).await;
            assert!(
                after_release.managed()[0].shards()[0]
                    .readers()
                    .iter()
                    .all(|reader| reader.assignment().node_id().get() != 2)
            );
            report_no_write(
                &mut fixture,
                &mut nodes[1],
                ReportRequest::new(index, 0, rev_b, inc_b, ReaderReport::Released).unwrap(),
                Err(ControlError::StaleAssignment),
            )
            .await;
            stable_exact(&mut fixture, &mut coord).await;
            // Re-enabling B causes no elective movement.
            let before_enable = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                coord
                    .set_node_mode(NodeId::new(2).unwrap(), NodeMode::Enabled)
                    .await
                    .unwrap(),
                ChangeOutcome::Changed
            );
            let after_enable = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before_enable,
                &after_enable,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(
                            13,
                            &profiles,
                            Some(managed_alpha_rows(
                                Some((1, 1, 6)),
                                &[(3, 1, 8, 1), (4, 1, 10, 1)],
                            )),
                        ),
                    ),
                    0,
                )],
                &[],
            );
            renew_nodes(&mut fixture, &mut nodes).await;
            stable_exact(&mut fixture, &mut coord).await;

            // No-spare case: B withdraws, C drains with no distinct domain left.
            let before_leave = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(nodes[1].leave().await.unwrap(), ChangeOutcome::Changed);
            let after_leave = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before_leave,
                &after_leave,
                &[],
                &[b"/quervant/v1/control/nodes/0000000000000002/live".to_vec()],
            );
            let before_c_drain = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                coord
                    .set_node_mode(NodeId::new(3).unwrap(), NodeMode::Draining)
                    .await
                    .unwrap(),
                ChangeOutcome::Changed
            );
            let after_c_drain = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(
                &before_c_drain,
                &after_c_drain,
                &[(
                    state_key.clone(),
                    qctl_record(
                        2,
                        fixture.native(),
                        &state_body(
                            14,
                            &profiles_c_drain,
                            Some(managed_alpha_rows(
                                Some((1, 1, 6)),
                                &[(3, 1, 8, 1), (4, 1, 10, 1)],
                            )),
                        ),
                    ),
                    0,
                )],
                &[],
            );
            stable_exact(&mut fixture, &mut coord).await;
            let no_spare = view(&fixture, &fixture.pki.observer).await;
            let c = no_spare.managed()[0].shards()[0]
                .readers()
                .iter()
                .find(|reader| reader.assignment().node_id().get() == 3)
                .expect("C retained");
            assert_eq!(c.desired_mode(), ReaderMode::Assign);
            assert_eq!(c.assignment().assignment_revision(), rev_c);
            assert_eq!(c.assignment().incarnation(), inc_c);
            assert_eq!(
                c.observed(),
                quervant_distributed::control::ObservedReader::ReportedReady {
                    generation: 9,
                    manifest_digest: [0x72; 32]
                }
            );
            assert_eq!(
                no_spare.managed()[0].shards()[0]
                    .readers()
                    .iter()
                    .map(|reader| (
                        reader.assignment().node_id().get(),
                        reader.assignment().incarnation().get(),
                        reader.assignment().assignment_revision().get(),
                        reader.desired_mode()
                    ))
                    .collect::<Vec<_>>(),
                vec![
                    (3, 1, 8, ReaderMode::Assign),
                    (4, 1, 10, ReaderMode::Assign)
                ]
            );
            assert!(
                no_spare.managed()[0].shards()[0]
                    .diagnostics()
                    .contains(&quervant_distributed::control::Diagnostic::DrainPending)
            );

            fixture.finish().await;
        },
    )
    .await;
}
