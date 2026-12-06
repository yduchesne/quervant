//! Real authenticated etcd: bootstrap scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn atomic_bootstrap_and_leader_election() {
    parent_watchdog("atomic_bootstrap_and_leader_election", 180, async move {
        let mut fixture = ClusterFixture::start().await;
        bootstrap_d02(&fixture, 1).await;
        let catalog_before = fixture.root().snapshot(b"/quervant/v1/catalog/").await;

        let mut observer = ControlReader::new(fixture.endpoints(&fixture.pki.observer));
        assert_eq!(
            observer.view().await.unwrap_err(),
            ControlError::NotInitialized
        );

        let control_before_bootstrap = fixture.root().snapshot(b"/quervant/v1/").await;
        let left = fixture.endpoints(&fixture.pki.bootstrap);
        let right = fixture.endpoints(&fixture.pki.bootstrap);
        let (first, second) = tokio::join!(bootstrap_control(left), bootstrap_control(right));
        match (&first, &second) {
            (Ok(_), Err(ControlError::AlreadyInitialized | ControlError::Conflict))
            | (Err(ControlError::AlreadyInitialized | ControlError::Conflict), Ok(_)) => {}
            other => panic!("unexpected concurrent bootstrap pair: {other:?}"),
        }
        let control_after_bootstrap = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &control_before_bootstrap,
            &control_after_bootstrap,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &0u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/state".to_vec(),
                    qctl_record(2, fixture.native(), &[0u8; 18]),
                    0,
                ),
            ],
            &[],
        );
        let before_repeat = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
                .await
                .unwrap_err(),
            ControlError::AlreadyInitialized
        );
        let after_repeat = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            before_repeat, after_repeat,
            "repeated bootstrap writes nothing"
        );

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
        assert_eq!((term.lease, term.version), (0, 1));
        assert_eq!((state.lease, state.version), (0, 1));
        assert_eq!(term.mod_revision, state.mod_revision);
        assert_eq!(
            term.value,
            qctl_record(1, fixture.native(), &0u64.to_be_bytes())
        );
        assert_eq!(state.value, qctl_record(2, fixture.native(), &[0u8; 18]));
        assert!(
            fixture
                .root()
                .exact(b"/quervant/v1/control/leader")
                .await
                .is_none()
        );
        assert!(
            fixture
                .root()
                .exact(b"/quervant/v1/control/nodes/0000000000000001/epoch")
                .await
                .is_none()
        );

        let mut a = coordinator(&fixture, &fixture.pki.coord_a, 1);
        let mut b = coordinator(&fixture, &fixture.pki.coord_b, 2);
        let control_before_election = fixture.root().snapshot(b"/quervant/v1/").await;
        let (ra, rb) = tokio::join!(a.tick(), b.tick());
        let a_won = matches!(ra, Ok(CoordinatorTick::Acquired { term }) if term.get() == 1);
        let b_won = matches!(rb, Ok(CoordinatorTick::Acquired { term }) if term.get() == 1);
        assert_ne!(
            a_won, b_won,
            "exactly one coordinator acquires: {ra:?} {rb:?}"
        );
        let (mut winner, mut loser) = if a_won { (a, b) } else { (b, a) };
        match loser.tick().await {
            Ok(CoordinatorTick::Standby) => {}
            Err(ControlError::Conflict) => {
                assert_eq!(loser.tick().await.unwrap(), CoordinatorTick::Standby);
            }
            other => panic!("unexpected loser tick: {other:?}"),
        }

        let control_after_election = fixture.root().snapshot(b"/quervant/v1/").await;
        let winner_id = if a_won { 1u64 } else { 2u64 };
        let leader_lease = control_after_election
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("leader record")
            .lease;
        assert_raw_delta(
            &control_before_election,
            &control_after_election,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &1u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/leader".to_vec(),
                    qctl_record(
                        3,
                        fixture.native(),
                        &[
                            1u64.to_be_bytes(),
                            winner_id.to_be_bytes(),
                            u64::try_from(leader_lease).unwrap().to_be_bytes(),
                        ]
                        .concat(),
                    ),
                    leader_lease,
                ),
            ],
            &[],
        );
        let term = fixture
            .root()
            .exact(b"/quervant/v1/control/term")
            .await
            .unwrap();
        let leader = fixture
            .root()
            .exact(b"/quervant/v1/control/leader")
            .await
            .unwrap();
        assert_eq!(term.mod_revision, leader.mod_revision);
        assert!(leader.lease > 0);
        let ttl = fixture
            .root()
            .lease_time_to_live(leader.lease)
            .await
            .expect("lease ttl");
        assert!(ttl > 0);

        let control_before_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert!(matches!(
            winner.tick().await.unwrap(),
            CoordinatorTick::Stable { term } if term.get() == 1
        ));
        let control_after_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            control_before_stable, control_after_stable,
            "idle Stable writes nothing"
        );

        let control_before_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(winner.resign().await.unwrap(), ChangeOutcome::Changed);
        let control_after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &control_before_resign,
            &control_after_resign,
            &[],
            &[b"/quervant/v1/control/leader".to_vec()],
        );
        let resigned = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(
            winner
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await
                .unwrap_err(),
            ControlError::NotLeader
        );
        assert_eq!(resigned, fixture.root().snapshot(b"/quervant/v1/").await);
        let control_before_reacquire = fixture.root().snapshot(b"/quervant/v1/").await;
        let acquired = loser.tick().await.unwrap();
        assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() == 2));
        let successor_before_stable = fixture.root().snapshot(b"/quervant/v1/").await;
        assert!(matches!(
            loser.tick().await.unwrap(),
            CoordinatorTick::Stable { term } if term.get() == 2
        ));
        assert_eq!(
            successor_before_stable,
            fixture.root().snapshot(b"/quervant/v1/").await
        );
        let control_after_reacquire = fixture.root().snapshot(b"/quervant/v1/").await;
        let loser_id = if a_won { 2u64 } else { 1u64 };
        let lease = control_after_reacquire
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("leader record")
            .lease;
        let old_lease = control_before_resign
            .records
            .get(b"/quervant/v1/control/leader".as_slice())
            .expect("old leader")
            .lease;
        assert!(
            lease > 0 && lease != old_lease,
            "successor uses a new lease"
        );
        assert_raw_delta(
            &control_before_reacquire,
            &control_after_reacquire,
            &[
                (
                    b"/quervant/v1/control/term".to_vec(),
                    qctl_record(1, fixture.native(), &2u64.to_be_bytes()),
                    0,
                ),
                (
                    b"/quervant/v1/control/leader".to_vec(),
                    qctl_record(
                        3,
                        fixture.native(),
                        &[
                            2u64.to_be_bytes(),
                            loser_id.to_be_bytes(),
                            u64::try_from(lease).unwrap().to_be_bytes(),
                        ]
                        .concat(),
                    ),
                    lease,
                ),
            ],
            &[],
        );
        assert!(matches!(
            winner
                .configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1))
                .await,
            Err(ControlError::NotLeader | ControlError::LeaseLost)
        ));

        let catalog_after = fixture.root().snapshot(b"/quervant/v1/catalog/").await;
        assert_eq!(
            catalog_before.records, catalog_after.records,
            "D02 catalog unchanged"
        );
        assert!(fixture.member_pid(0).is_some());
        assert!(fixture.member_id(0).is_some());

        fixture.finish().await;
    })
    .await;
}
