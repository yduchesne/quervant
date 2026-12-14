//! Real authenticated etcd: D05-D reader-report scenario.

use super::*;

/// The canonical tag-4 entry has no generation/digest suffix.
fn live_report_empty_body(node: (u64, u64, u64, u64, u8), report: (u64, u32, u64, u8)) -> Vec<u8> {
    let (node, inc, lease, seq, roles) = node;
    let (index, shard, rev, phase) = report;
    let mut out = Vec::new();
    out.extend_from_slice(&node.to_be_bytes());
    out.extend_from_slice(&inc.to_be_bytes());
    out.extend_from_slice(&lease.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.push(roles);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.push(1);
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&shard.to_be_bytes());
    out.extend_from_slice(&rev.to_be_bytes());
    out.push(phase);
    out
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn reader_report_real_etcd_tag4_replay_stale_and_lease_loss() {
    parent_watchdog(
        "reader_report_real_etcd_tag4_replay_stale_and_lease_loss",
        180,
        async move {
            const LIVE: &[u8] = b"/quervant/v1/control/nodes/0000000000000001/live";

            let mut fixture = ClusterFixture::start().await;
            let index = bootstrap_d02(&fixture, 1).await;
            bootstrap_control_or_panic(&fixture).await;
            let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
            assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            ));
            coord
                .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
                .await
                .unwrap();
            coord.manage_index(index, policy_one()).await.unwrap();
            let mut node = NodeAgent::new(
                fixture.endpoints(&fixture.pki.nodes[0]),
                NodeId::new(1).unwrap(),
                advert(RoleMask::READER),
            );
            assert!(matches!(
                node.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation.get() == 1
            ));
            for _ in 0..6 {
                coord.tick().await.unwrap();
            }
            let (rev, inc) = reader_assignment(&fixture, 0, 1).await;
            let native = fixture.root().snapshot(b"/quervant/v1/").await.native_id;
            let initial = fixture.root().snapshot(b"/quervant/v1/").await;
            let live = initial
                .records
                .get(LIVE)
                .expect("registered live record")
                .clone();
            let lease = live.lease;
            assert!(lease > 0);

            // Canonical Bootstrapping then tag-4 Empty bytes, exact at the root.
            assert_eq!(
                node.report(
                    ReportRequest::new(index, 0, rev, inc, ReaderReport::Bootstrapping).unwrap()
                )
                .await
                .unwrap(),
                ChangeOutcome::Changed
            );
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                node.report(
                    ReportRequest::new(index, 0, rev, inc, ReaderReport::ReportedEmpty).unwrap()
                )
                .await
                .unwrap(),
                ChangeOutcome::Changed
            );
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            let expected = qctl_record(
                5,
                native,
                &live_report_empty_body(
                    (1, inc.get(), u64::try_from(lease).unwrap(), 2, 1),
                    (index.get(), 0, rev.get(), 4),
                ),
            );
            assert_eq!(
                after.records.get(LIVE).expect("empty live record").value,
                expected
            );
            assert_eq!(
                after.records.get(LIVE).unwrap().mod_revision,
                before.records.get(LIVE).unwrap().mod_revision + 1,
                "one guarded transaction writes one live record"
            );
            assert_eq!(after.records.get(LIVE).unwrap().lease, lease);
            assert_raw_delta(
                &before,
                &after,
                &[(LIVE.to_vec(), expected.clone(), lease)],
                &[],
            );

            // Exact replay performs zero writes and leaves every control byte
            // and mod revision unchanged.
            let before_replay = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                node.report(
                    ReportRequest::new(index, 0, rev, inc, ReaderReport::ReportedEmpty).unwrap()
                )
                .await
                .unwrap(),
                ChangeOutcome::Unchanged
            );
            assert_eq!(
                fixture.root().snapshot(b"/quervant/v1/").await,
                before_replay,
                "unchanged replay writes nothing"
            );

            // Stale assignment revision and incarnation are refused and write
            // nothing.
            let stale_rev = AssignmentRevision::new(rev.get() + 1).unwrap();
            let stale_inc = Incarnation::new(inc.get() + 1).unwrap();
            for request in [
                ReportRequest::new(index, 0, stale_rev, inc, ReaderReport::ReportedEmpty).unwrap(),
                ReportRequest::new(index, 0, rev, stale_inc, ReaderReport::ReportedEmpty).unwrap(),
            ] {
                assert_eq!(
                    node.report(request).await.unwrap_err(),
                    ControlError::StaleAssignment
                );
                assert_eq!(
                    fixture.root().snapshot(b"/quervant/v1/").await,
                    before_replay
                );
            }

            // Revoking the live lease removes the authoritative live record and
            // can never produce or retain a release claim.
            fixture
                .root()
                .try_revoke_lease(lease)
                .await
                .expect("lease revoke");
            assert!(
                fixture
                    .root()
                    .try_exact(LIVE)
                    .await
                    .expect("live read")
                    .is_none()
            );
            assert_eq!(
                node.report(
                    ReportRequest::new(index, 0, rev, inc, ReaderReport::Released).unwrap()
                )
                .await
                .unwrap_err(),
                ControlError::LeaseLost
            );
            assert!(
                fixture
                    .root()
                    .try_exact(LIVE)
                    .await
                    .expect("live reread")
                    .is_none(),
                "lease loss is not a release claim"
            );

            // A checksum-valid tag-4 image that appends a legacy 40-byte suffix
            // is malformed and fails the real control reader closed.
            let malformed = qctl_record(
                5,
                native,
                &live_report_body(
                    (1, inc.get(), u64::try_from(lease).unwrap(), 2, 1),
                    (index.get(), 0, rev.get(), 4, 0, [0u8; 32]),
                ),
            );
            fixture
                .root()
                .try_put(LIVE, &malformed)
                .await
                .expect("malformed live write");
            assert_eq!(
                fixture
                    .root()
                    .try_exact(LIVE)
                    .await
                    .expect("malformed live read")
                    .expect("written malformed live")
                    .value,
                malformed
            );
            assert_eq!(
                ControlReader::new(fixture.endpoints(&fixture.pki.observer))
                    .view()
                    .await
                    .unwrap_err(),
                ControlError::CorruptMetadata,
                "a malformed tag-4 live image fails closed"
            );

            fixture.finish().await;
        },
    )
    .await;
}
