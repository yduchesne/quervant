//! Static D05 cluster capacity and placement admission (plan D05-B).
//!
//! This module is a pure, bounded policy over already validated D03 inputs. It
//! owns no persistence, lease, task, physical handle or publication authority.
//! A successful result is only an eligibility observation for the exact
//! [`ControlView`] that was supplied; it never proves enrolment, ownership,
//! readiness or physical release.
//!
//! The operator roster binds one exact D03 [`NodeProfile`] to one host, private
//! workspace root and static [`NodeShare`]. Validation rejects malformed or
//! conflicting configuration before any candidate is evaluated. Existing
//! physical charges are folded once into at most sixteen per-node totals, and
//! later candidate checks consult only that prepared summary.

use std::fmt;
use std::path::{Component, Path};

use crate::catalog::ClusterId;
use crate::control::types::{CORE_FORMAT_MAJOR, CORE_FORMAT_MINOR};
use crate::control::{
    ControlError, ControlResult, ControlView, NodeId, NodeMode, NodeProfile, NodeStatus, NodeView,
    PlacementPolicy, RoleMask,
};

/// Maximum number of configured D05 capacity entries.
pub const MAX_CAPACITY_ENTRIES: usize = 16;
/// Maximum supplied physical charges accepted by one preparation.
pub const MAX_PHYSICAL_CHARGES: usize = 384;
/// One D03 memory or disk unit in MiB.
pub const MIB_PER_UNIT: u64 = 512;
/// Maximum UTF-8 workspace-root bytes.
pub const MAX_WORKSPACE_ROOT_BYTES: usize = 4096;

const DEFAULT_MATERIALIZATIONS: u64 = 2;
const DEFAULT_QUEUE_ITEMS: u64 = 32;
const DEFAULT_MEMORY_MIB: u64 = 8192;
const DEFAULT_WORKSPACE_MIB: u64 = 16384;
const DEFAULT_IN_FLIGHT_CALLS: u64 = 8;
const DEFAULT_GET_RATE_MIB_S: u64 = 128;
const DEFAULT_GET_BURST_MIB: u64 = 64;

const MAX_READERS: u64 = 16;
const MAX_WRITERS: u64 = 8;
const MAX_MATERIALIZATIONS: u64 = 2;
const MAX_QUEUE_ITEMS: u64 = 32;
const MAX_MEMORY_MIB: u64 = 32768;
const MAX_WORKSPACE_MIB: u64 = 49152;
const MAX_IN_FLIGHT_CALLS: u64 = 8;
const MAX_GET_RATE_MIB_S: u64 = 128;
const FIXED_GET_BURST_MIB: u64 = 64;

/// The default operator share for one dual-role node.
pub const DEFAULT_NODE_SHARE: NodeShare = NodeShare {
    readers: 4,
    writers: 2,
    materializations: DEFAULT_MATERIALIZATIONS,
    queue_items: DEFAULT_QUEUE_ITEMS,
    memory_mib: DEFAULT_MEMORY_MIB,
    workspace_mib: DEFAULT_WORKSPACE_MIB,
    in_flight_calls: DEFAULT_IN_FLIGHT_CALLS,
    get_rate_mib_s: DEFAULT_GET_RATE_MIB_S,
    get_burst_mib: DEFAULT_GET_BURST_MIB,
};

/// The maximum operator share for one node.
pub const MAX_NODE_SHARE: NodeShare = NodeShare {
    readers: MAX_READERS,
    writers: MAX_WRITERS,
    materializations: MAX_MATERIALIZATIONS,
    queue_items: MAX_QUEUE_ITEMS,
    memory_mib: MAX_MEMORY_MIB,
    workspace_mib: MAX_WORKSPACE_MIB,
    in_flight_calls: MAX_IN_FLIGHT_CALLS,
    get_rate_mib_s: MAX_GET_RATE_MIB_S,
    get_burst_mib: FIXED_GET_BURST_MIB,
};

fn checked_add(left: u64, right: u64) -> ControlResult<u64> {
    left.checked_add(right).ok_or(ControlError::LimitExceeded)
}

fn checked_ceiling(value: u64, ceiling: u64) -> ControlResult<()> {
    if value > ceiling {
        return Err(ControlError::LimitExceeded);
    }
    Ok(())
}

