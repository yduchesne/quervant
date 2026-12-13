//! Deterministic D05-B capacity-policy witnesses.

use std::cell::Cell;
use std::rc::Rc;

use crate::catalog::{
    CatalogVersion, ClusterId, IndexId, LogicalShardId, RoutingTopology, SchemaVersion,
};
use crate::control::{
    Advertisement, ControlView, CoordinatorId, FailureDomain, Incarnation, LeaderObservation,
    LeadershipTerm, ManagedIndexView, NodeCapacity, NodeMode, NodeProfile, NodeStatus, NodeView,
};

use super::*;

const NATIVE: u64 = 0x0102_0304_0506_0708;

fn cid() -> ClusterId {
    ClusterId::from_bytes([0x21; 16]).unwrap()
}

fn other_cid() -> ClusterId {
    ClusterId::from_bytes([0x22; 16]).unwrap()
}

fn nid(id: u64) -> NodeId {
    NodeId::new(id).unwrap()
}

fn inc(value: u64) -> Incarnation {
    Incarnation::new(value).unwrap()
}

fn policy() -> PlacementPolicy {
    PlacementPolicy::new(2, 2, 3, 3, 4).unwrap()
}

fn policy_min() -> PlacementPolicy {
    PlacementPolicy::new(1, 1, 1, 1, 1).unwrap()
}

fn profile_with(
    id: u64,
    roles: RoleMask,
    readers: u8,
    writers: u8,
    boot: u8,
    memory_units: u16,
    disk_units: u16,
) -> NodeProfile {
    NodeProfile::new(
        nid(id),
        FailureDomain::new(u32::try_from(id).unwrap()).unwrap(),
        roles,
        NodeCapacity::new(readers, writers, boot, memory_units, disk_units).unwrap(),
    )
    .unwrap()
}

fn dual(id: u64) -> NodeProfile {
    profile_with(id, RoleMask::BOTH, 4, 2, 2, 4096, 4096)
}

fn default_share() -> NodeShare {
    NodeShare::default()
}

fn share_limits(readers: u64, writers: u64, memory_mib: u64, workspace_mib: u64) -> NodeShare {
    NodeShare::new(
        readers,
        writers,
        2,
        32,
        memory_mib,
        workspace_mib,
        8,
        128,
        64,
    )
    .unwrap()
}

fn catalog_view() -> crate::catalog::CatalogView {
    crate::catalog::CatalogView::new(cid(), NATIVE, 1, CatalogVersion::new(0)).unwrap()
}

fn control_view(nodes: Vec<NodeView>) -> ControlView {
    ControlView {
        catalog_view: catalog_view(),
        term: 1,
        leader: None,
        state_revision: 1,
        last_writing_term: 1,
        nodes,
        managed: Vec::new(),
    }
}

fn live_node(profile: NodeProfile) -> NodeView {
    let incarnation = inc(1);
    NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: Some(incarnation),
        live_incarnation: Some(incarnation),
        advertisement: Some(Advertisement::new(profile.roles(), 1, 0).unwrap()),
        status: NodeStatus::Active,
    }
}

fn disconnected_node(profile: NodeProfile) -> NodeView {
    NodeView {
        profile,
        mode: NodeMode::Enabled,
        last_incarnation: None,
        live_incarnation: None,
        advertisement: None,
        status: NodeStatus::NotObserved,
    }
}

fn entry(profile: NodeProfile, share: NodeShare) -> CapacityEntry {
    let node = profile.node_id().get();
    CapacityEntry::new(
        profile,
        share,
        node,
        format!("/var/lib/quervant/node-{node}"),
    )
    .unwrap()
}

fn entry_at(profile: NodeProfile, share: NodeShare, host: u64, root: &str) -> CapacityEntry {
    CapacityEntry::new(profile, share, host, root).unwrap()
}

fn roster(entries: Vec<CapacityEntry>) -> CapacityRoster {
    CapacityRoster::new(cid(), NATIVE, entries).unwrap()
}

fn roster_view(profile: NodeProfile, share: NodeShare) -> (CapacityRoster, ControlView) {
    let roster = roster(vec![entry(profile, share)]);
    let view = control_view(vec![live_node(profile)]);
    (roster, view)
}

fn reader(node: u64, phase: ChargePhase, boot: bool, materializing: bool) -> PhysicalCharge {
    PhysicalCharge::new(
        nid(node),
        PhysicalRole::Reader,
        policy(),
        phase,
        boot,
        materializing,
    )
    .unwrap()
}

fn writer(node: u64, phase: ChargePhase, materializing: bool) -> PhysicalCharge {
    PhysicalCharge::new(
        nid(node),
        PhysicalRole::Writer,
        policy(),
        phase,
        false,
        materializing,
    )
    .unwrap()
}

