//! Real authenticated etcd: quorum scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn raft_member_failure_quorum_loss_and_recovery() {
    parent_watchdog("raft_member_failure_quorum_loss_and_recovery", 240, async move {
    let mut fixture = ClusterFixture::start().await;
    let index = bootstrap_d02(&fixture, 1).await;
    bootstrap_control_or_panic(&fixture).await;

    let native = fixture.native();
    let identities: Vec<_> = (0..3).map(|i| (fixture.member_id(i), fixture.member_pid(i), fixture.client_port_at(i))).collect();
    let leader_member = fixture.raft_leader().await;
    let leader_ordinal = fixture.ordinal_of(leader_member);
    let mut order = [0usize; 3];
    order[0] = leader_ordinal;
    let rest: Vec<usize> = (0..3).filter(|index| *index != leader_ordinal).collect();
    order[1] = rest[0];
    order[2] = rest[1];

    let mut coord = Coordinator::new(
        fixture.endpoints_ordered(&fixture.pki.coord_a, &order),
        CoordinatorId::new(1).unwrap(),
    );
    assert!(
        matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1)
    );
    coord
        .configure_node(profile(1, 1, RoleMask::BOTH, 2, 2, 1))
        .await
        .unwrap();
    coord.manage_index(index, policy()).await.unwrap();
    let table_before = fixture.root().snapshot(b"/quervant/v1/catalog/").await;
    let original_state = fixture
        .root()
        .exact(b"/quervant/v1/control/state")
        .await
        .unwrap();

    assert_eq!(original_state.value, qctl_record(2, native, &state_body(2,
        &[profile_body(1, 1, 3, 2, 2, 1)], Some(managed_alpha_body()))));
    let original = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_eq!(original.records.get(STATE_KEY), Some(&original_state));
    assert!(!original.records.keys().any(|key| key.starts_with(b"/quervant/v1/control/nodes/")));

    // Abruptly stop the actual Raft leader.
    fixture.stop_member(leader_ordinal).await;
    let new_leader = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    assert_ne!(new_leader, leader_member);

    // The first failed-endpoint operation must precede any reacquisition.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    match tokio::time::timeout_at(deadline, coord.tick()).await.expect("first failed endpoint tick") {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        Err(ControlError::LeaseLost) => {
            let config = fixture.config_at(&fixture.pki.observer, fixture.client_port_at(leader_ordinal));
            let mut failed_reader = ControlReader::new(ControlEndpoints::new(vec![config]).unwrap());
            assert!(matches!(tokio::time::timeout_at(deadline, failed_reader.view()).await.expect("failed endpoint read"),
                Err(ControlError::Unavailable | ControlError::Deadline)));
        }
        other => panic!("unexpected first failed endpoint result: {other:?}"),
    }
    assert!(tokio::time::Instant::now() < deadline);
    assert_eq!(fixture.exact_retry(STATE_KEY, deadline.saturating_duration_since(tokio::time::Instant::now())).await, original_state);

    // The same handle loses its pinned failed endpoint and reacquires.
    loop {
        if tokio::time::Instant::now() >= deadline {
            panic!("coordinator did not reacquire after leader loss");
        }
        let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("recovery tick deadline");
        assert!(tokio::time::Instant::now() < deadline);
        match tick {
            Ok(CoordinatorTick::Acquired { term }) if term.get() == 2 => break,
            Ok(CoordinatorTick::Standby) => {
                tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
            }
            Err(
                ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::LeaseUncertain
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await,
            other => panic!("unexpected leader-loss tick: {other:?}"),
        }
    }
    let term2_state = fixture
        .exact_retry(b"/quervant/v1/control/state", Duration::from_secs(30))
        .await;
    assert_eq!(
        term2_state, original_state,
        "term2 preserves the complete original state record"
    );
    let term2_term = fixture
        .exact_retry(b"/quervant/v1/control/term", Duration::from_secs(30))
        .await;
    let actual_term = u64::from_be_bytes(
        term2_term.value[36..44]
            .try_into()
            .expect("term body width"),
    );
    assert_eq!(actual_term, 2, "exact successor term");
    let term2_leader = fixture
        .exact_retry(b"/quervant/v1/control/leader", Duration::from_secs(30))
        .await;
    assert_eq!(actual_term, 2, "exact successor term");
    assert!(term2_leader.lease > 0);
    assert_eq!(term2_leader.version, 1);

    let term2_image = fixture.snapshot_retry(b"/quervant/v1/", Duration::from_secs(30)).await;
    assert_expire_then_elect(&original, &term2_image, 2, 1);
    assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 2));
    assert_eq!(term2_image, fixture.root().snapshot(b"/quervant/v1/").await);

    // Stop one survivor, leaving exactly one member: no quorum.
    let survivors = fixture.live_ordinals();
    assert_eq!(survivors.len(), 2);
    let victim = *survivors.iter().min().unwrap();
    fixture.stop_member(victim).await;
    let remaining = fixture.live_ordinals();
    assert_eq!(remaining.len(), 1);
    fixture
        .wait_no_quorum(remaining[0], Duration::from_secs(12))
        .await;
    match coord.tick().await {
        Err(
            ControlError::Unavailable
            | ControlError::Deadline
            | ControlError::LeaseLost
            | ControlError::NotLeader,
        ) => {}
        other => panic!("unexpected no-quorum tick: {other:?}"),
    }
    let survivor = remaining[0];
    let survivor_endpoints = ControlEndpoints::new(vec![
        fixture.config_at(&fixture.pki.coord_a, fixture.client_port_at(survivor)),
    ])
    .unwrap();
    let mut fresh_reader = ControlReader::new(
        ControlEndpoints::new(vec![
            fixture.config_at(&fixture.pki.observer, fixture.client_port_at(survivor)),
        ])
        .unwrap(),
    );
    match fresh_reader.view().await {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        other => panic!("fresh survivor-only reader must fail: {other:?}"),
    }
    let mut fresh_coord = Coordinator::new(survivor_endpoints, CoordinatorId::new(7).unwrap());
    match fresh_coord.tick().await {
        Err(ControlError::Unavailable | ControlError::Deadline) => {}
        other => panic!("fresh survivor-only coordinator must fail: {other:?}"),
    }
    assert!(matches!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await,
        Err(ControlError::NotLeader)
    ));

    // Restore both stopped members and recover.
    fixture.restart_member(leader_ordinal).await;
    fixture.restart_member(victim).await;
    let _ = fixture.wait_agreed_leader(Duration::from_secs(30)).await;
    let table_after = fixture
        .snapshot_retry(b"/quervant/v1/catalog/", Duration::from_secs(30))
        .await;
    assert_eq!(
        table_before.records, table_after.records,
        "catalog inventory preserved"
    );
    let restored_state = fixture
        .exact_retry(b"/quervant/v1/control/state", Duration::from_secs(30))
        .await;
    let restored_term = fixture
        .exact_retry(b"/quervant/v1/control/term", Duration::from_secs(30))
        .await;
    assert_eq!(
        restored_state, term2_state,
        "durable state preserved across quorum loss"
    );
    assert_eq!(
        restored_term, term2_term,
        "durable term preserved across quorum loss"
    );

    assert_eq!(fixture.native(), native);
    for (i, (id, pid, port)) in identities.iter().copied().enumerate() {
        assert_eq!(fixture.member_id(i), id);
        assert_eq!(fixture.client_port_at(i), port);
        if i == leader_ordinal || i == victim {
            assert_ne!(fixture.member_pid(i), pid);
        } else {
            assert_eq!(fixture.member_pid(i), pid);
        }
    }
    let restored = fixture.snapshot_retry(b"/quervant/v1/", Duration::from_secs(30)).await;
    assert_eq!(durable_records(&restored), durable_records(&term2_image));
    assert!(!restored.records.keys().any(|key| key.starts_with(b"/quervant/v1/control/nodes/")));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        if tokio::time::Instant::now() >= deadline {
            panic!("coordinator did not recover after quorum restoration");
        }
        let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("recovery tick deadline");
        assert!(tokio::time::Instant::now() < deadline);
        match tick {
            Ok(CoordinatorTick::Acquired { term }) if term.get() == 3 => break,
            Ok(CoordinatorTick::Standby) => {
                tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
            }
            Err(
                ControlError::Unavailable
                | ControlError::Deadline
                | ControlError::LeaseUncertain
                | ControlError::LeaseLost
                | ControlError::NotLeader,
            ) => tokio::time::sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await,
            other => panic!("unexpected recovery tick: {other:?}"),
        }
    }
    let term3_image = fixture.root().snapshot(b"/quervant/v1/").await;
    if restored.records.contains_key(LEADER_KEY) {
        assert_expire_then_elect(&restored, &term3_image, 3, 1);
    } else {
        assert_election_delta(&restored, &term3_image, 3, 1, term2_leader.lease);
    }
    assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 3));
    assert_eq!(term3_image, fixture.root().snapshot(b"/quervant/v1/").await);
    assert_eq!(
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 1, 0, 1))
            .await
            .unwrap(),
        ChangeOutcome::Changed
    );
    let recovered_state = fixture
        .root()
        .exact(b"/quervant/v1/control/state")
        .await
        .unwrap();
    assert!(recovered_state.mod_revision > term2_state.mod_revision);
    let recovered = fixture.root().snapshot(b"/quervant/v1/").await;
    assert_raw_delta(&term3_image, &recovered, &[(STATE_KEY.to_vec(),
        qctl_record(2, native, &state_body_term(3, 3, &[profile_body(1, 1, 3, 2, 2, 1),
            profile_body(2, 2, 1, 1, 0, 1)], Some(managed_alpha_body()))), 0)], &[]);

    fixture.finish_after_restarts(2).await;
    }).await;
}