fn positive(value: u64) -> ControlResult<()> {
    if value == 0 {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

/// One checked node share of the static cluster partition.
///
/// Counts and MiB values are admission bounds, not measurements of process
/// RSS, filesystem allocation or wire traffic. Reader/writer shares may be zero
/// only when the bound node profile lacks that role; [`CapacityEntry`] enforces
/// that relationship. All other dimensions are always positive and the GET
/// burst is fixed at 64 MiB.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NodeShare {
    readers: u64,
    writers: u64,
    materializations: u64,
    queue_items: u64,
    memory_mib: u64,
    workspace_mib: u64,
    in_flight_calls: u64,
    get_rate_mib_s: u64,
    get_burst_mib: u64,
}

impl NodeShare {
    /// Validate one node share against the native D05 ceilings.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::LimitExceeded`] for any value above its ceiling
    /// (including `u64::MAX`) and [`ControlError::InvalidInput`] for a zero
    /// non-role dimension or a burst other than 64 MiB.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        readers: u64,
        writers: u64,
        materializations: u64,
        queue_items: u64,
        memory_mib: u64,
        workspace_mib: u64,
        in_flight_calls: u64,
        get_rate_mib_s: u64,
        get_burst_mib: u64,
    ) -> ControlResult<Self> {
        checked_ceiling(readers, MAX_READERS)?;
        checked_ceiling(writers, MAX_WRITERS)?;
        checked_ceiling(materializations, MAX_MATERIALIZATIONS)?;
        checked_ceiling(queue_items, MAX_QUEUE_ITEMS)?;
        checked_ceiling(memory_mib, MAX_MEMORY_MIB)?;
        checked_ceiling(workspace_mib, MAX_WORKSPACE_MIB)?;
        checked_ceiling(in_flight_calls, MAX_IN_FLIGHT_CALLS)?;
        checked_ceiling(get_rate_mib_s, MAX_GET_RATE_MIB_S)?;
        checked_ceiling(get_burst_mib, FIXED_GET_BURST_MIB)?;
        positive(materializations)?;
        positive(queue_items)?;
        positive(memory_mib)?;
        positive(workspace_mib)?;
        positive(in_flight_calls)?;
        positive(get_rate_mib_s)?;
        if get_burst_mib != FIXED_GET_BURST_MIB {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            readers,
            writers,
            materializations,
            queue_items,
            memory_mib,
            workspace_mib,
            in_flight_calls,
            get_rate_mib_s,
            get_burst_mib,
        })
    }

    /// The maximum permitted share for one node.
    #[must_use]
    pub const fn maximum() -> Self {
        MAX_NODE_SHARE
    }

    /// Reader slots.
    #[must_use]
    pub const fn readers(self) -> u64 {
        self.readers
    }

    /// Writer slots.
    #[must_use]
    pub const fn writers(self) -> u64 {
        self.writers
    }

    /// Shared physical materialization slots.
    #[must_use]
    pub const fn materializations(self) -> u64 {
        self.materializations
    }

    /// Queued lifecycle items.
    #[must_use]
    pub const fn queue_items(self) -> u64 {
        self.queue_items
    }

    /// Accounted memory in MiB.
    #[must_use]
    pub const fn memory_mib(self) -> u64 {
        self.memory_mib
    }

    /// Accounted workspace in MiB.
    #[must_use]
    pub const fn workspace_mib(self) -> u64 {
        self.workspace_mib
    }

    /// In-flight data-store calls.
    #[must_use]
    pub const fn in_flight_calls(self) -> u64 {
        self.in_flight_calls
    }

    /// Bootstrap GET payload admission in MiB/s.
    #[must_use]
    pub const fn get_rate_mib_s(self) -> u64 {
        self.get_rate_mib_s
    }

    /// Bootstrap GET burst in MiB.
    #[must_use]
    pub const fn get_burst_mib(self) -> u64 {
        self.get_burst_mib
    }
}

impl Default for NodeShare {
    fn default() -> Self {
        DEFAULT_NODE_SHARE
    }
}

/// The checked sum of all configured node shares.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CapacityTotals {
    readers: u64,
    writers: u64,
    materializations: u64,
    queue_items: u64,
    memory_mib: u64,
    workspace_mib: u64,
    in_flight_calls: u64,
    get_rate_mib_s: u64,
    get_burst_mib: u64,
}

impl CapacityTotals {
    fn add_share(&mut self, share: NodeShare) -> ControlResult<()> {
        self.readers = checked_add(self.readers, share.readers)?;
        self.writers = checked_add(self.writers, share.writers)?;
        self.materializations = checked_add(self.materializations, share.materializations)?;
        self.queue_items = checked_add(self.queue_items, share.queue_items)?;
        self.memory_mib = checked_add(self.memory_mib, share.memory_mib)?;
        self.workspace_mib = checked_add(self.workspace_mib, share.workspace_mib)?;
        self.in_flight_calls = checked_add(self.in_flight_calls, share.in_flight_calls)?;
        self.get_rate_mib_s = checked_add(self.get_rate_mib_s, share.get_rate_mib_s)?;
        self.get_burst_mib = checked_add(self.get_burst_mib, share.get_burst_mib)?;
        Ok(())
    }

