//! Real authenticated etcd: pure D05-B capacity policy over a D03 view.

use super::*;

use quervant_distributed::capacity::{
    CapacityDecision, CapacityDenial, CapacityEntry, CapacityRoster, ChargePhase, NodeShare,
    PhysicalCharge, PhysicalRole,
};

fn reader(node: u64) -> PhysicalCharge {
    PhysicalCharge::new(
        NodeId::new(node).unwrap(),
        PhysicalRole::Reader,
        policy(),
        ChargePhase::Active,
        false,
        false,
    )
    .unwrap()
}

fn writer(node: u64) -> PhysicalCharge {
    PhysicalCharge::new(
        NodeId::new(node).unwrap(),
        PhysicalRole::Writer,
        policy(),
        ChargePhase::Active,
        false,
        false,
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn capacity_policy_binds_real_view_without_writes() {
    parent_watchdog(
        "capacity_policy_binds_real_view_without_writes",
        180,
        async move {
            let mut fixture = ClusterFixture::start().await;
            bootstrap_d02(&fixture, 1).await;
            bootstrap_control_or_panic(&fixture).await;

            let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
            assert!(matches!(
                coord.tick().await.unwrap(),
                CoordinatorTick::Acquired { .. }
            ));
            let a = profile(1, 1, RoleMask::BOTH, 16, 8, 2);
            let b = profile(2, 2, RoleMask::BOTH, 16, 8, 2);
            assert_eq!(
                coord.configure_node(a).await.unwrap(),
                ChangeOutcome::Changed
            );
            assert_eq!(
                coord.configure_node(b).await.unwrap(),
                ChangeOutcome::Changed
            );
            let mut node_a = node_agent(&fixture, 0, RoleMask::BOTH);
            let mut node_b = node_agent(&fixture, 1, RoleMask::BOTH);
            assert!(matches!(
                node_a.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation.get() == 1
            ));
            assert!(matches!(
                node_b.tick().await.unwrap(),
                NodeTick::Registered { incarnation } if incarnation.get() == 1
            ));

            let view = view(&fixture, &fixture.pki.observer).await;
            assert_eq!(view.nodes().len(), 2);
            assert_eq!(view.state_revision(), 2);

            let share = NodeShare::new(4, 2, 2, 32, 8192, 8192, 8, 128, 64).unwrap();
            let entries = vec![
                CapacityEntry::new(a, share, 1, "/var/lib/quervant/node-1").unwrap(),
                CapacityEntry::new(b, share, 2, "/var/lib/quervant/node-2").unwrap(),
            ];
            let catalog = view.catalog_view();
            let roster =
                CapacityRoster::new(catalog.cluster_id(), catalog.native_id(), entries.clone())
                    .unwrap();
            let candidate = reader(1);
            let exact_charges = vec![reader(1), reader(1), reader(1), writer(1)];
            let exhausted_charges = vec![reader(1), reader(1), reader(1), reader(1), writer(1)];

            // Policy calls are pure: take the independent raw etcd oracle after all
            // setup writes and compare it after successful and rejected policies.
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            let prepared = roster.prepare(&view, exact_charges).unwrap();
            assert_eq!(
                prepared.placement_eligibility(&candidate).unwrap(),
                CapacityDecision::Eligible,
                "the candidate fills workspace exactly"
            );
            let exhausted = roster.prepare(&view, exhausted_charges).unwrap();
            assert_eq!(
                exhausted.placement_eligibility(&candidate).unwrap(),
                CapacityDecision::Denied(CapacityDenial::ReaderSlots),
                "the next reader exceeds the node share"
            );
            assert!(
                exhausted
                    .open_eligibility(&candidate)
                    .unwrap()
                    .denial()
                    .is_some()
            );

            let wrong_native = CapacityRoster::new(
                catalog.cluster_id(),
                catalog.native_id() + 1,
                entries.clone(),
            )
            .unwrap();
            assert_eq!(
                wrong_native.prepare(&view, Vec::new()).unwrap_err(),
                ControlError::WrongCluster
            );
            let missing = CapacityRoster::new(
                catalog.cluster_id(),
                catalog.native_id(),
                vec![entries[0].clone()],
            )
            .unwrap();
            assert_eq!(
                missing.prepare(&view, Vec::new()).unwrap_err(),
                ControlError::InvalidInput
            );

            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(
                before, after,
                "capacity preparation and evaluation write no etcd state"
            );
            assert_eq!(after.native_id, fixture.native());
            assert_eq!(view.state_revision(), 2);
            assert!(
                after
                    .records
                    .contains_key(b"/quervant/v1/control/state".as_slice())
            );
        },
    )
    .await;
}