fn candidate_reader(node: u64) -> PhysicalCharge {
    reader(node, ChargePhase::Proposed, false, false)
}

fn candidate_writer(node: u64) -> PhysicalCharge {
    writer(node, ChargePhase::Proposed, false)
}

fn empty() -> Vec<PhysicalCharge> {
    Vec::new()
}

fn eligible(prepared: &PreparedCapacity<'_>, candidate: &PhysicalCharge) -> bool {
    prepared
        .placement_eligibility(candidate)
        .unwrap()
        .is_eligible()
}

#[test]
fn b01_roster_and_view_identity_validation() {
    assert_eq!(
        CapacityRoster::new(cid(), NATIVE, Vec::new()).unwrap_err(),
        ControlError::InvalidInput
    );

    let p1 = dual(1);
    let p2 = dual(2);
    let duplicate_node_error = CapacityRoster::new(
        cid(),
        NATIVE,
        vec![
            entry_at(p1, default_share(), 1, "/var/lib/quervant/a"),
            entry_at(p1, default_share(), 2, "/var/lib/quervant/b"),
        ],
    )
    .unwrap_err();
    assert_eq!(duplicate_node_error, ControlError::InvalidInput);

    let duplicate_root_error = CapacityRoster::new(
        cid(),
        NATIVE,
        vec![
            entry_at(p1, default_share(), 7, "/var/lib/quervant/shared"),
            entry_at(p2, default_share(), 7, "/var/lib/quervant/shared"),
        ],
    )
    .unwrap_err();
    assert_eq!(duplicate_root_error, ControlError::InvalidInput);

    let seventeen = (1..=17)
        .map(|id| entry(dual(id), default_share()))
        .collect::<Vec<_>>();
    assert_eq!(
        CapacityRoster::new(cid(), NATIVE, seventeen).unwrap_err(),
        ControlError::LimitExceeded
    );

    let roster_one = roster(vec![entry(p1, default_share())]);
    let view_one = control_view(vec![live_node(p1)]);
    assert!(roster_one.prepare(&view_one, empty()).is_ok());
    let view_two = control_view(vec![live_node(p1), live_node(p2)]);
    assert_eq!(
        roster_one.prepare(&view_two, empty()).unwrap_err(),
        ControlError::InvalidInput
    );

    let roster_two = roster(vec![entry(p1, default_share()), entry(p2, default_share())]);
    assert!(roster_two.prepare(&view_two, empty()).is_ok());
    let diagnostic = format!("{roster_two:?} {:?}", roster_two.entries()[0]);
    assert!(diagnostic.contains("CapacityRoster"));
    assert!(diagnostic.contains("CapacityEntry"));
    assert!(!diagnostic.contains("/var/lib/quervant"));
    assert!(!diagnostic.contains(&NATIVE.to_string()));
    assert_eq!(
        roster_two.prepare(&view_one, empty()).unwrap_err(),
        ControlError::InvalidInput
    );

    let profile_mismatch = profile_with(1, RoleMask::BOTH, 4, 2, 2, 4095, 4096);
    let view_mismatch = control_view(vec![live_node(profile_mismatch)]);
    assert_eq!(
        roster_one.prepare(&view_mismatch, empty()).unwrap_err(),
        ControlError::InvalidInput
    );

    let wrong_logical =
        CapacityRoster::new(other_cid(), NATIVE, vec![entry(p1, default_share())]).unwrap();
    assert_eq!(
        wrong_logical.prepare(&view_one, empty()).unwrap_err(),
        ControlError::WrongCluster
    );
    let wrong_native =
        CapacityRoster::new(cid(), NATIVE + 1, vec![entry(p1, default_share())]).unwrap();
    assert_eq!(
        wrong_native.prepare(&view_one, empty()).unwrap_err(),
        ControlError::WrongCluster
    );

    for root in [
        "",
        "relative/root",
        "/var/../lib/quervant",
        "/var/lib/quervant/with\0nul",
    ] {
        assert_eq!(
            CapacityEntry::new(p1, default_share(), 1, root).unwrap_err(),
            ControlError::InvalidInput,
            "malformed root {root:?}"
        );
    }
    let too_long = format!("/{}", "a".repeat(MAX_WORKSPACE_ROOT_BYTES));
    assert_eq!(
        CapacityEntry::new(p1, default_share(), 1, too_long).unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityEntry::new(p1, default_share(), 0, "/var/lib/quervant/a").unwrap_err(),
        ControlError::InvalidInput
    );

    let writer_only = profile_with(9, RoleMask::WRITER, 0, 2, 0, 4096, 4096);
    assert_eq!(
        CapacityEntry::new(writer_only, default_share(), 9, "/var/lib/quervant/w").unwrap_err(),
        ControlError::InvalidInput
    );
    let reader_only = profile_with(10, RoleMask::READER, 4, 0, 2, 4096, 4096);
    assert_eq!(
        CapacityEntry::new(reader_only, default_share(), 10, "/var/lib/quervant/r").unwrap_err(),
        ControlError::InvalidInput
    );
    assert_eq!(
        CapacityEntry::new(
            p1,
            NodeShare::new(0, 0, 2, 32, 8192, 16384, 8, 128, 64).unwrap(),
            1,
            "/var/lib/quervant/a"
        )
        .unwrap_err(),
        ControlError::InvalidInput
    );

    let sixteen = (1..=16)
        .map(|id| entry(dual(id), default_share()))
        .collect::<Vec<_>>();
    let roster_sixteen = roster(sixteen);
    let view_sixteen = control_view((1..=16).map(|id| live_node(dual(id))).collect());
    assert!(roster_sixteen.prepare(&view_sixteen, empty()).is_ok());
}