    /// Aggregate reader slots.
    #[must_use]
    pub const fn readers(self) -> u64 {
        self.readers
    }

    /// Aggregate writer slots.
    #[must_use]
    pub const fn writers(self) -> u64 {
        self.writers
    }

    /// Aggregate shared materialization slots.
    #[must_use]
    pub const fn materializations(self) -> u64 {
        self.materializations
    }

    /// Aggregate queued lifecycle items.
    #[must_use]
    pub const fn queue_items(self) -> u64 {
        self.queue_items
    }

    /// Aggregate accounted memory in MiB.
    #[must_use]
    pub const fn memory_mib(self) -> u64 {
        self.memory_mib
    }

    /// Aggregate accounted workspace in MiB.
    #[must_use]
    pub const fn workspace_mib(self) -> u64 {
        self.workspace_mib
    }

    /// Aggregate in-flight data-store calls.
    #[must_use]
    pub const fn in_flight_calls(self) -> u64 {
        self.in_flight_calls
    }

    /// Aggregate bootstrap GET rate in MiB/s.
    #[must_use]
    pub const fn get_rate_mib_s(self) -> u64 {
        self.get_rate_mib_s
    }

    /// Aggregate bootstrap GET burst in MiB.
    #[must_use]
    pub const fn get_burst_mib(self) -> u64 {
        self.get_burst_mib
    }
}

/// The lesser of one D03 profile capacity and one D05 node share.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EffectiveCapacity {
    reader_slots: u64,
    writer_slots: u64,
    bootstrap_slots: u64,
    materialization_slots: u64,
    queue_items: u64,
    memory_mib: u64,
    workspace_mib: u64,
    in_flight_calls: u64,
    get_rate_mib_s: u64,
    get_burst_mib: u64,
}

impl EffectiveCapacity {
    /// Effective reader slots.
    #[must_use]
    pub const fn reader_slots(self) -> u64 {
        self.reader_slots
    }

    /// Effective writer slots.
    #[must_use]
    pub const fn writer_slots(self) -> u64 {
        self.writer_slots
    }

    /// Effective reader bootstrap slots (from the D03 profile).
    #[must_use]
    pub const fn bootstrap_slots(self) -> u64 {
        self.bootstrap_slots
    }

    /// Effective shared materialization slots.
    #[must_use]
    pub const fn materialization_slots(self) -> u64 {
        self.materialization_slots
    }

    /// Effective queued lifecycle items.
    #[must_use]
    pub const fn queue_items(self) -> u64 {
        self.queue_items
    }

    /// Effective accounted memory in MiB.
    #[must_use]
    pub const fn memory_mib(self) -> u64 {
        self.memory_mib
    }

    /// Effective accounted workspace in MiB.
    #[must_use]
    pub const fn workspace_mib(self) -> u64 {
        self.workspace_mib
    }

    /// Effective in-flight data-store calls.
    #[must_use]
    pub const fn in_flight_calls(self) -> u64 {
        self.in_flight_calls
    }

    /// Effective bootstrap GET rate in MiB/s.
    #[must_use]
    pub const fn get_rate_mib_s(self) -> u64 {
        self.get_rate_mib_s
    }

    /// Effective bootstrap GET burst in MiB.
    #[must_use]
    pub const fn get_burst_mib(self) -> u64 {
        self.get_burst_mib
    }
}

/// One operator-configured capacity entry.
///
/// The host identifier and private workspace root are configuration data. They
/// are deliberately omitted from `Debug` and from every error value.
#[derive(Clone, PartialEq, Eq)]
pub struct CapacityEntry {
    profile: NodeProfile,
    share: NodeShare,
    host_id: u64,
    workspace_root: String,
}

impl CapacityEntry {
    /// Validate one roster entry.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] for a zero host id, a non-absolute
    /// or malformed UTF-8 workspace root, a role/slot conflict with the profile,
    /// or a root longer than [`MAX_WORKSPACE_ROOT_BYTES`].
    pub fn new(
        profile: NodeProfile,
        share: NodeShare,
        host_id: u64,
        workspace_root: impl Into<String>,
    ) -> ControlResult<Self> {
        if host_id == 0 {
            return Err(ControlError::InvalidInput);
        }
        let workspace_root = workspace_root.into();
        validate_workspace_root(&workspace_root)?;
        validate_share_roles(profile.roles(), share)?;
        Ok(Self {
            profile,
            share,
            host_id,
            workspace_root,
        })
    }

