//! Real authenticated etcd: failover scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn client_partition_and_automatic_coordinator_failover() {
    parent_watchdog(
        "client_partition_and_automatic_coordinator_failover",
        180,
        async move {
            let mut fixture = ClusterFixture::start().await;
            let index = bootstrap_d02(&fixture, 1).await;
            bootstrap_control_or_panic(&fixture).await;

            let proxy = Proxy::start(fixture.client_port_at(0))
                .await
                .expect("proxy");
            let mut a = Coordinator::new(
                fixture.endpoint_for_proxy(&fixture.pki.coord_a, proxy.port()),
                CoordinatorId::new(1).unwrap(),
            );
            assert!(matches!(
                a.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            ));
            a.configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
                .await
                .unwrap();
            a.manage_index(index, policy()).await.unwrap();

            // An additional owned loopback stream is held open while a separate
            // scoped product read succeeds through the same relay.
            let held = tokio::net::TcpStream::connect(("127.0.0.1", proxy.port()))
                .await
                .expect("held relay stream");
            let reader_endpoints = fixture.endpoint_for_proxy(&fixture.pki.observer, proxy.port());
            let mut scoped = ControlReader::new(reader_endpoints);
            let observed = scoped.view().await.expect("scoped relay view");
            assert_eq!(observed.leader().expect("leader").coordinator_id().get(), 1);

            let meta = fixture.root().exact(META_KEY).await.expect("catalog meta");
            let term = fixture
                .root()
                .exact(b"/quervant/v1/control/term")
                .await
                .unwrap();
            let state = fixture
                .root()
                .exact(b"/quervant/v1/control/state")
                .await
                .unwrap();
            let leader = fixture
                .root()
                .exact(b"/quervant/v1/control/leader")
                .await
                .unwrap();
            assert_eq!(
                state.value,
                qctl_record(
                    2,
                    fixture.native(),
                    &state_body(
                        2,
                        &[profile_body(1, 1, 3, 2, 2, 1)],
                        Some(managed_alpha_body())
                    )
                )
            );
            let changed_state = qctl_record(
                2,
                fixture.native(),
                &state_body(
                    3,
                    &[profile_body_mode(1, 1, 3, 2, 2, 1, 2)],
                    Some(managed_alpha_body()),
                ),
            );
            assert_eq!(
                changed_state,
                control::fixture::qctl_state_with_mode(&state.value, 2)
            );
            assert_ne!(
                changed_state, state.value,
                "stale CAS must change desired state"
            );
            let stale = stale_desired_cas(&meta, &term, &state, &leader, changed_state);
            let initial = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(initial.records.get(STATE_KEY), Some(&state));
            assert_eq!(initial.records.get(TERM_KEY), Some(&term));
            assert_eq!(initial.records.get(LEADER_KEY), Some(&leader));
            assert_eq!(initial.records.get(META_KEY), Some(&meta));
            assert!(
                !initial
                    .records
                    .keys()
                    .any(|key| key.starts_with(b"/quervant/v1/control/nodes/"))
            );

            let mut b = coordinator(&fixture, &fixture.pki.coord_b, 2);
            assert!(matches!(b.tick().await.unwrap(), CoordinatorTick::Standby));
            assert_eq!(initial, fixture.root().snapshot(b"/quervant/v1/").await);
            let cancel = tokio_util::sync::CancellationToken::new();
            let task = tokio::spawn({
                let cancel = cancel.clone();
                async move { b.run(cancel).await }
            });
            let owned = OwnedCoordinatorRun::new(cancel, task);

            proxy.partition().await.expect("partition");
            drop(held);
            match a.tick().await {
                Err(
                    ControlError::Unavailable | ControlError::Deadline | ControlError::LeaseLost,
                ) => {}
                other => panic!("unexpected partitioned tick: {other:?}"),
            }
            assert!(matches!(
                a.configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
                    .await,
                Err(ControlError::NotLeader)
            ));
            assert_eq!(fixture.root().exact(STATE_KEY).await, Some(state.clone()));
            assert!(!owned.is_finished());
            // Successor acquires exactly term 2.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            loop {
                if tokio::time::Instant::now() >= deadline {
                    panic!("successor did not acquire after partition");
                }
                let view = tokio::time::timeout_at(deadline, view(&fixture, &fixture.pki.observer))
                    .await
                    .expect("successor view deadline");
                assert!(tokio::time::Instant::now() < deadline);
                if let Some(leader) = view.leader() {
                    assert!(leader.term().get() <= 2, "unexpected later term");
                    if leader.term().get() == 2 {
                        assert_eq!(leader.coordinator_id().get(), 2);
                        break;
                    }
                }
                tokio::time::sleep(
                    Duration::from_millis(200)
                        .min(deadline.saturating_duration_since(tokio::time::Instant::now())),
                )
                .await;
            }
            let state_under_b = fixture
                .root()
                .exact(b"/quervant/v1/control/state")
                .await
                .unwrap();
            assert_eq!(
                state_under_b, state,
                "successor preserves the complete original state record"
            );
            let term2 = fixture
                .root()
                .exact(b"/quervant/v1/control/term")
                .await
                .unwrap();
            let leader2 = fixture
                .root()
                .exact(b"/quervant/v1/control/leader")
                .await
                .unwrap();
            assert_eq!(
                term2.value,
                qctl_record(1, fixture.native(), &2u64.to_be_bytes())
            );
            assert_eq!(
                leader2.value,
                qctl_record(
                    3,
                    fixture.native(),
                    &[
                        2u64.to_be_bytes(),
                        2u64.to_be_bytes(),
                        u64::try_from(leader2.lease).unwrap().to_be_bytes()
                    ]
                    .concat()
                )
            );
            assert!(leader2.lease > 0 && leader2.lease != leader.lease);
            assert_eq!(term2.mod_revision, leader2.mod_revision);
            assert_eq!(term2.version, 3, "term increments once from version 2");
            assert_eq!(leader2.version, 1);
            let meta_now = fixture.root().exact(META_KEY).await.unwrap();
            assert_eq!(
                initial
                    .records
                    .get(b"/quervant/v1/catalog/meta".as_slice())
                    .unwrap(),
                &meta_now,
                "catalog metadata unchanged"
            );

            let elected = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_expire_then_elect(&initial, &elected, 2, 2);

            proxy.restore().await.expect("restore");
            assert!(matches!(a.tick().await.unwrap(), CoordinatorTick::Standby));
            let restored = scoped.view().await.expect("restored scoped relay view");
            let observed = restored.leader().expect("successor leader");
            assert_eq!(
                (observed.term().get(), observed.coordinator_id().get()),
                (2, 2)
            );
            assert_eq!(elected, fixture.root().snapshot(b"/quervant/v1/").await);
            let mut stale_client = fixture.raw_client(&fixture.pki.coord_a).await;
            let before_stale = fixture.root().snapshot(b"/quervant/v1/").await;
            let (succeeded, _) = stale_client.try_txn(stale).await.expect("stale txn");
            assert!(!succeeded, "stale term/lease transaction must be refused");
            let after_stale = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                before_stale, after_stale,
                "refused stale CAS changes nothing"
            );
            assert!(matches!(
                a.configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
                    .await,
                Err(ControlError::NotLeader | ControlError::LeaseLost)
            ));

            assert_eq!(after_stale.records.get(STATE_KEY), Some(&state));
            assert_eq!(after_stale, fixture.root().snapshot(b"/quervant/v1/").await);

            assert!(!owned.is_finished(), "run still active before cancellation");
            owned.stop().await.expect("R03 run join");
            proxy.stop().await.expect("proxy stop");

            fixture.finish().await;
        },
    )
    .await;
}