#[test]
fn b02_native_totals_and_share_ceilings() {
    let default_entries = (1..=16)
        .map(|id| entry(dual(id), default_share()))
        .collect::<Vec<_>>();
    let defaults = roster(default_entries);
    let totals = defaults.totals();
    assert_eq!(totals.readers(), 64);
    assert_eq!(totals.writers(), 32);
    assert_eq!(totals.materializations(), 32);
    assert_eq!(totals.queue_items(), 512);
    assert_eq!(totals.memory_mib(), 131_072);
    assert_eq!(totals.workspace_mib(), 262_144);
    assert_eq!(totals.in_flight_calls(), 128);
    assert_eq!(totals.get_rate_mib_s(), 2048);
    assert_eq!(totals.get_burst_mib(), 1024);

    let maximum_entries = (1..=16)
        .map(|id| entry(dual(id), NodeShare::maximum()))
        .collect::<Vec<_>>();
    let maximums = roster(maximum_entries);
    let totals = maximums.totals();
    assert_eq!(totals.readers(), 256);
    assert_eq!(totals.writers(), 128);
    assert_eq!(totals.materializations(), 32);
    assert_eq!(totals.queue_items(), 512);
    assert_eq!(totals.memory_mib(), 524_288);
    assert_eq!(totals.workspace_mib(), 786_432);
    assert_eq!(totals.in_flight_calls(), 128);
    assert_eq!(totals.get_rate_mib_s(), 2048);
    assert_eq!(totals.get_burst_mib(), 1024);

    let base = NodeShare::maximum();
    let variants = [
        (
            base.readers() + 1,
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers() + 1,
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations() + 1,
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items() + 1,
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib() + 1,
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib() + 1,
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls() + 1,
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s() + 1,
            base.get_burst_mib(),
        ),
        (
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib() + 1,
        ),
    ];
    for variant in variants {
        assert_eq!(
            NodeShare::new(
                variant.0, variant.1, variant.2, variant.3, variant.4, variant.5, variant.6,
                variant.7, variant.8,
            )
            .unwrap_err(),
            ControlError::LimitExceeded
        );
    }
    for dimension in 0..9 {
        let mut values = [
            base.readers(),
            base.writers(),
            base.materializations(),
            base.queue_items(),
            base.memory_mib(),
            base.workspace_mib(),
            base.in_flight_calls(),
            base.get_rate_mib_s(),
            base.get_burst_mib(),
        ];
        values[dimension] = u64::MAX;
        assert_eq!(
            NodeShare::new(
                values[0], values[1], values[2], values[3], values[4], values[5], values[6],
                values[7], values[8],
            )
            .unwrap_err(),
            ControlError::LimitExceeded,
            "u64::MAX in dimension {dimension}"
        );
    }
    for (materializations, queue, memory, workspace, calls, rate, burst) in [
        (0, 32, 8192, 16384, 8, 128, 64),
        (2, 0, 8192, 16384, 8, 128, 64),
        (2, 32, 0, 16384, 8, 128, 64),
        (2, 32, 8192, 0, 8, 128, 64),
        (2, 32, 8192, 16384, 0, 128, 64),
        (2, 32, 8192, 16384, 8, 0, 64),
        (2, 32, 8192, 16384, 8, 128, 63),
    ] {
        assert_eq!(
            NodeShare::new(
                4,
                2,
                materializations,
                queue,
                memory,
                workspace,
                calls,
                rate,
                burst
            )
            .unwrap_err(),
            ControlError::InvalidInput
        );
    }

    assert_eq!(
        checked_add(u64::MAX, 1).unwrap_err(),
        ControlError::LimitExceeded
    );
    assert_eq!(checked_add(u64::MAX - 1, 1).unwrap(), u64::MAX);
}