    /// The exact D03 profile bound by this entry.
    #[must_use]
    pub const fn profile(&self) -> &NodeProfile {
        &self.profile
    }

    /// The configured D05 share.
    #[must_use]
    pub const fn share(&self) -> NodeShare {
        self.share
    }

    /// The operator-assigned host identifier.
    #[must_use]
    pub const fn host_id(&self) -> u64 {
        self.host_id
    }

    /// The configured private workspace root.
    #[must_use]
    pub fn workspace_root(&self) -> &str {
        &self.workspace_root
    }

    /// The effective capacity for this entry.
    #[must_use]
    pub fn effective_capacity(&self) -> EffectiveCapacity {
        let capacity = self.profile.capacity();
        EffectiveCapacity {
            reader_slots: u64::from(capacity.reader_slots()).min(self.share.readers),
            writer_slots: u64::from(capacity.writer_slots()).min(self.share.writers),
            bootstrap_slots: u64::from(capacity.bootstrap_slots()),
            materialization_slots: self.share.materializations,
            queue_items: self.share.queue_items,
            memory_mib: u64::from(capacity.memory_units())
                .saturating_mul(MIB_PER_UNIT)
                .min(self.share.memory_mib),
            workspace_mib: u64::from(capacity.disk_units())
                .saturating_mul(MIB_PER_UNIT)
                .min(self.share.workspace_mib),
            in_flight_calls: self.share.in_flight_calls,
            get_rate_mib_s: self.share.get_rate_mib_s,
            get_burst_mib: self.share.get_burst_mib,
        }
    }
}

impl fmt::Debug for CapacityEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapacityEntry")
            .field("node", &self.profile.node_id())
            .field("host_id", &"<redacted>")
            .field("workspace_root", &"<redacted>")
            .finish_non_exhaustive()
    }
}

