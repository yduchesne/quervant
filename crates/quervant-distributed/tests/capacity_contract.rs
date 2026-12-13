//! External public-contract coverage for the pure D05-B capacity policy.

use quervant_distributed::capacity::{
    CapacityEntry, CapacityRoster, ChargePhase, DEFAULT_NODE_SHARE, MAX_CAPACITY_ENTRIES,
    MAX_NODE_SHARE, NodeShare, PhysicalCharge, PhysicalRole,
};
use quervant_distributed::catalog::ClusterId;
use quervant_distributed::control::{
    ControlError, FailureDomain, NodeCapacity, NodeId, NodeProfile, PlacementPolicy, RoleMask,
};

fn cluster() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).unwrap()
}

fn native() -> u64 {
    0x0102_0304_0506_0708
}

fn node(id: u64) -> NodeId {
    NodeId::new(id).unwrap()
}

fn profile(id: u64, roles: RoleMask, reader: u8, writer: u8, boot: u8) -> NodeProfile {
    NodeProfile::new(
        node(id),
        FailureDomain::new(u32::try_from(id).unwrap()).unwrap(),
        roles,
        NodeCapacity::new(reader, writer, boot, 4096, 4096).unwrap(),
    )
    .unwrap()
}

fn entry(id: u64) -> CapacityEntry {
    CapacityEntry::new(
        profile(id, RoleMask::BOTH, 4, 2, 2),
        DEFAULT_NODE_SHARE,
        id,
        format!("/var/lib/quervant/node-{id}"),
    )
    .unwrap()
}

#[test]
fn public_roster_contract_and_checked_totals() {
    assert_eq!(
        CapacityRoster::new(cluster(), native(), Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityRoster::new(cluster(), 0, vec![entry(1)]).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityRoster::new(
            cluster(),
            native(),
            vec![
                CapacityEntry::new(
                    profile(1, RoleMask::BOTH, 4, 2, 2),
                    DEFAULT_NODE_SHARE,
                    1,
                    "/var/lib/quervant/a",
                )
                .unwrap(),
                CapacityEntry::new(
                    profile(1, RoleMask::BOTH, 4, 2, 2),
                    DEFAULT_NODE_SHARE,
                    2,
                    "/var/lib/quervant/b",
                )
                .unwrap(),
            ],
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityRoster::new(
            cluster(),
            native(),
            vec![
                CapacityEntry::new(
                    profile(1, RoleMask::BOTH, 4, 2, 2),
                    DEFAULT_NODE_SHARE,
                    1,
                    "/var/lib/quervant/a",
                )
                .unwrap(),
                CapacityEntry::new(
                    profile(2, RoleMask::BOTH, 4, 2, 2),
                    DEFAULT_NODE_SHARE,
                    1,
                    "/var/lib/quervant/a",
                )
                .unwrap(),
            ],
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );
    let too_many = (1..=17)
        .map(|id| {
            CapacityEntry::new(
                profile(id, RoleMask::BOTH, 4, 2, 2),
                DEFAULT_NODE_SHARE,
                id,
                format!("/var/lib/quervant/node-{id}"),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        CapacityRoster::new(cluster(), native(), too_many).unwrap_err(),
        ControlError::LimitExceeded
    );

    let entries = (1..=MAX_CAPACITY_ENTRIES as u64)
        .map(entry)
        .rev()
        .collect::<Vec<_>>();
    let roster = CapacityRoster::new(cluster(), native(), entries).unwrap();
    assert_eq!(roster.entries().len(), MAX_CAPACITY_ENTRIES);
    assert_eq!(roster.entries()[0].profile().node_id(), node(1));
    assert_eq!(roster.totals().readers(), 64);
    assert_eq!(roster.totals().writers(), 32);
    assert_eq!(roster.totals().memory_mib(), 131_072);
    assert_eq!(roster.totals().workspace_mib(), 262_144);
    assert_eq!(roster.entry(node(16)).unwrap().host_id(), 16);
    assert!(roster.entry(node(17)).is_none());
}

#[test]
fn public_share_entry_and_charge_contract() {
    assert_eq!(
        NodeShare::new(17, 2, 2, 32, 8192, 16384, 8, 128, 64).unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        NodeShare::new(4, 2, 2, 32, u64::MAX, 16384, 8, 128, 64).unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(
        NodeShare::new(4, 2, 0, 32, 8192, 16384, 8, 128, 64).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        NodeShare::new(4, 2, 2, 32, 8192, 16384, 8, 128, 63).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(MAX_NODE_SHARE.readers(), 16);
    assert_eq!(MAX_NODE_SHARE.writers(), 8);
    assert_eq!(MAX_NODE_SHARE.get_burst_mib(), 64);

    let writer_only = profile(1, RoleMask::WRITER, 0, 2, 0);
    assert_eq!(
        CapacityEntry::new(writer_only, DEFAULT_NODE_SHARE, 1, "/var/lib/quervant/a").unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityEntry::new(
            profile(1, RoleMask::BOTH, 4, 2, 2),
            DEFAULT_NODE_SHARE,
            1,
            "relative/root",
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );
    let entry = CapacityEntry::new(
        profile(1, RoleMask::BOTH, 2, 1, 1),
        NodeShare::new(4, 2, 2, 32, 8192, 16384, 8, 128, 64).unwrap(),
        42,
        "/var/lib/quervant/private",
    )
    .unwrap();
    assert_eq!(entry.workspace_root(), "/var/lib/quervant/private");
    assert_eq!(entry.host_id(), 42);
    assert_eq!(entry.effective_capacity().reader_slots(), 2);
    assert_eq!(entry.effective_capacity().writer_slots(), 1);
    assert_eq!(entry.effective_capacity().bootstrap_slots(), 1);
    assert_eq!(entry.effective_capacity().memory_mib(), 8192);
    let debug = format!("{entry:?}");
    assert!(!debug.contains("/var/lib/quervant/private"));
    assert!(!debug.contains("42"));

    let policy = PlacementPolicy::new(2, 2, 3, 3, 4).unwrap();
    let reader = PhysicalCharge::new(
        node(1),
        PhysicalRole::Reader,
        policy,
        ChargePhase::Retiring,
        true,
        true,
    )
    .unwrap();
    assert_eq!(reader.node(), node(1));
    assert_eq!(reader.role(), PhysicalRole::Reader);
    assert_eq!(reader.phase(), ChargePhase::Retiring);
    assert!(reader.reader_bootstrapping());
    assert!(reader.materializing());
    assert_eq!(
        PhysicalCharge::new(
            node(1),
            PhysicalRole::Writer,
            policy,
            ChargePhase::Proposed,
            true,
            false,
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );
}