#[test]
fn b03_literal_reader_writer_costs_and_slots() {
    let p = dual(1);
    let share = share_limits(4, 2, 8192, 16384);
    let (roster_value, view) = roster_view(p, share);

    let prepared = roster_value
        .prepare(&view, vec![reader(1, ChargePhase::Active, false, false)])
        .unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.reader_slots(), 1);
    assert_eq!(usage.memory_mib(), 1024);
    assert_eq!(usage.workspace_mib(), 1536);

    let prepared = roster_value
        .prepare(&view, vec![writer(1, ChargePhase::Active, false)])
        .unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.writer_slots(), 1);
    assert_eq!(usage.memory_mib(), 1536);
    assert_eq!(usage.workspace_mib(), 2048);

    let mut charges = Vec::new();
    for _ in 0..4 {
        charges.push(reader(1, ChargePhase::Active, false, false));
    }
    for _ in 0..2 {
        charges.push(writer(1, ChargePhase::Retiring, false));
    }
    let prepared = roster_value.prepare(&view, charges).unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.reader_slots() + usage.writer_slots(), 6);
    assert_eq!(usage.memory_mib(), 7168);
    assert_eq!(usage.workspace_mib(), 10240);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_writer(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::WriterSlots)
    );

    let minimum = |role| {
        PhysicalCharge::new(
            nid(1),
            role,
            policy_min(),
            ChargePhase::Active,
            false,
            false,
        )
        .unwrap()
    };
    let prepared = roster_value
        .prepare(
            &view,
            vec![minimum(PhysicalRole::Reader), minimum(PhysicalRole::Writer)],
        )
        .unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.memory_mib(), 1024 + 1536);
    assert_eq!(usage.workspace_mib(), 1536 + 2048);
}

#[test]
fn b04_each_dimension_exact_limit_and_one_over() {
    let p = profile_with(1, RoleMask::BOTH, 2, 2, 2, 4096, 4096);
    let share = share_limits(2, 2, 8192, 16384);
    let (roster_value, view) = roster_view(p, share);
    let two_readers = vec![
        reader(1, ChargePhase::Active, false, false),
        reader(1, ChargePhase::Retiring, false, false),
    ];
    let prepared = roster_value.prepare(&view, two_readers.clone()).unwrap();
    assert_eq!(prepared.usage(nid(1)).unwrap().reader_slots(), 2);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    assert!(eligible(&prepared, &candidate_writer(1)));
    assert_eq!(
        roster_value
            .prepare(&view, vec![two_readers[0], two_readers[1], two_readers[0]])
            .unwrap_err(),
        ControlError::LimitExceeded,
        "an oversubscribed supplied list yields no prepared admission"
    );

    let two_writers = vec![
        writer(1, ChargePhase::Active, false),
        writer(1, ChargePhase::Proposed, false),
    ];
    let prepared = roster_value.prepare(&view, two_writers).unwrap();
    assert_eq!(prepared.usage(nid(1)).unwrap().writer_slots(), 2);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_writer(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::WriterSlots)
    );
    assert!(eligible(&prepared, &candidate_reader(1)));

    let p = profile_with(1, RoleMask::BOTH, 4, 2, 2, 4096, 4096);
    let share = share_limits(4, 2, 2560, 16384);
    let (roster_value, view) = roster_view(p, share);
    let prepared = roster_value
        .prepare(
            &view,
            vec![
                reader(1, ChargePhase::Active, false, false),
                writer(1, ChargePhase::Active, false),
            ],
        )
        .unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.memory_mib(), 2560);
    assert!(usage.reader_slots() < 4 && usage.writer_slots() < 2);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::Memory)
    );

    let p = profile_with(1, RoleMask::BOTH, 4, 2, 2, 4096, 4096);
    let share = share_limits(4, 2, 8192, 3584);
    let (roster_value, view) = roster_view(p, share);
    let prepared = roster_value
        .prepare(
            &view,
            vec![
                reader(1, ChargePhase::Active, false, false),
                writer(1, ChargePhase::Active, false),
            ],
        )
        .unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.workspace_mib(), 3584);
    assert!(usage.memory_mib() < 8192 && usage.reader_slots() < 4);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::Workspace)
    );

    let profile_below_share = profile_with(1, RoleMask::BOTH, 1, 2, 1, 4096, 4096);
    let share = share_limits(4, 2, 8192, 16384);
    let (roster_value, view) = roster_view(profile_below_share, share);
    assert_eq!(
        roster_value
            .effective_capacity(nid(1))
            .unwrap()
            .reader_slots(),
        1
    );
    let prepared = roster_value
        .prepare(&view, vec![reader(1, ChargePhase::Active, false, false)])
        .unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    assert!(eligible(&prepared, &candidate_writer(1)));

    let share_below_profile = profile_with(1, RoleMask::BOTH, 4, 2, 2, 4096, 4096);
    let share = share_limits(1, 2, 8192, 16384);
    let (roster_value, view) = roster_view(share_below_profile, share);
    assert_eq!(
        roster_value
            .effective_capacity(nid(1))
            .unwrap()
            .reader_slots(),
        1
    );
    let prepared = roster_value
        .prepare(&view, vec![reader(1, ChargePhase::Active, false, false)])
        .unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    assert!(eligible(&prepared, &candidate_writer(1)));
}