fn validate_workspace_root(root: &str) -> ControlResult<()> {
    if root.is_empty()
        || root.len() > MAX_WORKSPACE_ROOT_BYTES
        || root.as_bytes().contains(&0)
        || !Path::new(root).is_absolute()
    {
        return Err(ControlError::InvalidInput);
    }
    if Path::new(root)
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

fn validate_share_roles(roles: RoleMask, share: NodeShare) -> ControlResult<()> {
    if roles.has_reader() {
        if share.readers == 0 {
            return Err(ControlError::InvalidInput);
        }
    } else if share.readers != 0 {
        return Err(ControlError::InvalidInput);
    }
    if roles.has_writer() {
        if share.writers == 0 {
            return Err(ControlError::InvalidInput);
        }
    } else if share.writers != 0 {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

/// The immutable validated operator roster for one logical/native cluster.
///
/// Entries are stored in node-id order so operator input order cannot alter a
/// result. A roster owns only bounded configuration values; it is not an
/// enrolment, ownership or readiness authority.
#[derive(Clone, PartialEq, Eq)]
pub struct CapacityRoster {
    cluster_id: ClusterId,
    native: u64,
    entries: Vec<CapacityEntry>,
    totals: CapacityTotals,
}

impl CapacityRoster {
    /// Validate and freeze one roster.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] for an empty roster, a zero native
    /// identity or a duplicate node/host-root pair, and
    /// [`ControlError::LimitExceeded`] above [`MAX_CAPACITY_ENTRIES`] or on a
    /// checked aggregate overflow.
    pub fn new(
        cluster_id: ClusterId,
        native: u64,
        mut entries: Vec<CapacityEntry>,
    ) -> ControlResult<Self> {
        if native == 0 {
            return Err(ControlError::InvalidInput);
        }
        if entries.is_empty() {
            return Err(ControlError::InvalidInput);
        }
        if entries.len() > MAX_CAPACITY_ENTRIES {
            return Err(ControlError::LimitExceeded);
        }
        for (index, entry) in entries.iter().enumerate() {
            if entries[..index].iter().any(|prior| {
                prior.host_id == entry.host_id && prior.workspace_root == entry.workspace_root
            }) {
                return Err(ControlError::InvalidInput);
            }
        }
        entries.sort_by_key(|entry| entry.profile.node_id());
        if entries
            .windows(2)
            .any(|pair| pair[0].profile.node_id() == pair[1].profile.node_id())
        {
            return Err(ControlError::InvalidInput);
        }
        let mut totals = CapacityTotals::default();
        for entry in &entries {
            totals.add_share(entry.share)?;
        }
        Ok(Self {
            cluster_id,
            native,
            entries,
            totals,
        })
    }

    /// The configured logical cluster identity.
    #[must_use]
    pub const fn cluster_id(&self) -> ClusterId {
        self.cluster_id
    }

    /// The configured native etcd cluster identity.
    #[must_use]
    pub const fn native(&self) -> u64 {
        self.native
    }

    /// The frozen entries in node-id order.
    #[must_use]
    pub fn entries(&self) -> &[CapacityEntry] {
        &self.entries
    }

    /// The checked aggregate configured shares.
    #[must_use]
    pub const fn totals(&self) -> CapacityTotals {
        self.totals
    }

    /// Find one configured entry.
    #[must_use]
    pub fn entry(&self, node: NodeId) -> Option<&CapacityEntry> {
        self.node_index(node).map(|index| &self.entries[index])
    }

    /// The effective capacity of one configured node.
    #[must_use]
    pub fn effective_capacity(&self, node: NodeId) -> Option<EffectiveCapacity> {
        self.entry(node).map(CapacityEntry::effective_capacity)
    }

    fn node_index(&self, node: NodeId) -> Option<usize> {
        self.entries
            .binary_search_by_key(&node, |entry| entry.profile.node_id())
            .ok()
    }

    /// Bind this roster to one admitted D03 view and fold supplied charges.
    ///
    /// The returned value borrows the exact validated roster and view. A later
    /// view or revision requires a new preparation; no result is cached.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::WrongCluster`] for either cluster identity
    /// mismatch, [`ControlError::InvalidInput`] for a missing, extra or
    /// mismatched profile or impossible charge, [`ControlError::NotFound`] for
    /// an unknown charge node and [`ControlError::LimitExceeded`] for more than
    /// [`MAX_PHYSICAL_CHARGES`], arithmetic overflow or supplied usage above an
    /// effective bound.
    pub fn prepare<'a, I>(
        &'a self,
        view: &'a ControlView,
        charges: I,
    ) -> ControlResult<PreparedCapacity<'a>>
    where
        I: IntoIterator<Item = PhysicalCharge>,
    {
        let catalog = view.catalog_view();
        if catalog.cluster_id() != self.cluster_id || catalog.native_id() != self.native {
            return Err(ControlError::WrongCluster);
        }
        if view.nodes().len() != self.entries.len() {
            return Err(ControlError::InvalidInput);
        }
        for (entry, node) in self.entries.iter().zip(view.nodes()) {
            if entry.profile != *node.profile() {
                return Err(ControlError::InvalidInput);
            }
        }

        let mut usage = [NodeUsage::default(); MAX_CAPACITY_ENTRIES];
        for (count, charge) in charges.into_iter().enumerate() {
            if count == MAX_PHYSICAL_CHARGES {
                return Err(ControlError::LimitExceeded);
            }
            let index = self.node_index(charge.node).ok_or(ControlError::NotFound)?;
            validate_charge_for_profile(&self.entries[index], &charge)?;
            usage[index].add(&charge)?;
        }
        for (entry, node_usage) in self.entries.iter().zip(usage) {
            node_usage.validate(entry.effective_capacity())?;
        }
        Ok(PreparedCapacity {
            roster: self,
            view,
            usage,
        })
    }
}

impl fmt::Debug for CapacityRoster {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapacityRoster")
            .field("cluster_id", &self.cluster_id)
            .field("native", &"<redacted>")
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// The physical role of one handle.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PhysicalRole {
    /// A reader handle.
    Reader,
    /// A writer handle.
    Writer,
}

/// The lifecycle phase of one supplied charge.
///
/// Every phase is charged identically. The name never releases capacity.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ChargePhase {
    /// A live active handle.
    Active,
    /// A retained retiring handle.
    Retiring,
    /// An already proposed handle.
    Proposed,
}

/// One physical handle charge supplied to preparation or evaluated as a candidate.
///
/// A reader may additionally occupy one profile bootstrap slot while opening.
/// A materializing reader or writer occupies one shared materialization slot.
/// A writer cannot occupy a reader bootstrap slot. The candidate's flags do not
/// weaken [`PreparedCapacity::open_eligibility`], which always reserves the open
/// gates required by the role.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PhysicalCharge {
    node: NodeId,
    role: PhysicalRole,
    policy: PlacementPolicy,
    phase: ChargePhase,
    reader_bootstrapping: bool,
    materializing: bool,
}

impl PhysicalCharge {
    /// Validate and build one physical charge.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::InvalidInput`] when a writer claims a reader
    /// bootstrap slot.
    pub fn new(
        node: NodeId,
        role: PhysicalRole,
        policy: PlacementPolicy,
        phase: ChargePhase,
        reader_bootstrapping: bool,
        materializing: bool,
    ) -> ControlResult<Self> {
        if reader_bootstrapping && role != PhysicalRole::Reader {
            return Err(ControlError::InvalidInput);
        }
        Ok(Self {
            node,
            role,
            policy,
            phase,
            reader_bootstrapping,
            materializing,
        })
    }

    /// The charged node.
    #[must_use]
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// The physical role.
    #[must_use]
    pub const fn role(self) -> PhysicalRole {
        self.role
    }

    /// The index placement policy.
    #[must_use]
    pub const fn policy(self) -> PlacementPolicy {
        self.policy
    }

    /// The lifecycle phase.
    #[must_use]
    pub const fn phase(self) -> ChargePhase {
        self.phase
    }

    /// Whether this reader currently occupies a profile bootstrap slot.
    #[must_use]
    pub const fn reader_bootstrapping(self) -> bool {
        self.reader_bootstrapping
    }

    /// Whether this handle currently materializes data.
    #[must_use]
    pub const fn materializing(self) -> bool {
        self.materializing
    }

    fn costs(self) -> ChargeCosts {
        match self.role {
            PhysicalRole::Reader => ChargeCosts {
                slot: 1,
                bootstrap: u64::from(self.reader_bootstrapping),
                materialization: u64::from(self.materializing),
                memory_mib: u64::from(self.policy.reader_mem().max(2)) * MIB_PER_UNIT,
                workspace_mib: u64::from(self.policy.reader_disk().max(3)) * MIB_PER_UNIT,
            },
            PhysicalRole::Writer => ChargeCosts {
                slot: 1,
                bootstrap: 0,
                materialization: u64::from(self.materializing),
                memory_mib: u64::from(self.policy.writer_mem().max(3)) * MIB_PER_UNIT,
                workspace_mib: u64::from(self.policy.writer_disk().max(4)) * MIB_PER_UNIT,
            },
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ChargeCosts {
    slot: u64,
    bootstrap: u64,
    materialization: u64,
    memory_mib: u64,
    workspace_mib: u64,
}

/// Fold already validated candidate/owned charges into one bounded usage total.
///
/// Crate-private so the D05-B2 local lifecycle owner records actual node peaks
/// with this exact cost formula instead of reimplementing it. The helper adds
/// no admission decision of its own; [`CapacityRoster::prepare`] remains the
/// only path that decides eligibility.
///
/// # Errors
///
/// Returns [`ControlError::LimitExceeded`] on arithmetic overflow.
pub(crate) fn charge_usage<I>(charges: I) -> ControlResult<NodeUsage>
where
    I: IntoIterator<Item = PhysicalCharge>,
{
    let mut usage = NodeUsage::default();
    for charge in charges {
        usage.add(&charge)?;
    }
    Ok(usage)
}

fn validate_charge_for_profile(
    entry: &CapacityEntry,
    charge: &PhysicalCharge,
) -> ControlResult<()> {
    let roles = entry.profile.roles();
    let allowed = match charge.role {
        PhysicalRole::Reader => roles.has_reader(),
        PhysicalRole::Writer => roles.has_writer(),
    };
    if !allowed {
        return Err(ControlError::InvalidInput);
    }
    if charge.reader_bootstrapping && entry.profile.capacity().bootstrap_slots() == 0 {
        return Err(ControlError::InvalidInput);
    }
    Ok(())
}

/// One charged per-node usage total.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct NodeUsage {
    reader_slots: u64,
    writer_slots: u64,
    bootstrap_slots: u64,
    materialization_slots: u64,
    memory_mib: u64,
    workspace_mib: u64,
}

impl NodeUsage {
    fn add(&mut self, charge: &PhysicalCharge) -> ControlResult<()> {
        let costs = charge.costs();
        match charge.role {
            PhysicalRole::Reader => {
                self.reader_slots = checked_add(self.reader_slots, costs.slot)?;
            }
            PhysicalRole::Writer => {
                self.writer_slots = checked_add(self.writer_slots, costs.slot)?;
            }
        }
        self.bootstrap_slots = checked_add(self.bootstrap_slots, costs.bootstrap)?;
        self.materialization_slots =
            checked_add(self.materialization_slots, costs.materialization)?;
        self.memory_mib = checked_add(self.memory_mib, costs.memory_mib)?;
        self.workspace_mib = checked_add(self.workspace_mib, costs.workspace_mib)?;
        Ok(())
    }

    fn validate(self, capacity: EffectiveCapacity) -> ControlResult<()> {
        if self.reader_slots > capacity.reader_slots
            || self.writer_slots > capacity.writer_slots
            || self.bootstrap_slots > capacity.bootstrap_slots
            || self.materialization_slots > capacity.materialization_slots
            || self.memory_mib > capacity.memory_mib
            || self.workspace_mib > capacity.workspace_mib
        {
            return Err(ControlError::LimitExceeded);
        }
        Ok(())
    }

    /// All charged reader slots.
    #[must_use]
    pub const fn reader_slots(self) -> u64 {
        self.reader_slots
    }

    /// All charged writer slots.
    #[must_use]
    pub const fn writer_slots(self) -> u64 {
        self.writer_slots
    }

    /// All charged reader bootstrap slots.
    #[must_use]
    pub const fn bootstrap_slots(self) -> u64 {
        self.bootstrap_slots
    }

    /// All charged materialization slots.
    #[must_use]
    pub const fn materialization_slots(self) -> u64 {
        self.materialization_slots
    }

    /// All charged memory in MiB.
    #[must_use]
    pub const fn memory_mib(self) -> u64 {
        self.memory_mib
    }

    /// All charged workspace in MiB.
    #[must_use]
    pub const fn workspace_mib(self) -> u64 {
        self.workspace_mib
    }
}

/// A typed reason that a candidate is not eligible for this prepared view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapacityDenial {
    /// The candidate role is absent from the configured D03 profile.
    RoleNotConfigured,
    /// The configured node mode is draining.
    NodeDraining,
    /// No current live observation exists.
    NodeNotLive,
    /// The live incarnation is not the current durable incarnation.
    IncarnationChanged,
    /// The live advertisement does not contain the candidate role.
    RoleNotAdvertised,
    /// The live advertisement does not match the current Core format.
    FormatMismatch,
    /// The candidate needs a reader slot that is already used.
    ReaderSlots,
    /// The candidate needs a writer slot that is already used.
    WriterSlots,
    /// The candidate's memory charge does not fit.
    Memory,
    /// The candidate's workspace charge does not fit.
    Workspace,
    /// The candidate's reader bootstrap slot does not fit.
    Bootstrap,
    /// The candidate's shared materialization slot does not fit.
    Materialization,
}

impl fmt::Display for CapacityDenial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::RoleNotConfigured => "role not configured",
            Self::NodeDraining => "node draining",
            Self::NodeNotLive => "node not live",
            Self::IncarnationChanged => "incarnation changed",
            Self::RoleNotAdvertised => "role not advertised",
            Self::FormatMismatch => "format mismatch",
            Self::ReaderSlots => "reader slots exhausted",
            Self::WriterSlots => "writer slots exhausted",
            Self::Memory => "memory exhausted",
            Self::Workspace => "workspace exhausted",
            Self::Bootstrap => "reader bootstrap slots exhausted",
            Self::Materialization => "materialization slots exhausted",
        })
    }
}