#[test]
fn b05_writer_only_and_open_gates() {
    let writer_only = profile_with(1, RoleMask::WRITER, 0, 2, 0, 4096, 4096);
    let share = NodeShare::new(0, 2, 2, 32, 8192, 16384, 8, 128, 64).unwrap();
    let (roster_value, view) = roster_view(writer_only, share);
    let prepared = roster_value.prepare(&view, empty()).unwrap();
    assert!(eligible(&prepared, &candidate_writer(1)));
    assert_eq!(
        prepared.open_eligibility(&candidate_writer(1)).unwrap(),
        CapacityDecision::Eligible
    );
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::RoleNotConfigured)
    );
    assert_eq!(
        prepared.open_eligibility(&candidate_reader(1)).unwrap(),
        CapacityDecision::Denied(CapacityDenial::RoleNotConfigured)
    );

    let p = profile_with(1, RoleMask::BOTH, 4, 2, 1, 4096, 4096);
    let share = share_limits(4, 2, 8192, 16384);
    let (roster_value, view) = roster_view(p, share);
    let prepared = roster_value
        .prepare(&view, vec![reader(1, ChargePhase::Active, true, false)])
        .unwrap();
    assert!(eligible(&prepared, &candidate_reader(1)));
    assert_eq!(
        prepared.open_eligibility(&candidate_reader(1)).unwrap(),
        CapacityDecision::Denied(CapacityDenial::Bootstrap)
    );
    assert_eq!(
        prepared.open_eligibility(&candidate_writer(1)).unwrap(),
        CapacityDecision::Eligible
    );

    let prepared = roster_value
        .prepare(
            &view,
            vec![
                reader(1, ChargePhase::Active, false, true),
                reader(1, ChargePhase::Retiring, false, true),
            ],
        )
        .unwrap();
    assert!(eligible(&prepared, &candidate_reader(1)));
    assert!(eligible(&prepared, &candidate_writer(1)));
    assert_eq!(
        prepared.open_eligibility(&candidate_reader(1)).unwrap(),
        CapacityDecision::Denied(CapacityDenial::Materialization)
    );
    assert_eq!(
        prepared.open_eligibility(&candidate_writer(1)).unwrap(),
        CapacityDecision::Denied(CapacityDenial::Materialization)
    );
    assert_eq!(crate::control::types::MAX_PENDING_BOOTSTRAP, 4);
}

#[test]
fn b06_retiring_proposed_and_absent_share_never_donate() {
    let p1 = dual(1);
    let p2 = dual(2);
    let share = share_limits(3, 2, 8192, 16384);
    let roster_value = roster(vec![entry(p1, share), entry(p2, share)]);
    let view = control_view(vec![live_node(p1), disconnected_node(p2)]);
    let retained = vec![
        reader(1, ChargePhase::Active, false, false),
        reader(1, ChargePhase::Retiring, false, false),
        reader(1, ChargePhase::Proposed, false, false),
    ];
    let prepared = roster_value.prepare(&view, retained.clone()).unwrap();
    let usage = prepared.usage(nid(1)).unwrap();
    assert_eq!(usage.reader_slots(), 3);
    assert_eq!(usage.memory_mib(), 3072);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots),
        "a fourth candidate exceeds node A's own share"
    );
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(2))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::NodeNotLive),
        "empty disconnected node B shares nothing with node A"
    );

    let released = roster_value.prepare(&view, retained[..2].to_vec()).unwrap();
    assert_eq!(
        released
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Eligible,
        "releasing one A charge admits the candidate without B's share"
    );
}

fn managed_row() -> ManagedIndexView {
    let shard: LogicalShardId = RoutingTopology::new(1)
        .unwrap()
        .shard(cid(), IndexId::new(1).unwrap(), 0)
        .unwrap();
    ManagedIndexView {
        index_id: IndexId::new(1).unwrap(),
        schema_version: SchemaVersion::new(1).unwrap(),
        schema_sha: [7; 32],
        routing: RoutingTopology::new(1).unwrap(),
        policy: policy(),
        catalog_current: true,
        shards: vec![crate::control::ShardPlacementView {
            shard,
            writer: None,
            readers: Vec::new(),
            diagnostics: Vec::new(),
        }],
    }
}