/// The result of one pure candidate eligibility check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapacityDecision {
    /// The candidate fits the prepared summary and current view.
    Eligible,
    /// The candidate is rejected for the typed reason.
    Denied(CapacityDenial),
}

impl CapacityDecision {
    /// Whether the candidate is eligible.
    #[must_use]
    pub const fn is_eligible(self) -> bool {
        matches!(self, Self::Eligible)
    }

    /// The denial reason, if any.
    #[must_use]
    pub const fn denial(self) -> Option<CapacityDenial> {
        match self {
            Self::Eligible => None,
            Self::Denied(reason) => Some(reason),
        }
    }
}

/// A view-bound summary of supplied physical charges.
///
/// The value borrows one exact validated roster and one admitted [`ControlView`]
/// and owns at most sixteen small usage records. It performs no I/O, retains no
/// charge list and must be rebuilt for a different view or revision.
#[derive(Clone, Copy)]
pub struct PreparedCapacity<'a> {
    roster: &'a CapacityRoster,
    view: &'a ControlView,
    usage: [NodeUsage; MAX_CAPACITY_ENTRIES],
}

impl fmt::Debug for PreparedCapacity<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedCapacity")
            .field("roster", self.roster)
            .field("usage", &self.usage_records())
            .finish()
    }
}

impl<'a> PreparedCapacity<'a> {
    /// The bound roster.
    #[must_use]
    pub const fn roster(&self) -> &'a CapacityRoster {
        self.roster
    }

    /// The charged usage for one configured node.
    #[must_use]
    pub fn usage(&self, node: NodeId) -> Option<NodeUsage> {
        self.roster.node_index(node).map(|index| self.usage[index])
    }

    /// The per-node usage records in node-id order.
    #[must_use]
    pub fn usage_records(&self) -> &[NodeUsage] {
        &self.usage[..self.roster.entries.len()]
    }

    /// Check placement eligibility: current node, role slot, memory and workspace.
    ///
    /// Bootstrap and materialization gates are intentionally excluded.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::NotFound`] for a node outside the bound roster
    /// and [`ControlError::LimitExceeded`] on arithmetic overflow.
    pub fn placement_eligibility(
        &self,
        candidate: &PhysicalCharge,
    ) -> ControlResult<CapacityDecision> {
        let index = self
            .roster
            .node_index(candidate.node)
            .ok_or(ControlError::NotFound)?;
        let entry = &self.roster.entries[index];
        let node = &self.view.nodes()[index];
        if let Some(reason) = dynamic_denial(entry.profile.roles(), node, candidate.role) {
            return Ok(CapacityDecision::Denied(reason));
        }

        let capacity = entry.effective_capacity();
        let usage = self.usage[index];
        let costs = candidate.costs();
        match candidate.role {
            PhysicalRole::Reader => {
                if checked_add(usage.reader_slots, costs.slot)? > capacity.reader_slots {
                    return Ok(CapacityDecision::Denied(CapacityDenial::ReaderSlots));
                }
            }
            PhysicalRole::Writer => {
                if checked_add(usage.writer_slots, costs.slot)? > capacity.writer_slots {
                    return Ok(CapacityDecision::Denied(CapacityDenial::WriterSlots));
                }
            }
        }
        if checked_add(usage.memory_mib, costs.memory_mib)? > capacity.memory_mib {
            return Ok(CapacityDecision::Denied(CapacityDenial::Memory));
        }
        if checked_add(usage.workspace_mib, costs.workspace_mib)? > capacity.workspace_mib {
            return Ok(CapacityDecision::Denied(CapacityDenial::Workspace));
        }
        Ok(CapacityDecision::Eligible)
    }

    /// Check open eligibility: placement plus reader bootstrap and shared
    /// materialization gates.
    ///
    /// Opening a reader always requires one profile bootstrap slot, and opening
    /// either role always requires one shared materialization slot.
    ///
    /// # Errors
    ///
    /// Returns [`ControlError::NotFound`] for a node outside the bound roster
    /// and [`ControlError::LimitExceeded`] on arithmetic overflow.
    pub fn open_eligibility(&self, candidate: &PhysicalCharge) -> ControlResult<CapacityDecision> {
        let placement = self.placement_eligibility(candidate)?;
        if placement != CapacityDecision::Eligible {
            return Ok(placement);
        }
        let index = self
            .roster
            .node_index(candidate.node)
            .ok_or(ControlError::NotFound)?;
        let entry = &self.roster.entries[index];
        let capacity = entry.effective_capacity();
        let usage = self.usage[index];
        if candidate.role == PhysicalRole::Reader
            && checked_add(usage.bootstrap_slots, 1)? > capacity.bootstrap_slots
        {
            return Ok(CapacityDecision::Denied(CapacityDenial::Bootstrap));
        }
        if checked_add(usage.materialization_slots, 1)? > capacity.materialization_slots {
            return Ok(CapacityDecision::Denied(CapacityDenial::Materialization));
        }
        Ok(CapacityDecision::Eligible)
    }
}

fn dynamic_denial(roles: RoleMask, node: &NodeView, role: PhysicalRole) -> Option<CapacityDenial> {
    let configured = match role {
        PhysicalRole::Reader => roles.has_reader(),
        PhysicalRole::Writer => roles.has_writer(),
    };
    if !configured {
        return Some(CapacityDenial::RoleNotConfigured);
    }
    if node.mode() != NodeMode::Enabled {
        return Some(CapacityDenial::NodeDraining);
    }
    if node.status() != NodeStatus::Active {
        return Some(CapacityDenial::NodeNotLive);
    }
    let Some(live) = node.live_incarnation() else {
        return Some(CapacityDenial::NodeNotLive);
    };
    if node.last_incarnation() != Some(live) {
        return Some(CapacityDenial::IncarnationChanged);
    }
    let Some(advertisement) = node.advertisement() else {
        return Some(CapacityDenial::NodeNotLive);
    };
    let advertised = match role {
        PhysicalRole::Reader => advertisement.roles().has_reader(),
        PhysicalRole::Writer => advertisement.roles().has_writer(),
    };
    if !advertised {
        return Some(CapacityDenial::RoleNotAdvertised);
    }
    if advertisement.format_major() != CORE_FORMAT_MAJOR
        || advertisement.format_minor() != CORE_FORMAT_MINOR
    {
        return Some(CapacityDenial::FormatMismatch);
    }
    None
}

#[cfg(test)]
mod tests;