#[test]
fn b07_dynamic_view_changes_never_release_static_charges() {
    let p1 = dual(1);
    let p2 = dual(2);
    let roster_value = roster(vec![entry(p1, default_share()), entry(p2, default_share())]);
    let base_view = control_view(vec![live_node(p1), live_node(p2)]);
    let charges = vec![
        reader(1, ChargePhase::Active, false, false),
        writer(1, ChargePhase::Retiring, false),
    ];
    let prepared = roster_value.prepare(&base_view, charges.clone()).unwrap();
    let base_usage = prepared.usage_records().to_vec();
    let base_totals = roster_value.totals();

    let mut disconnected = base_view.clone();
    disconnected.nodes[0] = disconnected_node(p1);
    let prepared = roster_value
        .prepare(&disconnected, charges.clone())
        .unwrap();
    assert_eq!(prepared.usage_records(), base_usage.as_slice());
    assert_eq!(roster_value.totals(), base_totals);
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::NodeNotLive)
    );
    assert!(eligible(&prepared, &candidate_reader(2)));

    let mut changed_observation = base_view.clone();
    changed_observation.nodes[0].last_incarnation = Some(inc(3));
    changed_observation.nodes[0].live_incarnation = Some(inc(4));
    let prepared = roster_value
        .prepare(&changed_observation, charges.clone())
        .unwrap();
    assert_eq!(prepared.usage_records(), base_usage.as_slice());
    assert_eq!(roster_value.totals(), base_totals);

    let mut changed_leader = base_view.clone();
    changed_leader.term = 9;
    changed_leader.state_revision = 17;
    changed_leader.last_writing_term = 9;
    changed_leader.leader = Some(LeaderObservation {
        term: LeadershipTerm::new(9).unwrap(),
        coordinator_id: CoordinatorId::new(7).unwrap(),
    });
    let prepared = roster_value
        .prepare(&changed_leader, charges.clone())
        .unwrap();
    assert_eq!(prepared.usage_records(), base_usage.as_slice());
    assert_eq!(roster_value.totals(), base_totals);

    let mut with_desired = base_view.clone();
    with_desired.managed = vec![managed_row()];
    let prepared = roster_value
        .prepare(&with_desired, charges.clone())
        .unwrap();
    assert_eq!(prepared.usage_records(), base_usage.as_slice());
    let prepared = roster_value.prepare(&base_view, charges).unwrap();
    assert_eq!(
        prepared.usage_records(),
        base_usage.as_slice(),
        "removing a desired row does not free a supplied charge"
    );
    assert_eq!(roster_value.totals(), base_totals);
}

#[test]
fn b08_dynamic_and_reference_negatives_reach_the_intended_rule() {
    let p1 = dual(1);
    let p2 = dual(2);
    let roster_value = roster(vec![entry(p1, default_share()), entry(p2, default_share())]);
    let base_view = control_view(vec![live_node(p1), live_node(p2)]);
    let prepared = roster_value.prepare(&base_view, empty()).unwrap();
    assert!(eligible(&prepared, &candidate_reader(2)));
    assert_eq!(
        roster_value
            .prepare(
                &base_view,
                vec![reader(99, ChargePhase::Active, false, false)],
            )
            .unwrap_err(),
        ControlError::NotFound
    );
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(99))
            .unwrap_err(),
        ControlError::NotFound
    );

    let writer_only = profile_with(3, RoleMask::WRITER, 0, 2, 0, 4096, 4096);
    let (writer_roster, writer_view) = roster_view(
        writer_only,
        NodeShare::new(0, 2, 2, 32, 8192, 16384, 8, 128, 64).unwrap(),
    );
    let writer_prepared = writer_roster.prepare(&writer_view, empty()).unwrap();
    assert_eq!(
        writer_prepared
            .placement_eligibility(&candidate_reader(3))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::RoleNotConfigured)
    );
    assert!(eligible(&writer_prepared, &candidate_writer(3)));

    let mut wrong_advert = base_view.clone();
    wrong_advert.nodes[0].advertisement = Some(Advertisement::new(RoleMask::WRITER, 1, 0).unwrap());
    let prepared = roster_value.prepare(&wrong_advert, empty()).unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::RoleNotAdvertised)
    );
    assert!(eligible(&prepared, &candidate_writer(1)));

    let mut wrong_format = base_view.clone();
    wrong_format.nodes[0].advertisement = Some(Advertisement::new(RoleMask::BOTH, 2, 0).unwrap());
    let prepared = roster_value.prepare(&wrong_format, empty()).unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::FormatMismatch)
    );

    let mut old_incarnation = base_view.clone();
    old_incarnation.nodes[0].last_incarnation = Some(inc(1));
    old_incarnation.nodes[0].live_incarnation = Some(inc(2));
    let prepared = roster_value.prepare(&old_incarnation, empty()).unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::IncarnationChanged)
    );

    let mut draining = base_view.clone();
    draining.nodes[0].mode = NodeMode::Draining;
    draining.nodes[0].status = NodeStatus::Draining;
    let prepared = roster_value.prepare(&draining, empty()).unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::NodeDraining)
    );

    let mut disconnected = base_view.clone();
    disconnected.nodes[0] = disconnected_node(p1);
    let prepared = roster_value.prepare(&disconnected, empty()).unwrap();
    assert_eq!(
        prepared
            .placement_eligibility(&candidate_reader(1))
            .unwrap(),
        CapacityDecision::Denied(CapacityDenial::NodeNotLive)
    );
    assert!(
        eligible(&prepared, &candidate_reader(2)),
        "the eligible peer keeps the negative isolated"
    );

    let repaired = roster_value.prepare(&base_view, empty()).unwrap();
    assert!(eligible(&repaired, &candidate_reader(1)));
}

#[test]
fn b09_reader_handle_equality_and_same_node_replacement() {
    let p = profile_with(1, RoleMask::BOTH, 1, 1, 1, 4096, 4096);
    let share = share_limits(1, 1, 8192, 16384);
    let (roster_value, view) = roster_view(p, share);
    let empty_handle = reader(1, ChargePhase::Active, false, false);
    let committed_handle = reader(1, ChargePhase::Active, false, false);
    let empty_prepared = roster_value.prepare(&view, vec![empty_handle]).unwrap();
    let committed_prepared = roster_value.prepare(&view, vec![committed_handle]).unwrap();
    assert_eq!(
        empty_prepared.usage_records(),
        committed_prepared.usage_records(),
        "Empty and committed handles with identical policy have equal charges"
    );

    let old = reader(1, ChargePhase::Active, false, false);
    let replacement = candidate_reader(1);
    let prepared = roster_value.prepare(&view, vec![old]).unwrap();
    assert_eq!(
        prepared.placement_eligibility(&replacement).unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    let retiring = reader(1, ChargePhase::Retiring, false, false);
    let prepared = roster_value.prepare(&view, vec![retiring]).unwrap();
    assert_eq!(
        prepared.placement_eligibility(&replacement).unwrap(),
        CapacityDecision::Denied(CapacityDenial::ReaderSlots),
        "a phase name never silently releases the old handle"
    );
    let prepared = roster_value.prepare(&view, empty()).unwrap();
    assert_eq!(
        prepared.placement_eligibility(&replacement).unwrap(),
        CapacityDecision::Eligible,
        "only explicit absence of the old charge frees the slot"
    );
}

#[test]
fn b10_order_independence_repeatability_and_no_input_mutation() {
    let p1 = dual(1);
    let p2 = dual(2);
    let p3 = dual(3);
    let share = share_limits(2, 2, 8192, 16384);
    let forward = roster(vec![entry(p1, share), entry(p2, share), entry(p3, share)]);
    let reverse = roster(vec![entry(p3, share), entry(p2, share), entry(p1, share)]);
    assert_eq!(
        forward
            .entries()
            .iter()
            .map(|entry| entry.profile().node_id())
            .collect::<Vec<_>>(),
        vec![nid(1), nid(2), nid(3)]
    );
    assert_eq!(forward.totals(), reverse.totals());
    assert_eq!(
        forward
            .entries()
            .iter()
            .map(|entry| entry.profile().node_id())
            .collect::<Vec<_>>(),
        reverse
            .entries()
            .iter()
            .map(|entry| entry.profile().node_id())
            .collect::<Vec<_>>()
    );

    let mut charges = vec![
        reader(2, ChargePhase::Active, false, false),
        reader(2, ChargePhase::Retiring, false, false),
        reader(1, ChargePhase::Active, false, false),
        writer(3, ChargePhase::Active, false),
    ];
    let original = charges.clone();
    let view = control_view(vec![live_node(p1), live_node(p2), live_node(p3)]);
    let forward_prepared = forward.prepare(&view, charges.clone()).unwrap();
    let mut reversed = charges.clone();
    reversed.reverse();
    let reverse_prepared = reverse.prepare(&view, reversed).unwrap();
    assert_eq!(
        forward_prepared.usage_records(),
        reverse_prepared.usage_records()
    );
    assert_eq!(
        forward_prepared.roster().totals(),
        reverse_prepared.roster().totals()
    );
    assert_eq!(charges, original, "preparation does not mutate its input");

    let candidates = [
        candidate_reader(1),
        candidate_reader(2),
        candidate_reader(3),
        candidate_writer(3),
    ];
    let expected = candidates
        .iter()
        .map(|candidate| forward_prepared.placement_eligibility(candidate).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        expected[1],
        CapacityDecision::Denied(CapacityDenial::ReaderSlots)
    );
    assert_eq!(expected[2], CapacityDecision::Eligible);
    for _ in 0..100 {
        for (candidate, expected) in candidates.iter().zip(&expected) {
            assert_eq!(
                forward_prepared.placement_eligibility(candidate).unwrap(),
                *expected
            );
            assert_eq!(
                reverse_prepared.placement_eligibility(candidate).unwrap(),
                *expected
            );
        }
        assert_eq!(
            forward_prepared.usage_records(),
            reverse_prepared.usage_records()
        );
    }
    charges.clear();
    assert!(original.len() == 4 && charges.is_empty());
}

struct CountingCharges {
    charges: std::vec::IntoIter<PhysicalCharge>,
    calls: Rc<Cell<usize>>,
}

impl Iterator for CountingCharges {
    type Item = PhysicalCharge;

    fn next(&mut self) -> Option<Self::Item> {
        self.calls.set(self.calls.get() + 1);
        self.charges.next()
    }
}

fn max_entries() -> (CapacityRoster, ControlView) {
    let profiles = (1..=16)
        .map(|id| profile_with(id, RoleMask::BOTH, 16, 8, 2, 4096, 4096))
        .collect::<Vec<_>>();
    let roster_value = roster(
        profiles
            .iter()
            .map(|profile| entry(*profile, NodeShare::maximum()))
            .collect(),
    );
    let view = control_view(profiles.iter().map(|profile| live_node(*profile)).collect());
    (roster_value, view)
}

#[test]
fn b11_one_pass_preparation_and_retained_summary() {
    let (roster_value, view) = max_entries();
    let calls = Rc::new(Cell::new(0));
    // Fill every node with exactly its maximum slots.
    let mut valid = Vec::new();
    for node in 1..=16 {
        for _ in 0..16 {
            valid.push(reader(node, ChargePhase::Active, false, false));
        }
        for _ in 0..8 {
            valid.push(writer(node, ChargePhase::Active, false));
        }
    }
    assert_eq!(valid.len(), MAX_PHYSICAL_CHARGES);
    let counting = CountingCharges {
        charges: valid.into_iter(),
        calls: Rc::clone(&calls),
    };
    let prepared = roster_value.prepare(&view, counting).unwrap();
    assert!(calls.get() <= MAX_PHYSICAL_CHARGES + 1);
    assert_eq!(prepared.usage_records().len(), 16);
    for node in 1..=16 {
        let usage = prepared.usage(nid(node)).unwrap();
        assert_eq!(usage.reader_slots(), 16);
        assert_eq!(usage.writer_slots(), 8);
        assert_eq!(usage.memory_mib(), 16 * 1024 + 8 * 1536);
        assert_eq!(usage.workspace_mib(), 16 * 1536 + 8 * 2048);
    }
    for _ in 0..10 {
        for node in 1..=16 {
            assert_eq!(
                prepared
                    .placement_eligibility(&candidate_reader(node))
                    .unwrap(),
                CapacityDecision::Denied(CapacityDenial::ReaderSlots)
            );
            assert_eq!(
                prepared
                    .placement_eligibility(&candidate_writer(node))
                    .unwrap(),
                CapacityDecision::Denied(CapacityDenial::WriterSlots)
            );
            assert_eq!(prepared.usage(nid(node)).unwrap().reader_slots(), 16);
        }
    }
    let calls = Rc::new(Cell::new(0));
    let mut extra = (1..=16)
        .flat_map(|node| {
            let mut node_charges = Vec::new();
            for _ in 0..16 {
                node_charges.push(reader(node, ChargePhase::Active, false, false));
            }
            for _ in 0..8 {
                node_charges.push(writer(node, ChargePhase::Active, false));
            }
            node_charges
        })
        .collect::<Vec<_>>();
    extra.push(reader(1, ChargePhase::Active, false, false));
    let one_over = CountingCharges {
        charges: extra.into_iter(),
        calls: Rc::clone(&calls),
    };
    assert_eq!(
        roster_value.prepare(&view, one_over).unwrap_err(),
        ControlError::LimitExceeded
    );
    assert!(calls.get() <= MAX_PHYSICAL_CHARGES + 1);
    assert_eq!(calls.get(), MAX_PHYSICAL_CHARGES + 1);
}

#[test]
fn b12_d03_pending_bootstrap_limit_is_not_redefined() {
    assert_eq!(crate::control::types::MAX_PENDING_BOOTSTRAP, 4);
    assert_eq!(MAX_CAPACITY_ENTRIES, crate::control::types::MAX_NODES);
}
