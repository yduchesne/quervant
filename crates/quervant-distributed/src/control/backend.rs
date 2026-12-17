//! Private control backend seam, key layout and strict deadlines (plan §4.2–4.3, §5.1).
//!
//! The control store is generic over [`ControlBackend`]. Production uses the
//! pinned etcd adapter; tests use an independent in-memory MVCC model. The
//! existing D02 `Kv` trait is forwarded for reads only: the D02 transaction path
//! is a prohibited write route inside the read-only catalog bridge.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::catalog::codec::{
    GrantAllocation, INITIAL_RECOVERY_GENERATION, IndexRecord, MetaRecord, PHASE_FENCING,
    PHASE_FINISHING, PHASE_NORMAL, PHASE_RECONCILING, ReceiptRecord, RecoveryControl,
};
use crate::catalog::kv::{
    CompareSpec, Kv, KvFailure, MAX_KEY_BYTES, MAX_TXN_BYTES, MAX_VALUE_BYTES, RangeReply,
    RangeSpec, TxnReply, TxnSpec, WriteSpec,
};
use crate::catalog::types::command_tag;
use crate::catalog::{
    ClusterId, IndexId, IndexLifecycle, IndexName, LogicalShardId, OperationId,
    ProvisioningOperationId,
};
use crate::enrollment::{
    ENROLLMENT_PREFIX, EnrollmentKey, MAX_ENROLMENTS, classify_enrollment_key, count_key,
    denial_key, leaf_key, node_key, principal_key,
};
use crate::publication::RecoveryOperationId;

use super::types::{
    AssignmentRevision, ControlError, ControlResult, Incarnation, MAX_NODES, MAX_TOTAL_SHARDS,
    NodeId, ReaderMode,
};

/// The absolute per-operation budget.
pub(crate) const OPERATION_BUDGET: Duration = Duration::from_secs(10);
/// The server-side lease TTL requested for leader/live keys.
pub(crate) const LEASE_TTL_SECONDS: i64 = 15;
/// The local safety margin before an observed lease expiry.
pub(crate) const LEASE_SAFETY_MARGIN: Duration = Duration::from_secs(3);
/// Maximum compares in one control transaction.
pub(crate) const MAX_CONTROL_COMPARES: usize = 96;
/// Maximum writes in one ordinary control transaction.
pub(crate) const MAX_CONTROL_WRITES: usize = 3;
/// Maximum writes in one `Begin` provisioning transaction.
pub(crate) const MAX_PROVISIONING_BEGIN_WRITES: usize = 4;
/// Maximum writes in one `Progress`/`Finish` provisioning transaction.
pub(crate) const MAX_PROVISIONING_WRITES: usize = 3;
/// Maximum compares in one writer-grant allocation transaction.
pub(crate) const MAX_GRANT_COMPARES: usize = 32;
/// Maximum writes in one writer-grant allocation transaction.
pub(crate) const MAX_GRANT_WRITES: usize = 1;
/// Maximum compares in one recovery-phase transaction.
pub(crate) const MAX_RECOVERY_COMPARES: usize = 32;
/// Maximum writes in one recovery-phase transaction (gate plus optional reset).
pub(crate) const MAX_RECOVERY_WRITES: usize = 2;

/// The fixed control namespace prefix.
pub(crate) const CONTROL_PREFIX: &[u8] = b"/quervant/v1/control/";
/// The exact D02 meta key (the only permitted external compare key).
pub(crate) const CATALOG_META_KEY: &[u8] = b"/quervant/v1/catalog/meta";

/// The durable term key.
pub(crate) fn term_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"term");
    key
}

/// The durable desired-state key.
pub(crate) fn state_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"state");
    key
}

/// The lease-bound leader key.
pub(crate) fn leader_key() -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(b"leader");
    key
}

/// The durable per-node epoch key.
pub(crate) fn epoch_key(node: super::types::NodeId) -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(format!("nodes/{node}/epoch").as_bytes());
    key
}

/// The lease-bound per-node live key.
pub(crate) fn live_key(node: super::types::NodeId) -> Vec<u8> {
    let mut key = CONTROL_PREFIX.to_vec();
    key.extend_from_slice(format!("nodes/{node}/live").as_bytes());
    key
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlKeyKind {
    Term,
    State,
    Leader,
    Epoch,
    Live,
    ExternalMeta,
}

/// Exact canonical key classifier. Anything else is corruption at this boundary.
fn classify_control_key(key: &[u8]) -> ControlResult<ControlKeyKind> {
    if key == CATALOG_META_KEY {
        return Ok(ControlKeyKind::ExternalMeta);
    }
    if key == b"/quervant/v1/control/term" {
        return Ok(ControlKeyKind::Term);
    }
    if key == b"/quervant/v1/control/state" {
        return Ok(ControlKeyKind::State);
    }
    if key == b"/quervant/v1/control/leader" {
        return Ok(ControlKeyKind::Leader);
    }
    let Some(rest) = key.strip_prefix(b"/quervant/v1/control/nodes/") else {
        return Err(ControlError::CorruptMetadata);
    };
    let (hex, suffix) = match rest.len() {
        22 => rest.split_at(16),
        21 => rest.split_at(16),
        _ => return Err(ControlError::CorruptMetadata),
    };
    let kind = match suffix {
        b"/epoch" => ControlKeyKind::Epoch,
        b"/live" => ControlKeyKind::Live,
        _ => return Err(ControlError::CorruptMetadata),
    };
    let text = std::str::from_utf8(hex).map_err(|_| ControlError::CorruptMetadata)?;
    super::types::NodeId::parse(text).map_err(|_| ControlError::CorruptMetadata)?;
    Ok(kind)
}

/// One control-only compare precondition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlCompare {
    VersionEq(Vec<u8>, i64),
    ModRevisionEq(Vec<u8>, i64),
    ValueEq(Vec<u8>, Vec<u8>),
    LeaseEq(Vec<u8>, i64),
    PrefixVersionZero(Vec<u8>),
    /// Every existing key in `[prefix, end)` must have `mod_revision < bound`.
    /// Only the dedicated activation route admits this range guard.
    PrefixModRevisionBefore {
        prefix: Vec<u8>,
        end: Vec<u8>,
        bound: i64,
    },
}

impl ControlCompare {
    fn key(&self) -> &[u8] {
        match self {
            Self::VersionEq(key, _)
            | Self::ModRevisionEq(key, _)
            | Self::ValueEq(key, _)
            | Self::LeaseEq(key, _)
            | Self::PrefixVersionZero(key) => key,
            Self::PrefixModRevisionBefore { prefix, .. } => prefix,
        }
    }

    fn kind_tag(&self) -> u8 {
        match self {
            Self::VersionEq(..) => 1,
            Self::ModRevisionEq(..) => 2,
            Self::ValueEq(..) => 3,
            Self::LeaseEq(..) => 4,
            Self::PrefixVersionZero(..) => 5,
            Self::PrefixModRevisionBefore { .. } => 6,
        }
    }
}

/// One control-only write operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ControlWrite {
    Put {
        key: Vec<u8>,
        value: Vec<u8>,
        lease: Option<i64>,
    },
    DeleteExact(Vec<u8>),
}

impl ControlWrite {
    fn key(&self) -> &[u8] {
        match self {
            Self::Put { key, .. } | Self::DeleteExact(key) => key,
        }
    }
}

/// An atomic control transaction with an empty failure branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlTxn {
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl ControlTxn {
    /// Validate the structural/security bounds before any backend call.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        validate_control_parts(&self.compares, &self.writes, None)
    }
}

/// One D05-mode desired-state transaction: exactly one canonical successor
/// state write plus one absence compare per participating node's enrolment
/// denial.
///
/// The denial compares are the only enrolment keys this route admits; they can
/// never write or replace enrolment state. The participant set is never supplied
/// independently: it is decoded from the successor value this transaction would
/// write, so a mismatched guard set cannot be smuggled past validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DesiredTxn {
    pub(crate) cluster: [u8; 16],
    pub(crate) native: u64,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl DesiredTxn {
    pub(crate) fn validate(&self) -> ControlResult<()> {
        // Bounds, key grammar and the denial-only enrolment surface first.
        validate_control_parts(&self.compares, &self.writes, Some(&self.cluster))?;
        // Exactly one unleased whole replacement of the canonical desired state
        // key and no other desired-route write.
        let [write] = self.writes.as_slice() else {
            return Err(ControlError::CorruptMetadata);
        };
        let ControlWrite::Put { key, value, lease } = write else {
            return Err(ControlError::CorruptMetadata);
        };
        if key.as_slice() != state_key().as_slice() || lease.is_some() {
            return Err(ControlError::CorruptMetadata);
        }
        // Decode the bounded successor against the exact logical/native identity
        // so framing, checksum, structure and canonical re-encoding are checked.
        let state = super::codec::decode_state(value, &self.cluster, self.native)?;
        let participants = super::codec::participant_incarnations(&state)?;
        self.validate_participants(&participants)
    }

    /// Reject missing, extra, duplicate or malformed participant denial guards
    /// relative to the exact decoded successor participant set. The ordinary
    /// control route has no enrollment compares at all; this route admits only
    /// one canonical absence compare per participant.
    fn validate_participants(&self, participants: &[(NodeId, Incarnation)]) -> ControlResult<()> {
        let mut matched = vec![false; participants.len()];
        let mut seen = 0usize;
        for compare in &self.compares {
            let key = compare.key();
            if !key.starts_with(ENROLLMENT_PREFIX) {
                continue;
            }
            let EnrollmentKey::Denial(node, incarnation) =
                classify_enrollment_key(key, &self.cluster)?
            else {
                return Err(ControlError::CorruptMetadata);
            };
            let position = participants
                .binary_search_by_key(&node, |(candidate, _)| *candidate)
                .map_err(|_| ControlError::CorruptMetadata)?;
            if participants[position].1 != incarnation {
                return Err(ControlError::CorruptMetadata);
            }
            if !matches!(compare, ControlCompare::VersionEq(_, 0)) {
                return Err(ControlError::CorruptMetadata);
            }
            if matched[position] {
                return Err(ControlError::CorruptMetadata);
            }
            matched[position] = true;
            seen = seen.checked_add(1).ok_or(ControlError::CorruptMetadata)?;
        }
        if seen != participants.len() {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(())
    }
}

fn validate_control_parts(
    compares: &[ControlCompare],
    writes: &[ControlWrite],
    d05_cluster: Option<&[u8; 16]>,
) -> ControlResult<()> {
    if compares.is_empty()
        || compares.len() > MAX_CONTROL_COMPARES
        || writes.is_empty()
        || writes.len() > MAX_CONTROL_WRITES
    {
        return Err(ControlError::CorruptMetadata);
    }
    let mut total = 0usize;
    let mut seen: Vec<(u8, Vec<u8>)> = Vec::with_capacity(compares.len());
    for compare in compares {
        let key = compare.key();
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        total = total
            .checked_add(key.len())
            .ok_or(ControlError::CorruptMetadata)?;
        let kind = if matches!(compare, ControlCompare::PrefixVersionZero(_)) {
            None
        } else if matches!(compare, ControlCompare::PrefixModRevisionBefore { .. }) {
            return Err(ControlError::CorruptMetadata);
        } else if let Some(cluster) = d05_cluster
            && key.starts_with(ENROLLMENT_PREFIX)
        {
            match classify_enrollment_key(key, cluster)? {
                EnrollmentKey::Denial(..) => {
                    if !matches!(compare, ControlCompare::VersionEq(_, 0)) {
                        return Err(ControlError::CorruptMetadata);
                    }
                    None
                }
                _ => return Err(ControlError::CorruptMetadata),
            }
        } else {
            Some(classify_control_key(key)?)
        };
        match compare {
            ControlCompare::VersionEq(_, expected) => {
                if *expected < 0 {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ControlCompare::ModRevisionEq(_, expected) => {
                if *expected <= 0 {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ControlCompare::ValueEq(_, value) => {
                if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                    return Err(ControlError::CorruptMetadata);
                }
                total = total
                    .checked_add(value.len())
                    .ok_or(ControlError::CorruptMetadata)?;
            }
            ControlCompare::LeaseEq(_, expected) => {
                if *expected < 0
                    || !matches!(kind, Some(ControlKeyKind::Leader | ControlKeyKind::Live))
                {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ControlCompare::PrefixVersionZero(prefix) => {
                if prefix.as_slice() != CONTROL_PREFIX {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ControlCompare::PrefixModRevisionBefore { .. } => {
                return Err(ControlError::CorruptMetadata);
            }
        }
        let identity = (compare.kind_tag(), key.to_vec());
        if seen.contains(&identity) {
            return Err(ControlError::CorruptMetadata);
        }
        seen.push(identity);
    }
    let mut written: Vec<Vec<u8>> = Vec::with_capacity(writes.len());
    for write in writes {
        let key = write.key();
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        let kind = classify_control_key(key)?;
        if written.iter().any(|existing| existing == key) {
            return Err(ControlError::CorruptMetadata);
        }
        written.push(key.to_vec());
        total = total
            .checked_add(key.len())
            .ok_or(ControlError::CorruptMetadata)?;
        match write {
            ControlWrite::Put { value, lease, .. } => {
                if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                    return Err(ControlError::CorruptMetadata);
                }
                total = total
                    .checked_add(value.len())
                    .ok_or(ControlError::CorruptMetadata)?;
                match (lease, kind) {
                    (
                        None,
                        ControlKeyKind::Term | ControlKeyKind::State | ControlKeyKind::Epoch,
                    ) => {}
                    (Some(id), ControlKeyKind::Leader | ControlKeyKind::Live) if *id > 0 => {}
                    _ => return Err(ControlError::CorruptMetadata),
                }
            }
            ControlWrite::DeleteExact(_) => {
                if !matches!(kind, ControlKeyKind::Leader | ControlKeyKind::Live) {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }
    }
    if total > MAX_TXN_BYTES {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Provisioning transaction route (D04-P1).
// ---------------------------------------------------------------------------

/// The three admitted provisioning transaction shapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProvisioningKind {
    /// Freeze schema/routing, bind the operation and install the zero-bit
    /// progress record plus the immutable Begin receipt.
    Begin,
    /// Create only the missing exact initial domains and set one shard bit.
    Progress,
    /// Promote a fully confirmed index to `Provisioned` and record the Finish
    /// receipt.
    Finish,
}

/// The exact allowed key classes for a provisioning transaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProvisioningKey {
    Meta,
    Term,
    State,
    Leader,
    Index,
    Schema,
    Name,
    Op,
    Provisioning,
    Grant(u32),
    Recovery(u32),
}

fn exact_hex_u64(text: &str) -> Option<u64> {
    if text.len() != 16 || !text.is_ascii() {
        return None;
    }
    let mut value: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii_uppercase() {
            return None;
        }
        value = (value << 4) | u64::from(ch.to_digit(16)?);
    }
    Some(value)
}

fn exact_hex_u32(text: &str) -> Option<u32> {
    if text.len() != 8 || !text.is_ascii() {
        return None;
    }
    let mut value: u32 = 0;
    for ch in text.chars() {
        if ch.is_ascii_uppercase() {
            return None;
        }
        value = (value << 4) | ch.to_digit(16)?;
    }
    Some(value)
}

/// Classify one exact provisioning-admitted key. Anything else is rejected.
fn classify_provisioning_key(key: &[u8], index: IndexId) -> ControlResult<ProvisioningKey> {
    if key == CATALOG_META_KEY {
        return Ok(ProvisioningKey::Meta);
    }
    if key == b"/quervant/v1/control/term" {
        return Ok(ProvisioningKey::Term);
    }
    if key == b"/quervant/v1/control/state" {
        return Ok(ProvisioningKey::State);
    }
    if key == b"/quervant/v1/control/leader" {
        return Ok(ProvisioningKey::Leader);
    }
    let index_hex = format!("{index}");
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/catalog/indexes/") {
        return if rest == index_hex.as_bytes() {
            Ok(ProvisioningKey::Index)
        } else {
            Err(ControlError::CorruptMetadata)
        };
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/catalog/schemas/") {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        let (id, version) = text.split_once('/').ok_or(ControlError::CorruptMetadata)?;
        if id != index_hex || exact_hex_u64(version).is_none_or(|value| value == 0) {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(ProvisioningKey::Schema);
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/catalog/names/") {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        IndexName::new(text).map_err(|_| ControlError::CorruptMetadata)?;
        return Ok(ProvisioningKey::Name);
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/catalog/ops/") {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        OperationId::parse(text).map_err(|_| ControlError::CorruptMetadata)?;
        return Ok(ProvisioningKey::Op);
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/catalog/provisioning/") {
        return if rest == index_hex.as_bytes() {
            Ok(ProvisioningKey::Provisioning)
        } else {
            Err(ControlError::CorruptMetadata)
        };
    }
    for (prefix, grant) in [
        (b"/quervant/v1/publication/grants/".as_slice(), true),
        (b"/quervant/v1/publication/recovery/".as_slice(), false),
    ] {
        if let Some(rest) = key.strip_prefix(prefix) {
            let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
            let (id, shard) = text.split_once('/').ok_or(ControlError::CorruptMetadata)?;
            if id != index_hex {
                return Err(ControlError::CorruptMetadata);
            }
            let shard = exact_hex_u32(shard).ok_or(ControlError::CorruptMetadata)?;
            return Ok(if grant {
                ProvisioningKey::Grant(shard)
            } else {
                ProvisioningKey::Recovery(shard)
            });
        }
    }
    Err(ControlError::CorruptMetadata)
}

/// A provisioning transaction admitted only for the three prescribed shapes.
///
/// It is deliberately a separate type from [`ControlTxn`]: the ordinary control
/// transaction keeps its three-write cap and control-only key policy, while this
/// route may write the exact catalog/provisioning/publication-domain keys its
/// variant requires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProvisioningTxn {
    pub(crate) kind: ProvisioningKind,
    pub(crate) index: IndexId,
    pub(crate) operation: ProvisioningOperationId,
    pub(crate) shard: Option<u32>,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl ProvisioningTxn {
    /// Validate the variant-specific compare/write policy and hard bounds.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        if self.compares.is_empty() || self.compares.len() > MAX_CONTROL_COMPARES {
            return Err(ControlError::CorruptMetadata);
        }
        match (self.kind, self.shard) {
            (ProvisioningKind::Progress, Some(shard))
                if shard < crate::catalog::types::MAX_SHARD_COUNT => {}
            (ProvisioningKind::Progress, _) => return Err(ControlError::CorruptMetadata),
            (ProvisioningKind::Begin | ProvisioningKind::Finish, None) => {}
            (ProvisioningKind::Begin | ProvisioningKind::Finish, Some(_)) => {
                return Err(ControlError::CorruptMetadata);
            }
        }
        let max_writes = match self.kind {
            ProvisioningKind::Begin => MAX_PROVISIONING_BEGIN_WRITES,
            ProvisioningKind::Progress | ProvisioningKind::Finish => MAX_PROVISIONING_WRITES,
        };
        if self.writes.is_empty() || self.writes.len() > max_writes {
            return Err(ControlError::CorruptMetadata);
        }
        let mut total = 0usize;
        let mut seen_compares: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            let kind = classify_provisioning_key(key, self.index)?;
            let admitted = match self.kind {
                ProvisioningKind::Begin => matches!(
                    kind,
                    ProvisioningKey::Meta
                        | ProvisioningKey::Term
                        | ProvisioningKey::State
                        | ProvisioningKey::Leader
                        | ProvisioningKey::Index
                        | ProvisioningKey::Schema
                        | ProvisioningKey::Name
                        | ProvisioningKey::Op
                        | ProvisioningKey::Provisioning
                ),
                ProvisioningKind::Progress => match kind {
                    ProvisioningKey::Grant(shard) | ProvisioningKey::Recovery(shard) => {
                        Some(shard) == self.shard
                    }
                    ProvisioningKey::Meta
                    | ProvisioningKey::Term
                    | ProvisioningKey::State
                    | ProvisioningKey::Leader
                    | ProvisioningKey::Index
                    | ProvisioningKey::Schema
                    | ProvisioningKey::Provisioning => true,
                    _ => false,
                },
                ProvisioningKind::Finish => matches!(
                    kind,
                    ProvisioningKey::Meta
                        | ProvisioningKey::Term
                        | ProvisioningKey::State
                        | ProvisioningKey::Leader
                        | ProvisioningKey::Index
                        | ProvisioningKey::Schema
                        | ProvisioningKey::Op
                        | ProvisioningKey::Provisioning
                ),
            };
            if !admitted {
                return Err(ControlError::CorruptMetadata);
            }
            match compare {
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ValueEq(_, value) => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected <= 0 || !matches!(kind, ProvisioningKey::Leader) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixVersionZero(_) => {
                    return Err(ControlError::CorruptMetadata);
                }
                ControlCompare::PrefixModRevisionBefore { .. } => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            let identity = (compare.kind_tag(), key.to_vec());
            if seen_compares.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen_compares.push(identity);
        }

        let mut written: Vec<Vec<u8>> = Vec::with_capacity(self.writes.len());
        let mut classes: Vec<ProvisioningKey> = Vec::with_capacity(self.writes.len());
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            let kind = classify_provisioning_key(key, self.index)?;
            if written.iter().any(|existing| existing == key) {
                return Err(ControlError::CorruptMetadata);
            }
            written.push(key.to_vec());
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            match write {
                ControlWrite::Put { value, lease, .. } => {
                    // Provisioning, catalog and publication-domain records are
                    // durable and never lease-bound.
                    if lease.is_some() || value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlWrite::DeleteExact(_) => return Err(ControlError::CorruptMetadata),
            }
            let admitted = match self.kind {
                ProvisioningKind::Begin => matches!(
                    kind,
                    ProvisioningKey::Meta
                        | ProvisioningKey::Index
                        | ProvisioningKey::Provisioning
                        | ProvisioningKey::Op
                ),
                ProvisioningKind::Progress => match kind {
                    ProvisioningKey::Grant(shard) | ProvisioningKey::Recovery(shard) => {
                        Some(shard) == self.shard
                    }
                    ProvisioningKey::Provisioning => true,
                    _ => false,
                },
                ProvisioningKind::Finish => matches!(
                    kind,
                    ProvisioningKey::Meta | ProvisioningKey::Index | ProvisioningKey::Op
                ),
            };
            if !admitted {
                return Err(ControlError::CorruptMetadata);
            }
            classes.push(kind);
        }

        // Variant-specific write shape: exactly the records that variant may
        // create. No attempt to rewrite or delete an established domain exists.
        let count =
            |wanted: fn(&ProvisioningKey) -> bool| classes.iter().filter(|k| wanted(k)).count();
        let is_meta = |k: &ProvisioningKey| matches!(k, ProvisioningKey::Meta);
        let is_index = |k: &ProvisioningKey| matches!(k, ProvisioningKey::Index);
        let is_ops = |k: &ProvisioningKey| matches!(k, ProvisioningKey::Op);
        let is_provisioning = |k: &ProvisioningKey| matches!(k, ProvisioningKey::Provisioning);
        let is_domain = |k: &ProvisioningKey| {
            matches!(k, ProvisioningKey::Grant(_) | ProvisioningKey::Recovery(_))
        };
        match self.kind {
            ProvisioningKind::Begin | ProvisioningKind::Finish => {
                if self.writes.len()
                    != 3 + usize::from(matches!(self.kind, ProvisioningKind::Begin))
                    || count(is_meta) != 1
                    || count(is_index) != 1
                    || count(is_ops) != 1
                    || count(is_provisioning)
                        != usize::from(matches!(self.kind, ProvisioningKind::Begin))
                    || count(is_domain) != 0
                {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ProvisioningKind::Progress => {
                if count(is_provisioning) != 1 || count(is_domain) > 2 {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(())
    }

    /// The exact wire comparisons/writes (used by both backends).
    pub(crate) fn parts(&self) -> (&[ControlCompare], &[ControlWrite]) {
        (&self.compares, &self.writes)
    }
}

// ---------------------------------------------------------------------------
// Writer-grant allocation transaction route (D04-D).
// ---------------------------------------------------------------------------

/// The exact allowed key classes for one grant-allocation transaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GrantKey {
    Meta,
    Term,
    State,
    Leader,
    Epoch,
    Live,
    Provisioning,
    Grant,
    Recovery,
}

/// Classify one exact grant-allocation key. Anything else is rejected.
fn classify_grant_key(key: &[u8], shard: LogicalShardId) -> ControlResult<GrantKey> {
    if let Ok(kind) = classify_control_key(key) {
        return Ok(match kind {
            ControlKeyKind::ExternalMeta => GrantKey::Meta,
            ControlKeyKind::Term => GrantKey::Term,
            ControlKeyKind::State => GrantKey::State,
            ControlKeyKind::Leader => GrantKey::Leader,
            ControlKeyKind::Epoch => GrantKey::Epoch,
            ControlKeyKind::Live => GrantKey::Live,
        });
    }
    if key == crate::catalog::store::provisioning_key(shard.index()) {
        return Ok(GrantKey::Provisioning);
    }
    if key == crate::catalog::store::grant_key(shard) {
        return Ok(GrantKey::Grant);
    }
    if key == crate::catalog::store::recovery_key(shard) {
        return Ok(GrantKey::Recovery);
    }
    Err(ControlError::CorruptMetadata)
}

/// One writer-grant allocation transaction.
///
/// It admits exactly one unleased replacement of the canonical grant record for
/// the requested shard and no delete, recovery write, pointer write or arbitrary
/// publication key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrantTxn {
    pub(crate) shard: LogicalShardId,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
    /// D05 mode: the exact cluster whose enrolment denials are compared absent.
    pub(crate) d05_cluster: Option<[u8; 16]>,
}

impl GrantTxn {
    /// Validate the exact grant route policy and hard bounds.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        if self.compares.is_empty() || self.compares.len() > MAX_GRANT_COMPARES {
            return Err(ControlError::CorruptMetadata);
        }
        if self.writes.len() != MAX_GRANT_WRITES {
            return Err(ControlError::CorruptMetadata);
        }
        // The D05 denial guard is bound to the exact participant decoded from
        // the canonical grant write, never to a caller-supplied node set.
        let expected_denial = match self.d05_cluster {
            Some(cluster) => {
                let ControlWrite::Put { value, .. } = &self.writes[0] else {
                    return Err(ControlError::CorruptMetadata);
                };
                let allocation =
                    GrantAllocation::decode(value).map_err(|_| ControlError::CorruptMetadata)?;
                if allocation.cluster_id != self.shard.cluster()
                    || allocation.index_id != self.shard.index()
                    || allocation.shard != self.shard.shard()
                {
                    return Err(ControlError::CorruptMetadata);
                }
                let grant = allocation.grant.ok_or(ControlError::CorruptMetadata)?;
                let node = NodeId::new(grant.node).map_err(|_| ControlError::CorruptMetadata)?;
                let incarnation = Incarnation::decode(grant.incarnation)?;
                Some(denial_key(&cluster, node, incarnation))
            }
            None => None,
        };
        let mut denial_compares = 0usize;
        let mut total = 0usize;
        let mut seen_compares: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            if let Some(cluster) = self.d05_cluster
                && key.starts_with(ENROLLMENT_PREFIX)
            {
                match classify_enrollment_key(key, &cluster)? {
                    EnrollmentKey::Denial(..) => {
                        if !matches!(compare, ControlCompare::VersionEq(_, 0)) {
                            return Err(ControlError::CorruptMetadata);
                        }
                        if expected_denial.as_deref() != Some(key) {
                            return Err(ControlError::CorruptMetadata);
                        }
                        denial_compares += 1;
                    }
                    _ => return Err(ControlError::CorruptMetadata),
                }
                let identity = (compare.kind_tag(), key.to_vec());
                if seen_compares.contains(&identity) {
                    return Err(ControlError::CorruptMetadata);
                }
                seen_compares.push(identity);
                continue;
            }
            let kind = classify_grant_key(key, self.shard)?;
            match compare {
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ValueEq(_, value) => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected <= 0 || !matches!(kind, GrantKey::Leader | GrantKey::Live) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixVersionZero(_) => {
                    return Err(ControlError::CorruptMetadata);
                }
                ControlCompare::PrefixModRevisionBefore { .. } => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            let identity = (compare.kind_tag(), key.to_vec());
            if seen_compares.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen_compares.push(identity);
        }

        let canonical = crate::catalog::store::grant_key(self.shard);
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            if *key != canonical || classify_grant_key(key, self.shard)? != GrantKey::Grant {
                return Err(ControlError::CorruptMetadata);
            }
            match write {
                ControlWrite::Put { value, lease, .. } => {
                    if lease.is_some() || value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlWrite::DeleteExact(_) => return Err(ControlError::CorruptMetadata),
            }
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        if self.d05_cluster.is_some() && denial_compares != 1 {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(())
    }

    /// The exact wire comparisons/writes (used by both backends).
    pub(crate) fn parts(&self) -> (&[ControlCompare], &[ControlWrite]) {
        (&self.compares, &self.writes)
    }
}

// ---------------------------------------------------------------------------
// Recovery-phase transaction route (D04-H).
// ---------------------------------------------------------------------------

/// One admitted recovery-phase transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecoveryKind {
    /// Close ordinary admission: write the `FENCING` gate only.
    Close,
    /// Confirm the barrier and reset the existing allocation domain atomically.
    Reconcile,
    /// Record that the target allocation has been confirmed: gate only.
    Finishing,
    /// Reopen ordinary admission after the exact `NORMAL` pointer: gate only.
    Reopen,
}

impl RecoveryKind {
    fn writes(self) -> usize {
        match self {
            Self::Close | Self::Finishing | Self::Reopen => 1,
            Self::Reconcile => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryKey {
    Meta,
    Term,
    State,
    Leader,
    Provisioning,
    Grant,
    Recovery,
}

fn classify_recovery_key(key: &[u8], shard: LogicalShardId) -> ControlResult<RecoveryKey> {
    if let Ok(kind) = classify_control_key(key) {
        return Ok(match kind {
            ControlKeyKind::ExternalMeta => RecoveryKey::Meta,
            ControlKeyKind::Term => RecoveryKey::Term,
            ControlKeyKind::State => RecoveryKey::State,
            ControlKeyKind::Leader => RecoveryKey::Leader,
            ControlKeyKind::Epoch | ControlKeyKind::Live => {
                return Err(ControlError::CorruptMetadata);
            }
        });
    }
    if key == crate::catalog::store::provisioning_key(shard.index()) {
        return Ok(RecoveryKey::Provisioning);
    }
    if key == crate::catalog::store::grant_key(shard) {
        return Ok(RecoveryKey::Grant);
    }
    if key == crate::catalog::store::recovery_key(shard) {
        return Ok(RecoveryKey::Recovery);
    }
    Err(ControlError::CorruptMetadata)
}

/// One recovery-phase transaction over exactly one shard's canonical keys.
///
/// The route admits only the gate write, or the gate plus the existing
/// allocation reset for `Reconcile`. Both domains and the pinned catalog,
/// provisioning progress and term/state/leader lease must be compared by exact
/// value and modification revision. No delete, unrelated key, absent-key
/// recreation or lease-bound write is reachable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecoveryTxn {
    pub(crate) kind: RecoveryKind,
    pub(crate) shard: LogicalShardId,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl RecoveryTxn {
    pub(crate) fn validate(&self) -> ControlResult<()> {
        if self.compares.is_empty() || self.compares.len() > MAX_RECOVERY_COMPARES {
            return Err(ControlError::CorruptMetadata);
        }
        if self.writes.len() != self.kind.writes() || self.writes.len() > MAX_RECOVERY_WRITES {
            return Err(ControlError::CorruptMetadata);
        }
        let mut total = 0usize;
        let mut seen_compares: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        let mut classes: Vec<RecoveryKey> = Vec::with_capacity(self.compares.len());
        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            let kind = classify_recovery_key(key, self.shard)?;
            match compare {
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::ValueEq(_, value) => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected <= 0 || !matches!(kind, RecoveryKey::Leader) {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixVersionZero(_) => {
                    return Err(ControlError::CorruptMetadata);
                }
                ControlCompare::PrefixModRevisionBefore { .. } => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            let identity = (compare.kind_tag(), key.to_vec());
            if seen_compares.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen_compares.push(identity);
            classes.push(kind);
        }
        // Both domains and every pin must be explicitly observed, never inferred
        // from an absence or a stale revision.
        for wanted in [
            RecoveryKey::Meta,
            RecoveryKey::Term,
            RecoveryKey::State,
            RecoveryKey::Leader,
            RecoveryKey::Provisioning,
            RecoveryKey::Grant,
            RecoveryKey::Recovery,
        ] {
            if !classes.contains(&wanted) {
                return Err(ControlError::CorruptMetadata);
            }
        }
        // Every pin has one exact compare shape; an absent-key substitute or a
        // duplicate of a different kind is corruption, not a weaker guard.
        for wanted in [
            RecoveryKey::Meta,
            RecoveryKey::Term,
            RecoveryKey::State,
            RecoveryKey::Provisioning,
        ] {
            if compared_value(&self.compares, &classes, wanted)?.is_none() {
                return Err(ControlError::CorruptMetadata);
            }
        }
        validate_leader_guard(&self.compares, &classes)?;
        let source_allocation_bytes = compared_value(&self.compares, &classes, RecoveryKey::Grant)?
            .ok_or(ControlError::CorruptMetadata)?;
        let source_gate_bytes = compared_value(&self.compares, &classes, RecoveryKey::Recovery)?
            .ok_or(ControlError::CorruptMetadata)?;
        let source_allocation = GrantAllocation::decode(source_allocation_bytes)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let source_gate = RecoveryControl::decode(source_gate_bytes)
            .map_err(|_| ControlError::CorruptMetadata)?;
        ensure_allocation_shard(self.shard, &source_allocation)?;
        ensure_gate_shard(self.shard, &source_gate)?;

        let gate = crate::catalog::store::recovery_key(self.shard);
        let allocation = crate::catalog::store::grant_key(self.shard);
        let mut wrote_gate = false;
        let mut wrote_allocation = false;
        let mut written_gate: Option<RecoveryControl> = None;
        let mut written_allocation: Option<GrantAllocation> = None;
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            let kind = classify_recovery_key(key, self.shard)?;
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            match write {
                ControlWrite::Put { value, lease, .. } => {
                    if lease.is_some() || value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                    if *key == gate {
                        written_gate = Some(
                            RecoveryControl::decode(value)
                                .map_err(|_| ControlError::CorruptMetadata)?,
                        );
                    } else if *key == allocation {
                        written_allocation = Some(
                            GrantAllocation::decode(value)
                                .map_err(|_| ControlError::CorruptMetadata)?,
                        );
                    }
                }
                ControlWrite::DeleteExact(_) => return Err(ControlError::CorruptMetadata),
            }
            if *key == gate {
                if wrote_gate {
                    return Err(ControlError::CorruptMetadata);
                }
                wrote_gate = true;
                if kind != RecoveryKey::Recovery {
                    return Err(ControlError::CorruptMetadata);
                }
            } else if *key == allocation {
                if wrote_allocation || self.kind != RecoveryKind::Reconcile {
                    return Err(ControlError::CorruptMetadata);
                }
                wrote_allocation = true;
                if kind != RecoveryKey::Grant {
                    return Err(ControlError::CorruptMetadata);
                }
            } else {
                return Err(ControlError::CorruptMetadata);
            }
        }
        if !wrote_gate
            || (self.kind == RecoveryKind::Reconcile && !wrote_allocation)
            || (self.kind != RecoveryKind::Reconcile && wrote_allocation)
        {
            return Err(ControlError::CorruptMetadata);
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::CorruptMetadata);
        }
        let written_gate = written_gate.ok_or(ControlError::CorruptMetadata)?;
        ensure_gate_shard(self.shard, &written_gate)?;
        if let Some(written_allocation) = &written_allocation {
            ensure_allocation_shard(self.shard, written_allocation)?;
        }
        validate_recovery_transition(
            self.kind,
            &source_gate,
            &source_allocation,
            &written_gate,
            written_allocation.as_ref(),
        )
    }

    /// The exact wire comparisons/writes (used by both backends).
    pub(crate) fn parts(&self) -> (&[ControlCompare], &[ControlWrite]) {
        (&self.compares, &self.writes)
    }
}

/// Return the single compared value for one key class.
///
/// Every key class in a recovery transaction must be guarded by exactly one
/// `ValueEq` and one positive `ModRevisionEq`; any other compare on that key,
/// including an absent-key `VersionEq` substitute, is corruption.
fn compared_value<'a>(
    compares: &'a [ControlCompare],
    classes: &[RecoveryKey],
    wanted: RecoveryKey,
) -> ControlResult<Option<&'a [u8]>> {
    let mut value: Option<&'a [u8]> = None;
    let mut revision_seen = false;
    for (index, compare) in compares.iter().enumerate() {
        if classes[index] != wanted {
            continue;
        }
        match compare {
            ControlCompare::ValueEq(_, bytes) => {
                if value.replace(bytes).is_some() {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            ControlCompare::ModRevisionEq(..) => {
                if revision_seen {
                    return Err(ControlError::CorruptMetadata);
                }
                revision_seen = true;
            }
            _ => return Err(ControlError::CorruptMetadata),
        }
    }
    if !revision_seen {
        return Err(ControlError::CorruptMetadata);
    }
    Ok(value)
}

/// Require the exact leader guard shape: either the absent-key compare or the
/// present leader value/revision/lease triple.
fn validate_leader_guard(
    compares: &[ControlCompare],
    classes: &[RecoveryKey],
) -> ControlResult<()> {
    let mut value_seen = false;
    let mut revision_seen = false;
    let mut lease_seen = false;
    let mut absent_seen = false;
    for (index, compare) in compares.iter().enumerate() {
        if classes[index] != RecoveryKey::Leader {
            continue;
        }
        match compare {
            ControlCompare::VersionEq(_, 0) => {
                if absent_seen {
                    return Err(ControlError::CorruptMetadata);
                }
                absent_seen = true;
            }
            ControlCompare::VersionEq(..) => return Err(ControlError::CorruptMetadata),
            ControlCompare::ModRevisionEq(..) => {
                if revision_seen {
                    return Err(ControlError::CorruptMetadata);
                }
                revision_seen = true;
            }
            ControlCompare::ValueEq(..) => {
                if value_seen {
                    return Err(ControlError::CorruptMetadata);
                }
                value_seen = true;
            }
            ControlCompare::LeaseEq(..) => {
                if lease_seen {
                    return Err(ControlError::CorruptMetadata);
                }
                lease_seen = true;
            }
            ControlCompare::PrefixVersionZero(_)
            | ControlCompare::PrefixModRevisionBefore { .. } => {
                return Err(ControlError::CorruptMetadata);
            }
        }
    }
    let absent = absent_seen && !value_seen && !revision_seen && !lease_seen;
    let present = !absent_seen && value_seen && revision_seen && lease_seen;
    if absent || present {
        Ok(())
    } else {
        Err(ControlError::CorruptMetadata)
    }
}

fn ensure_gate_shard(shard: LogicalShardId, gate: &RecoveryControl) -> ControlResult<()> {
    if gate.cluster_id == shard.cluster()
        && gate.index_id == shard.index()
        && gate.shard == shard.shard()
    {
        Ok(())
    } else {
        Err(ControlError::CorruptMetadata)
    }
}

fn ensure_allocation_shard(
    shard: LogicalShardId,
    allocation: &GrantAllocation,
) -> ControlResult<()> {
    if allocation.cluster_id == shard.cluster()
        && allocation.index_id == shard.index()
        && allocation.shard == shard.shard()
    {
        Ok(())
    } else {
        Err(ControlError::CorruptMetadata)
    }
}

/// Decode one bound operation pair from a canonical gate record.
fn recovery_pair(gate: &RecoveryControl) -> ControlResult<RecoveryOperationId> {
    gate.operation()
        .and_then(|bytes| RecoveryOperationId::from_bytes(bytes).ok())
        .ok_or(ControlError::CorruptMetadata)
}

/// Enforce exactly the four authorized recovery transitions before submission.
///
/// The compared gate/allocation pair and the proposed writes must agree on one
/// checked source/target pair and one phase step. A phase skip or reversal, a
/// different target, a populated reset, a foreign pair or a source/target
/// generation disagreement is corruption at this boundary.
fn validate_recovery_transition(
    kind: RecoveryKind,
    source_gate: &RecoveryControl,
    source_allocation: &GrantAllocation,
    written_gate: &RecoveryControl,
    written_allocation: Option<&GrantAllocation>,
) -> ControlResult<()> {
    match kind {
        RecoveryKind::Close => {
            if source_gate.phase != PHASE_NORMAL || source_gate.effective_generation == 0 {
                return Err(ControlError::CorruptMetadata);
            }
            let source = source_gate.effective_generation;
            match source_gate.operation() {
                None => {
                    if source != INITIAL_RECOVERY_GENERATION {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                Some(_) => {
                    let previous = recovery_pair(source_gate)?;
                    if source == INITIAL_RECOVERY_GENERATION || previous.target().get() != source {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
            }
            if source_allocation.recovery_generation != source {
                return Err(ControlError::CorruptMetadata);
            }
            let operation = recovery_pair(written_gate)?;
            if written_gate.phase != PHASE_FENCING
                || written_gate.effective_generation != source
                || operation.source().get() != source
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_allocation.is_some() {
                return Err(ControlError::CorruptMetadata);
            }
            Ok(())
        }
        RecoveryKind::Reconcile => {
            if source_gate.phase != PHASE_FENCING {
                return Err(ControlError::CorruptMetadata);
            }
            let operation = recovery_pair(source_gate)?;
            let source = operation.source().get();
            let target = operation.target().get();
            if source_gate.effective_generation != source
                || source_allocation.recovery_generation != source
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_gate.operation() != source_gate.operation()
                || written_gate.phase != PHASE_RECONCILING
                || written_gate.effective_generation != target
            {
                return Err(ControlError::CorruptMetadata);
            }
            let written_allocation = written_allocation.ok_or(ControlError::CorruptMetadata)?;
            if written_allocation.recovery_generation != target || !written_allocation.is_empty() {
                return Err(ControlError::CorruptMetadata);
            }
            Ok(())
        }
        RecoveryKind::Finishing => {
            if source_gate.phase != PHASE_RECONCILING {
                return Err(ControlError::CorruptMetadata);
            }
            let operation = recovery_pair(source_gate)?;
            let target = operation.target().get();
            if source_gate.effective_generation != target
                || source_allocation.recovery_generation != target
                || !source_allocation.is_empty()
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_gate.operation() != source_gate.operation()
                || written_gate.phase != PHASE_FINISHING
                || written_gate.effective_generation != target
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_allocation.is_some() {
                return Err(ControlError::CorruptMetadata);
            }
            Ok(())
        }
        RecoveryKind::Reopen => {
            if source_gate.phase != PHASE_FINISHING {
                return Err(ControlError::CorruptMetadata);
            }
            let operation = recovery_pair(source_gate)?;
            let target = operation.target().get();
            if source_gate.effective_generation != target
                || source_allocation.recovery_generation != target
                || !source_allocation.is_empty()
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_gate.operation() != source_gate.operation()
                || written_gate.phase != PHASE_NORMAL
                || written_gate.effective_generation != target
            {
                return Err(ControlError::CorruptMetadata);
            }
            if written_allocation.is_some() {
                return Err(ControlError::CorruptMetadata);
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// D05 enrolment transaction route.
// ---------------------------------------------------------------------------

/// Maximum compares in one enrolment transaction.
pub(crate) const MAX_ENROLLMENT_COMPARES: usize = 32;
/// Maximum writes in one enrolment transaction (three indexes plus the count).
pub(crate) const MAX_ENROLLMENT_WRITES: usize = 4;

/// The three admitted enrolment transaction shapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EnrollmentKind {
    /// Create the one zero-count record in an empty namespace.
    Bootstrap,
    /// Create the three identical indexes plus one counted increment.
    Bind,
    /// Append one complete unleased denial.
    Deny,
}

/// One admitted enrolment transaction with an empty failure branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnrollmentTxn {
    pub(crate) kind: EnrollmentKind,
    pub(crate) cluster: [u8; 16],
    pub(crate) native: u64,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

fn compares_for<'a>(compares: &'a [ControlCompare], key: &[u8]) -> Vec<&'a ControlCompare> {
    compares
        .iter()
        .filter(|compare| compare.key() == key)
        .collect()
}

/// Require exactly one nonempty value compare and one positive revision compare.
fn guard_value_and_revision<'a>(
    compares: &'a [ControlCompare],
    key: &[u8],
) -> ControlResult<&'a [u8]> {
    let mut value: Option<&'a [u8]> = None;
    let mut revision = false;
    for compare in compares_for(compares, key) {
        match compare {
            ControlCompare::ValueEq(_, bytes) if value.is_none() && !bytes.is_empty() => {
                value = Some(bytes.as_slice());
            }
            ControlCompare::ModRevisionEq(_, expected) if !revision && *expected > 0 => {
                revision = true;
            }
            _ => return Err(ControlError::CorruptMetadata),
        }
    }
    match (value, revision) {
        (Some(value), true) => Ok(value),
        _ => Err(ControlError::CorruptMetadata),
    }
}

/// Require exactly value + positive revision + positive lease compares.
fn guard_value_revision_lease<'a>(
    compares: &'a [ControlCompare],
    key: &[u8],
) -> ControlResult<(&'a [u8], i64)> {
    let mut value: Option<&'a [u8]> = None;
    let mut revision = false;
    let mut lease: Option<i64> = None;
    for compare in compares_for(compares, key) {
        match compare {
            ControlCompare::ValueEq(_, bytes) if value.is_none() && !bytes.is_empty() => {
                value = Some(bytes.as_slice());
            }
            ControlCompare::ModRevisionEq(_, expected) if !revision && *expected > 0 => {
                revision = true;
            }
            ControlCompare::LeaseEq(_, expected) if lease.is_none() && *expected > 0 => {
                lease = Some(*expected);
            }
            _ => return Err(ControlError::CorruptMetadata),
        }
    }
    match (value, revision, lease) {
        (Some(value), true, Some(lease)) => Ok((value, lease)),
        _ => Err(ControlError::CorruptMetadata),
    }
}

/// Require exactly value + positive revision + the exact count version.
fn guard_value_revision_version<'a>(
    compares: &'a [ControlCompare],
    key: &[u8],
) -> ControlResult<(&'a [u8], i64)> {
    let mut value: Option<&'a [u8]> = None;
    let mut revision = false;
    let mut version: Option<i64> = None;
    for compare in compares_for(compares, key) {
        match compare {
            ControlCompare::ValueEq(_, bytes) if value.is_none() && !bytes.is_empty() => {
                value = Some(bytes.as_slice());
            }
            ControlCompare::ModRevisionEq(_, expected) if !revision && *expected > 0 => {
                revision = true;
            }
            ControlCompare::VersionEq(_, expected) if version.is_none() && *expected >= 0 => {
                version = Some(*expected);
            }
            _ => return Err(ControlError::CorruptMetadata),
        }
    }
    match (value, revision, version) {
        (Some(value), true, Some(version)) => Ok((value, version)),
        _ => Err(ControlError::CorruptMetadata),
    }
}

/// Require exactly one `VersionEq(key, 0)` absence compare.
fn guard_absent(compares: &[ControlCompare], key: &[u8]) -> ControlResult<()> {
    match compares_for(compares, key).as_slice() {
        [ControlCompare::VersionEq(_, 0)] => Ok(()),
        _ => Err(ControlError::CorruptMetadata),
    }
}

/// Require exactly one prefix-wide absence compare for the enrolment namespace.
fn guard_absent_prefix(compares: &[ControlCompare], prefix: &[u8]) -> ControlResult<()> {
    let mut found = false;
    for compare in compares {
        if let ControlCompare::PrefixVersionZero(bytes) = compare {
            if found || bytes.as_slice() != prefix {
                return Err(ControlError::CorruptMetadata);
            }
            found = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(ControlError::CorruptMetadata)
    }
}

/// Require either the absent-key leader compare or the present value/revision/
/// lease triple and nothing else on the leader key.
fn guard_leader(compares: &[ControlCompare]) -> ControlResult<()> {
    let key = leader_key();
    let found = compares_for(compares, &key);
    if found.len() == 1 && matches!(found[0], ControlCompare::VersionEq(_, 0)) {
        return Ok(());
    }
    guard_value_revision_lease(compares, &key).map(|_| ())
}

fn exact_write_count(value: &[u8], cluster: &[u8; 16], native: u64) -> ControlResult<u32> {
    let count = crate::enrollment::decode_count(value, cluster, native)?;
    if count > MAX_ENROLMENTS {
        return Err(ControlError::LimitExceeded);
    }
    Ok(count)
}

impl EnrollmentTxn {
    /// Validate the exact route policy, key grammar and record relationships.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        if self.compares.is_empty() || self.compares.len() > MAX_ENROLLMENT_COMPARES {
            return Err(ControlError::CorruptMetadata);
        }
        if self.writes.is_empty() || self.writes.len() > MAX_ENROLLMENT_WRITES {
            return Err(ControlError::CorruptMetadata);
        }
        let cluster = self.cluster;
        let mut total = 0usize;
        let mut seen: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            match compare {
                ControlCompare::ValueEq(_, value) => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixVersionZero(prefix) => {
                    if self.kind != EnrollmentKind::Bootstrap
                        || prefix.as_slice() != crate::enrollment::prefix(&cluster)
                    {
                        return Err(ControlError::CorruptMetadata);
                    }
                }
                ControlCompare::PrefixModRevisionBefore { .. } => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
            if !matches!(compare, ControlCompare::PrefixVersionZero(_)) {
                if key.starts_with(ENROLLMENT_PREFIX) {
                    match classify_enrollment_key(key, &cluster)? {
                        EnrollmentKey::Count if self.kind == EnrollmentKind::Bootstrap => {
                            if !matches!(compare, ControlCompare::VersionEq(_, 0)) {
                                return Err(ControlError::CorruptMetadata);
                            }
                        }
                        EnrollmentKey::Count
                        | EnrollmentKey::Principal(_)
                        | EnrollmentKey::Leaf(_)
                        | EnrollmentKey::Node(..)
                        | EnrollmentKey::Denial(..)
                            if self.kind != EnrollmentKind::Bootstrap => {}
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                } else {
                    match classify_control_key(key)? {
                        ControlKeyKind::Epoch | ControlKeyKind::Live
                            if self.kind == EnrollmentKind::Bind => {}
                        ControlKeyKind::Epoch | ControlKeyKind::Live => {
                            return Err(ControlError::CorruptMetadata);
                        }
                        _ => {}
                    }
                }
            }
            let identity = (compare.kind_tag(), key.to_vec());
            if seen.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen.push(identity);
        }

        let mut written: Vec<(EnrollmentKey, &[u8], &[u8])> = Vec::with_capacity(self.writes.len());
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES || !key.starts_with(ENROLLMENT_PREFIX) {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::CorruptMetadata)?;
            let classified = classify_enrollment_key(key, &cluster)?;
            match write {
                ControlWrite::Put {
                    value, lease: None, ..
                } => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::CorruptMetadata)?;
                    written.push((classified, key, value));
                }
                ControlWrite::Put { .. } | ControlWrite::DeleteExact(_) => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::CorruptMetadata);
        }

        match self.kind {
            EnrollmentKind::Bootstrap => self.validate_bootstrap(&written),
            EnrollmentKind::Bind => self.validate_bind(&written),
            EnrollmentKind::Deny => self.validate_deny(&written),
        }
    }

    fn validate_common_leader(&self) -> ControlResult<()> {
        guard_value_and_revision(&self.compares, CATALOG_META_KEY)?;
        guard_value_and_revision(&self.compares, &term_key())?;
        guard_value_and_revision(&self.compares, &state_key())?;
        guard_leader(&self.compares)?;
        Ok(())
    }

    fn validate_bootstrap(&self, written: &[(EnrollmentKey, &[u8], &[u8])]) -> ControlResult<()> {
        self.validate_common_leader()?;
        guard_absent_prefix(&self.compares, &crate::enrollment::prefix(&self.cluster))?;
        guard_absent(&self.compares, &count_key(&self.cluster))?;
        if written.len() != 1 {
            return Err(ControlError::CorruptMetadata);
        }
        let (classified, key, value) = &written[0];
        if *classified != EnrollmentKey::Count || *key != count_key(&self.cluster) {
            return Err(ControlError::CorruptMetadata);
        }
        if exact_write_count(value, &self.cluster, self.native)? != 0 {
            return Err(ControlError::CorruptMetadata);
        }
        Ok(())
    }

    fn validate_bind(&self, written: &[(EnrollmentKey, &[u8], &[u8])]) -> ControlResult<()> {
        self.validate_common_leader()?;
        let expected_count = count_key(&self.cluster);
        let (count_bytes, count_version) =
            guard_value_revision_version(&self.compares, &expected_count)?;
        let count = crate::enrollment::decode_count(count_bytes, &self.cluster, self.native)?;
        if count_version != i64::from(count) + 1 {
            return Err(ControlError::CorruptMetadata);
        }
        if count >= MAX_ENROLMENTS {
            return Err(ControlError::LimitExceeded);
        }
        if written.len() != MAX_ENROLLMENT_WRITES {
            return Err(ControlError::CorruptMetadata);
        }

        let mut principal: Option<(Vec<u8>, &[u8])> = None;
        let mut leaf: Option<([u8; 32], &[u8])> = None;
        let mut node: Option<(NodeId, Incarnation, &[u8])> = None;
        let mut counter: Option<&[u8]> = None;
        for (classified, key, value) in written {
            match classified {
                EnrollmentKey::Principal(bytes) => {
                    if *key != principal_key(&self.cluster, bytes)? || principal.is_some() {
                        return Err(ControlError::CorruptMetadata);
                    }
                    principal = Some((bytes.clone(), value));
                }
                EnrollmentKey::Leaf(fingerprint) => {
                    if *key != leaf_key(&self.cluster, fingerprint) || leaf.is_some() {
                        return Err(ControlError::CorruptMetadata);
                    }
                    leaf = Some((*fingerprint, value));
                }
                EnrollmentKey::Node(node_id, incarnation) => {
                    if *key != node_key(&self.cluster, *node_id, *incarnation) || node.is_some() {
                        return Err(ControlError::CorruptMetadata);
                    }
                    node = Some((*node_id, *incarnation, value));
                }
                EnrollmentKey::Count => {
                    if *key != expected_count || counter.is_some() {
                        return Err(ControlError::CorruptMetadata);
                    }
                    counter = Some(value);
                }
                EnrollmentKey::Denial(..) => return Err(ControlError::CorruptMetadata),
            }
        }
        let (
            (key_principal, principal_value),
            (fingerprint, leaf_value),
            (node_id, incarnation, node_value),
        ) = match (principal, leaf, node) {
            (Some(principal), Some(leaf), Some(node)) => (principal, leaf, node),
            _ => return Err(ControlError::CorruptMetadata),
        };
        let counter = counter.ok_or(ControlError::CorruptMetadata)?;
        if exact_write_count(counter, &self.cluster, self.native)? != count + 1 {
            return Err(ControlError::CorruptMetadata);
        }
        let record =
            crate::enrollment::decode_binding(principal_value, &self.cluster, self.native)?;
        if record.principal != key_principal
            || record.fingerprint != fingerprint
            || record.node != node_id
            || record.incarnation != incarnation
        {
            return Err(ControlError::CorruptMetadata);
        }
        for value in [leaf_value, node_value] {
            if value != principal_value {
                return Err(ControlError::CorruptMetadata);
            }
        }
        if crate::enrollment::encode_binding(&self.cluster, self.native, &record)?
            != principal_value
        {
            return Err(ControlError::CorruptMetadata);
        }

        let epoch = guard_value_and_revision(&self.compares, &epoch_key(record.node))?;
        let epoch_record = super::codec::decode_epoch(epoch, &self.cluster, self.native)?;
        if epoch_record.node_id != record.node || epoch_record.incarnation != record.incarnation {
            return Err(ControlError::CorruptMetadata);
        }
        let (live_bytes, lease) =
            guard_value_revision_lease(&self.compares, &live_key(record.node))?;
        let live = super::codec::decode_live(live_bytes, &self.cluster, self.native)?;
        if live.node_id != record.node
            || live.incarnation != record.incarnation
            || live.lease_id != lease
        {
            return Err(ControlError::CorruptMetadata);
        }
        guard_absent(
            &self.compares,
            &principal_key(&self.cluster, &record.principal)?,
        )?;
        guard_absent(
            &self.compares,
            &leaf_key(&self.cluster, &record.fingerprint),
        )?;
        guard_absent(
            &self.compares,
            &node_key(&self.cluster, record.node, record.incarnation),
        )?;
        let expected_denial = denial_key(&self.cluster, record.node, record.incarnation);
        guard_absent(&self.compares, &expected_denial)?;
        // Exactly the keys derived from this binding may appear, and no foreign
        // epoch/live guard for another node.
        let expected_epoch = epoch_key(record.node);
        let expected_live = live_key(record.node);
        let expected_principal = principal_key(&self.cluster, &record.principal)?;
        let expected_leaf = leaf_key(&self.cluster, &record.fingerprint);
        let expected_node = node_key(&self.cluster, record.node, record.incarnation);
        let allowed = [
            expected_count.as_slice(),
            expected_principal.as_slice(),
            expected_leaf.as_slice(),
            expected_node.as_slice(),
            expected_denial.as_slice(),
        ];
        for compare in &self.compares {
            let key = compare.key();
            if key.starts_with(ENROLLMENT_PREFIX) {
                if !allowed.contains(&key) {
                    return Err(ControlError::CorruptMetadata);
                }
            } else if !matches!(compare, ControlCompare::PrefixVersionZero(_))
                && matches!(
                    classify_control_key(key)?,
                    ControlKeyKind::Epoch | ControlKeyKind::Live
                )
                && key != expected_epoch
                && key != expected_live
            {
                return Err(ControlError::CorruptMetadata);
            }
        }
        Ok(())
    }

    fn validate_deny(&self, written: &[(EnrollmentKey, &[u8], &[u8])]) -> ControlResult<()> {
        self.validate_common_leader()?;
        if written.len() != 1 {
            return Err(ControlError::CorruptMetadata);
        }
        let (classified, key, value) = &written[0];
        let (node, incarnation) = match classified {
            EnrollmentKey::Denial(node, incarnation) => (*node, *incarnation),
            _ => return Err(ControlError::CorruptMetadata),
        };
        if *key != denial_key(&self.cluster, node, incarnation) {
            return Err(ControlError::CorruptMetadata);
        }
        let record = crate::enrollment::decode_denial(value, &self.cluster, self.native)?;
        if record.node != node || record.incarnation != incarnation {
            return Err(ControlError::CorruptMetadata);
        }
        if crate::enrollment::encode_denial(&self.cluster, self.native, &record)? != *value {
            return Err(ControlError::CorruptMetadata);
        }
        let binding = crate::enrollment::encode_binding(&self.cluster, self.native, &record)?;
        for derived in [
            principal_key(&self.cluster, &record.principal)?,
            leaf_key(&self.cluster, &record.fingerprint),
            node_key(&self.cluster, record.node, record.incarnation),
        ] {
            let bytes = guard_value_and_revision(&self.compares, &derived)?;
            if bytes != binding.as_slice() {
                return Err(ControlError::CorruptMetadata);
            }
        }
        let count = count_key(&self.cluster);
        let count_bytes = guard_value_and_revision(&self.compares, &count)?;
        let _ = crate::enrollment::decode_count(count_bytes, &self.cluster, self.native)?;
        let expected_denial = denial_key(&self.cluster, record.node, record.incarnation);
        guard_absent(&self.compares, &expected_denial)?;
        let pkey = principal_key(&self.cluster, &record.principal)?;
        let lkey = leaf_key(&self.cluster, &record.fingerprint);
        let nkey = node_key(&self.cluster, record.node, record.incarnation);
        for compare in &self.compares {
            let key = compare.key();
            if key.starts_with(ENROLLMENT_PREFIX)
                && ![
                    count.as_slice(),
                    pkey.as_slice(),
                    lkey.as_slice(),
                    nkey.as_slice(),
                    expected_denial.as_slice(),
                ]
                .contains(&key)
            {
                return Err(ControlError::CorruptMetadata);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// D05-H3 activation transaction route.
// ---------------------------------------------------------------------------

/// Exact allowed key classes for one activation transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivationKey {
    Meta,
    Term,
    State,
    Leader,
    Epoch(NodeId),
    Live(NodeId),
    Index,
    Name,
    Schema,
    Provisioning,
    Op,
    Denial(NodeId, Incarnation),
    GrantRange,
    RecoveryRange,
}

fn classify_activation_key(
    key: &[u8],
    cluster: &[u8; 16],
    index: IndexId,
) -> ControlResult<ActivationKey> {
    if key == CATALOG_META_KEY {
        return Ok(ActivationKey::Meta);
    }
    if key == b"/quervant/v1/control/term" {
        return Ok(ActivationKey::Term);
    }
    if key == b"/quervant/v1/control/state" {
        return Ok(ActivationKey::State);
    }
    if key == b"/quervant/v1/control/leader" {
        return Ok(ActivationKey::Leader);
    }
    if key == crate::catalog::store::activation_grant_prefix(index).as_slice() {
        return Ok(ActivationKey::GrantRange);
    }
    if key == crate::catalog::store::activation_recovery_prefix(index).as_slice() {
        return Ok(ActivationKey::RecoveryRange);
    }
    if let Some(rest) = key.strip_prefix(b"/quervant/v1/control/nodes/") {
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        if text.len() < 16 {
            return Err(ControlError::CorruptMetadata);
        }
        let (id, suffix) = text.split_at(16);
        let node = NodeId::parse(id).map_err(|_| ControlError::CorruptMetadata)?;
        return match suffix {
            "/epoch" => Ok(ActivationKey::Epoch(node)),
            "/live" => Ok(ActivationKey::Live(node)),
            _ => Err(ControlError::CorruptMetadata),
        };
    }
    if key == crate::catalog::store::index_key(index).as_slice() {
        return Ok(ActivationKey::Index);
    }
    if key == crate::catalog::store::provisioning_key(index).as_slice() {
        return Ok(ActivationKey::Provisioning);
    }
    if key.starts_with(b"/quervant/v1/catalog/ops/") {
        let _ = op_key_index(key)?;
        return Ok(ActivationKey::Op);
    }
    if key.starts_with(b"/quervant/v1/catalog/names/") {
        let text = std::str::from_utf8(&key[b"/quervant/v1/catalog/names/".len()..])
            .map_err(|_| ControlError::CorruptMetadata)?;
        IndexName::new(text).map_err(|_| ControlError::CorruptMetadata)?;
        return Ok(ActivationKey::Name);
    }
    if key.starts_with(b"/quervant/v1/catalog/schemas/") {
        let rest = &key[b"/quervant/v1/catalog/schemas/".len()..];
        let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
        let (id_text, version) = text.split_once('/').ok_or(ControlError::CorruptMetadata)?;
        let parsed = id_text
            .parse::<u64>()
            .map_err(|_| ControlError::CorruptMetadata)?;
        let expected_index = format!("{index}");
        if id_text != expected_index
            || exact_hex_u64(version).is_none_or(|value| value == 0)
            || parsed == 0
        {
            return Err(ControlError::CorruptMetadata);
        }
        return Ok(ActivationKey::Schema);
    }
    if key.starts_with(ENROLLMENT_PREFIX) {
        return match classify_enrollment_key(key, cluster)? {
            EnrollmentKey::Denial(node, incarnation) => {
                Ok(ActivationKey::Denial(node, incarnation))
            }
            _ => Err(ControlError::CorruptMetadata),
        };
    }
    Err(ControlError::CorruptMetadata)
}

fn op_key_index(key: &[u8]) -> ControlResult<OperationId> {
    let rest = key
        .strip_prefix(b"/quervant/v1/catalog/ops/")
        .ok_or(ControlError::CorruptMetadata)?;
    let text = std::str::from_utf8(rest).map_err(|_| ControlError::CorruptMetadata)?;
    OperationId::parse(text).map_err(|_| ControlError::CorruptMetadata)
}

/// One compact H2-selected reader assignment witness. It is derived only from
/// consumed H2 evidence and binds one canonical shard ordinal to the exact
/// Assign reader identity observed ready by the trusted producer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SelectedReaderWitness {
    pub(crate) shard: u32,
    pub(crate) node: NodeId,
    pub(crate) incarnation: Incarnation,
    pub(crate) assignment_revision: AssignmentRevision,
}

/// One validated D05-H3 activation transaction. This route is deliberately
/// distinct from the ordinary control, provisioning, grant and recovery routes:
/// it admits only the exact activation compare/denial/range guards and the
/// three durable catalog writes (meta, Active index and Activate receipt).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivationTxn {
    pub(crate) cluster: [u8; 16],
    pub(crate) native: u64,
    pub(crate) index: IndexId,
    pub(crate) operation: OperationId,
    pub(crate) provisioning_operation: ProvisioningOperationId,
    pub(crate) anchor_revision: i64,
    pub(crate) participants: Vec<(NodeId, Incarnation)>,
    pub(crate) selected_readers: Vec<SelectedReaderWitness>,
    pub(crate) compares: Vec<ControlCompare>,
    pub(crate) writes: Vec<ControlWrite>,
}

impl ActivationTxn {
    /// Validate the complete activation route independently of the builder.
    pub(crate) fn validate(&self) -> ControlResult<()> {
        let cluster_id =
            ClusterId::from_bytes(self.cluster).map_err(|_| ControlError::CorruptMetadata)?;
        if self.native == 0
            || self.compares.is_empty()
            || self.compares.len() > MAX_CONTROL_COMPARES
            || self.writes.len() != MAX_CONTROL_WRITES
            || self.participants.len() > MAX_NODES
            || self.selected_readers.len() > usize::try_from(MAX_TOTAL_SHARDS).unwrap_or(usize::MAX)
        {
            return Err(ControlError::CorruptMetadata);
        }
        if self.anchor_revision <= 0 {
            return Err(ControlError::CorruptMetadata);
        }
        let range_bound = self
            .anchor_revision
            .checked_add(1)
            .ok_or(ControlError::LimitExceeded)?;
        let mut participant_map: std::collections::BTreeMap<NodeId, Incarnation> =
            std::collections::BTreeMap::new();
        for (node, incarnation) in &self.participants {
            if participant_map.insert(*node, *incarnation).is_some() {
                return Err(ControlError::CorruptMetadata);
            }
        }

        // Decode and cross-check the three exact writes first so comparison key
        // relationships can be validated against the actual written records.
        let mut meta_write: Option<&[u8]> = None;
        let mut index_write: Option<&[u8]> = None;
        let mut receipt_write: Option<&[u8]> = None;
        let mut write_keys: Vec<&[u8]> = Vec::with_capacity(3);
        let mut total = 0usize;
        for write in &self.writes {
            let key = write.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES || write_keys.contains(&key) {
                return Err(ControlError::CorruptMetadata);
            }
            write_keys.push(key);
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::LimitExceeded)?;
            let ControlWrite::Put {
                key,
                value,
                lease: None,
            } = write
            else {
                return Err(ControlError::CorruptMetadata);
            };
            if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(value.len())
                .ok_or(ControlError::LimitExceeded)?;
            if *key == CATALOG_META_KEY {
                meta_write = Some(value);
            } else if *key == crate::catalog::store::index_key(self.index) {
                index_write = Some(value);
            } else if *key == crate::catalog::store::op_key(self.operation) {
                receipt_write = Some(value);
            } else {
                return Err(ControlError::CorruptMetadata);
            }
        }
        let meta = MetaRecord::decode(meta_write.ok_or(ControlError::CorruptMetadata)?)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let index = IndexRecord::decode(index_write.ok_or(ControlError::CorruptMetadata)?)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let receipt = ReceiptRecord::decode(receipt_write.ok_or(ControlError::CorruptMetadata)?)
            .map_err(|_| ControlError::CorruptMetadata)?;
        if meta.cluster_id.as_bytes() != &self.cluster
            || meta.native_etcd_id != self.native
            || index.cluster_id.as_bytes() != &self.cluster
            || index.index_id != self.index
            || index.lifecycle != IndexLifecycle::Active
            || index.entry_version.get() != meta.catalog_version.get()
            || receipt.cluster_id.as_bytes() != &self.cluster
            || receipt.operation_id != self.operation
            || receipt.command_kind != command_tag::ACTIVATE
            || receipt.index_id != self.index
            || receipt.resulting_lifecycle != IndexLifecycle::Active
            || receipt.resulting_name != index.name
            || receipt.resulting_schema_version != index.schema_version
            || receipt.resulting_schema_sha != index.schema_sha
            || receipt.catalog_version != meta.catalog_version
        {
            return Err(ControlError::CorruptMetadata);
        }
        let digest = crate::catalog::store::activate_digest(
            cluster_id,
            self.operation,
            self.index,
            self.provisioning_operation,
        );
        if receipt.command_sha != digest {
            return Err(ControlError::CorruptMetadata);
        }

        #[derive(Default)]
        struct NodeGuard {
            epoch_absent: bool,
            epoch_mod: bool,
            live_absent: bool,
            live_mod: bool,
            live_lease: bool,
        }

        let mut meta_mod = false;
        let mut meta_value: Option<&[u8]> = None;
        let mut term_mod = false;
        let mut term_value: Option<&[u8]> = None;
        let mut state_mod = false;
        let mut state_value: Option<&[u8]> = None;
        let mut leader_mod = false;
        let mut leader_value: Option<&[u8]> = None;
        let mut leader_lease: Option<i64> = None;
        let mut index_mod = false;
        let mut name_mod = false;
        let mut schema_mod = false;
        let mut provisioning_mod = false;
        let mut operation_zero = false;
        let mut grant_range = false;
        let mut recovery_range = false;
        let mut denial_seen: std::collections::BTreeSet<NodeId> = std::collections::BTreeSet::new();
        let mut node_classes: std::collections::BTreeMap<NodeId, NodeGuard> =
            std::collections::BTreeMap::new();
        let mut seen: Vec<(u8, Vec<u8>)> = Vec::with_capacity(self.compares.len());
        let expected_index_key = crate::catalog::store::index_key(self.index);
        let expected_name_key = crate::catalog::store::name_key(&index.name);
        let expected_schema_key =
            crate::catalog::store::schema_key(self.index, index.schema_version);
        let expected_provisioning_key = crate::catalog::store::provisioning_key(self.index);
        let expected_op_key = crate::catalog::store::op_key(self.operation);

        for compare in &self.compares {
            let key = compare.key();
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(ControlError::CorruptMetadata);
            }
            total = total
                .checked_add(key.len())
                .ok_or(ControlError::LimitExceeded)?;
            let class = classify_activation_key(key, &self.cluster, self.index)?;
            let identity = (compare.kind_tag(), key.to_vec());
            if seen.contains(&identity) {
                return Err(ControlError::CorruptMetadata);
            }
            seen.push(identity);
            match compare {
                ControlCompare::PrefixModRevisionBefore { prefix, end, bound } => {
                    if *bound != range_bound
                        || prefix.as_slice() != key
                        || end.len() > MAX_KEY_BYTES
                        || end <= prefix
                        || *end != crate::catalog::kv::prefix_end(prefix)
                    {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(end.len())
                        .ok_or(ControlError::LimitExceeded)?;
                    match class {
                        ActivationKey::GrantRange if !grant_range => grant_range = true,
                        ActivationKey::RecoveryRange if !recovery_range => recovery_range = true,
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                }
                ControlCompare::VersionEq(_, expected) => {
                    if *expected < 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                    match class {
                        ActivationKey::Op
                            if key == expected_op_key.as_slice() && *expected == 0 =>
                        {
                            if operation_zero {
                                return Err(ControlError::CorruptMetadata);
                            }
                            operation_zero = true;
                        }
                        ActivationKey::Epoch(node) if *expected == 0 => {
                            let entry = node_classes.entry(node).or_default();
                            if entry.epoch_absent || entry.epoch_mod {
                                return Err(ControlError::CorruptMetadata);
                            }
                            entry.epoch_absent = true;
                        }
                        ActivationKey::Live(node) if *expected == 0 => {
                            let entry = node_classes.entry(node).or_default();
                            if entry.live_absent || entry.live_mod || entry.live_lease {
                                return Err(ControlError::CorruptMetadata);
                            }
                            entry.live_absent = true;
                        }
                        ActivationKey::Denial(node, incarnation) if *expected == 0 => {
                            if participant_map.get(&node).copied() != Some(incarnation)
                                || denial_seen.contains(&node)
                                || key != denial_key(&self.cluster, node, incarnation).as_slice()
                            {
                                return Err(ControlError::CorruptMetadata);
                            }
                            denial_seen.insert(node);
                        }
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                }
                ControlCompare::ModRevisionEq(_, expected) => {
                    if *expected <= 0 || *expected > self.anchor_revision {
                        return Err(ControlError::CorruptMetadata);
                    }
                    match class {
                        ActivationKey::Meta if !meta_mod => meta_mod = true,
                        ActivationKey::Term if !term_mod => term_mod = true,
                        ActivationKey::State if !state_mod => state_mod = true,
                        ActivationKey::Leader if !leader_mod => leader_mod = true,
                        ActivationKey::Epoch(node) => {
                            let entry = node_classes.entry(node).or_default();
                            if entry.epoch_absent || entry.epoch_mod {
                                return Err(ControlError::CorruptMetadata);
                            }
                            entry.epoch_mod = true;
                        }
                        ActivationKey::Live(node) => {
                            let entry = node_classes.entry(node).or_default();
                            if entry.live_absent || entry.live_mod {
                                return Err(ControlError::CorruptMetadata);
                            }
                            entry.live_mod = true;
                        }
                        ActivationKey::Index
                            if !index_mod && key == expected_index_key.as_slice() =>
                        {
                            index_mod = true;
                        }
                        ActivationKey::Name if !name_mod && key == expected_name_key.as_slice() => {
                            name_mod = true;
                        }
                        ActivationKey::Schema
                            if !schema_mod && key == expected_schema_key.as_slice() =>
                        {
                            schema_mod = true;
                        }
                        ActivationKey::Provisioning
                            if !provisioning_mod && key == expected_provisioning_key.as_slice() =>
                        {
                            provisioning_mod = true;
                        }
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                }
                ControlCompare::ValueEq(_, value) => {
                    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
                        return Err(ControlError::CorruptMetadata);
                    }
                    total = total
                        .checked_add(value.len())
                        .ok_or(ControlError::LimitExceeded)?;
                    match class {
                        ActivationKey::Meta => {
                            if meta_value.replace(value.as_slice()).is_some() {
                                return Err(ControlError::CorruptMetadata);
                            }
                        }
                        ActivationKey::Term => {
                            if term_value.replace(value.as_slice()).is_some() {
                                return Err(ControlError::CorruptMetadata);
                            }
                        }
                        ActivationKey::State => {
                            if state_value.replace(value.as_slice()).is_some() {
                                return Err(ControlError::CorruptMetadata);
                            }
                        }
                        ActivationKey::Leader if leader_value.is_none() => {
                            leader_value = Some(value.as_slice());
                        }
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                }
                ControlCompare::LeaseEq(_, expected) => {
                    if *expected <= 0 {
                        return Err(ControlError::CorruptMetadata);
                    }
                    match class {
                        ActivationKey::Leader if leader_lease.is_none() => {
                            leader_lease = Some(*expected);
                        }
                        ActivationKey::Live(node) => {
                            let entry = node_classes.entry(node).or_default();
                            if entry.live_absent || entry.live_lease {
                                return Err(ControlError::CorruptMetadata);
                            }
                            entry.live_lease = true;
                        }
                        _ => return Err(ControlError::CorruptMetadata),
                    }
                }
                ControlCompare::PrefixVersionZero(_) => {
                    return Err(ControlError::CorruptMetadata);
                }
            }
        }

        if !meta_mod
            || meta_value.is_none()
            || !term_mod
            || term_value.is_none()
            || !state_mod
            || state_value.is_none()
            || !leader_mod
            || leader_value.is_none()
            || leader_lease.is_none()
            || !index_mod
            || !name_mod
            || !schema_mod
            || !provisioning_mod
            || !operation_zero
            || !grant_range
            || !recovery_range
            || denial_seen.len() != participant_map.len()
            || participant_map
                .keys()
                .any(|node| !denial_seen.contains(node))
        {
            return Err(ControlError::CorruptMetadata);
        }

        let term_bytes = term_value.ok_or(ControlError::CorruptMetadata)?;
        let term = super::codec::decode_term(term_bytes, &self.cluster, self.native)
            .map_err(|_| ControlError::CorruptMetadata)?;
        if term.term == 0 {
            return Err(ControlError::CorruptMetadata);
        }
        let leader_bytes = leader_value.ok_or(ControlError::CorruptMetadata)?;
        let leader = super::codec::decode_leader(leader_bytes, &self.cluster, self.native)
            .map_err(|_| ControlError::CorruptMetadata)?;
        let expected_leader_lease = leader_lease.ok_or(ControlError::CorruptMetadata)?;
        if leader.term.get() != term.term || leader.lease_id != expected_leader_lease {
            return Err(ControlError::CorruptMetadata);
        }

        let state = super::codec::decode_state(
            state_value.ok_or(ControlError::CorruptMetadata)?,
            &self.cluster,
            self.native,
        )
        .map_err(|_| ControlError::CorruptMetadata)?;
        let target_managed = state
            .managed(self.index)
            .ok_or(ControlError::CorruptMetadata)?;
        if target_managed.index_id != self.index
            || target_managed.index_id != index.index_id
            || target_managed.schema_version != index.schema_version
            || target_managed.schema_sha != index.schema_sha
            || target_managed
                .routing()
                .map_err(|_| ControlError::CorruptMetadata)?
                != index.routing
        {
            return Err(ControlError::CorruptMetadata);
        }

        if node_classes.len() != state.profiles.len()
            || node_classes
                .keys()
                .zip(state.profiles.iter().map(|record| record.profile.node_id()))
                .any(|(guard_node, profile_node)| *guard_node != profile_node)
        {
            return Err(ControlError::CorruptMetadata);
        }
        for profile in &state.profiles {
            let node = profile.profile.node_id();
            let entry = node_classes
                .get(&node)
                .ok_or(ControlError::CorruptMetadata)?;
            let epoch_ok = entry.epoch_absent != entry.epoch_mod;
            let live_ok = if entry.live_absent {
                !entry.live_mod && !entry.live_lease
            } else {
                entry.live_mod && entry.live_lease
            };
            if !epoch_ok || !live_ok {
                return Err(ControlError::CorruptMetadata);
            }
        }

        let mut writers: std::collections::BTreeSet<(NodeId, Incarnation)> =
            std::collections::BTreeSet::new();
        let mut assign_readers: std::collections::BTreeSet<(NodeId, Incarnation)> =
            std::collections::BTreeSet::new();
        for shard in &target_managed.shards {
            if let Some(writer) = &shard.writer {
                writers.insert((writer.node_id, writer.incarnation));
            }
            for reader in &shard.readers {
                if reader.mode == ReaderMode::Assign {
                    assign_readers.insert((reader.node_id, reader.incarnation));
                }
            }
        }
        for (node, incarnation) in &participant_map {
            if !writers.contains(&(*node, *incarnation))
                && !assign_readers.contains(&(*node, *incarnation))
            {
                return Err(ControlError::CorruptMetadata);
            }
            let entry = node_classes
                .get(node)
                .ok_or(ControlError::CorruptMetadata)?;
            let positive = entry.epoch_mod
                && !entry.epoch_absent
                && entry.live_mod
                && !entry.live_absent
                && entry.live_lease;
            if !positive {
                return Err(ControlError::CorruptMetadata);
            }
        }

        let shard_count = usize::try_from(target_managed.shard_count)
            .map_err(|_| ControlError::CorruptMetadata)?;
        if self.selected_readers.len() != shard_count {
            return Err(ControlError::CorruptMetadata);
        }
        let mut witnesses: Vec<Option<&SelectedReaderWitness>> = vec![None; shard_count];
        for witness in &self.selected_readers {
            let ordinal =
                usize::try_from(witness.shard).map_err(|_| ControlError::CorruptMetadata)?;
            if ordinal >= shard_count || witnesses[ordinal].replace(witness).is_some() {
                return Err(ControlError::CorruptMetadata);
            }
        }
        for (ordinal, shard) in target_managed.shards.iter().enumerate() {
            if usize::try_from(shard.shard_number).ok() != Some(ordinal) {
                return Err(ControlError::CorruptMetadata);
            }
            let writer = shard.writer.as_ref().ok_or(ControlError::CorruptMetadata)?;
            if participant_map.get(&writer.node_id).copied() != Some(writer.incarnation) {
                return Err(ControlError::CorruptMetadata);
            }
            let witness = witnesses[ordinal].ok_or(ControlError::CorruptMetadata)?;
            if !shard.readers.iter().any(|reader| {
                reader.node_id == witness.node
                    && reader.incarnation == witness.incarnation
                    && reader.assignment_rev == witness.assignment_revision
                    && reader.mode == ReaderMode::Assign
            }) {
                return Err(ControlError::CorruptMetadata);
            }
            if participant_map.get(&witness.node).copied() != Some(witness.incarnation) {
                return Err(ControlError::CorruptMetadata);
            }
        }
        let old_meta_bytes = meta_value.ok_or(ControlError::CorruptMetadata)?;
        let old_meta =
            MetaRecord::decode(old_meta_bytes).map_err(|_| ControlError::CorruptMetadata)?;
        if old_meta.cluster_id.as_bytes() != &self.cluster
            || old_meta.native_etcd_id != self.native
            || old_meta.next_index != meta.next_index
        {
            return Err(ControlError::CorruptMetadata);
        }
        let next_version = old_meta
            .catalog_version
            .checked_next()
            .map_err(|_| ControlError::LimitExceeded)?;
        if meta.catalog_version != next_version {
            return Err(ControlError::CorruptMetadata);
        }
        if total > MAX_TXN_BYTES {
            return Err(ControlError::LimitExceeded);
        }
        Ok(())
    }

    pub(crate) fn parts(&self) -> (&[ControlCompare], &[ControlWrite]) {
        (&self.compares, &self.writes)
    }
}

impl From<CompareSpec> for ControlCompare {
    fn from(spec: CompareSpec) -> Self {
        match spec {
            CompareSpec::VersionEq(key, expected) => Self::VersionEq(key, expected),
            CompareSpec::ModRevisionEq(key, expected) => Self::ModRevisionEq(key, expected),
            CompareSpec::ValueEq(key, value) => Self::ValueEq(key, value),
            CompareSpec::PrefixVersionZero(prefix) => Self::PrefixVersionZero(prefix),
        }
    }
}

impl From<WriteSpec> for ControlWrite {
    fn from(spec: WriteSpec) -> Self {
        match spec {
            WriteSpec::Put(key, value) => Self::Put {
                key,
                value,
                lease: None,
            },
            WriteSpec::DeleteExact(key) => Self::DeleteExact(key),
        }
    }
}

/// Admit an actual etcd KV response header: native, member and revision must be
/// positive. The native identity itself is checked by the caller so a nonzero
/// foreign cluster maps to `WrongCluster` and a zero/malformed header to
/// `InvalidResponse`.
pub(crate) fn checked_kv_header(fields: Option<(u64, u64, i64)>) -> Result<(u64, i64), KvFailure> {
    let (native, member, revision) = fields.ok_or(KvFailure::InvalidResponse)?;
    if native == 0 || member == 0 || revision <= 0 {
        return Err(KvFailure::InvalidResponse);
    }
    Ok((native, revision))
}

/// Validate one sanitized lease reply against the configured identity and the
/// exact requested TTL/id policy.
pub(crate) fn validate_lease_reply(
    reply: LeaseReply,
    expected_native: u64,
    requested: Option<i64>,
) -> ControlResult<LeaseReply> {
    if reply.native == 0 || reply.member == 0 || reply.revision <= 0 {
        return Err(ControlError::LeaseUncertain);
    }
    if reply.native != expected_native {
        return Err(ControlError::WrongCluster);
    }
    if reply.id <= 0 {
        return Err(ControlError::LeaseUncertain);
    }
    match requested {
        None => {
            if !(LEASE_TTL_SECONDS..=30).contains(&reply.ttl) {
                return Err(ControlError::LeaseUncertain);
            }
        }
        Some(id) => {
            if reply.id != id || !(4..=30).contains(&reply.ttl) {
                return Err(ControlError::LeaseUncertain);
            }
        }
    }
    Ok(reply)
}

/// A verified-only lease grant/renewal result (backend-internal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LeaseReply {
    pub(crate) native: u64,
    pub(crate) member: u64,
    pub(crate) revision: i64,
    pub(crate) id: i64,
    pub(crate) ttl: i64,
}

/// The control-plane backend: the D02 read seam plus control transactions and
/// lease grant/renewal. No public implementation or spec builder is exposed.
pub(crate) trait ControlBackend: Kv + Send {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted provisioning transaction. The dedicated route keeps
    /// the ordinary three-write control policy and key set intact.
    fn provisioning_txn<'a>(
        &'a mut self,
        spec: ProvisioningTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted writer-grant allocation transaction. Exactly one
    /// unleased replacement of the canonical grant key is permitted.
    fn grant_txn<'a>(
        &'a mut self,
        spec: GrantTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted recovery-phase transaction over the gate and, only
    /// for reconciliation, the existing allocation record.
    fn recovery_txn<'a>(
        &'a mut self,
        spec: RecoveryTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted D05 desired-state transaction. It retains the exact
    /// participant denial-absence compares that the ordinary control route
    /// deliberately rejects.
    fn desired_txn<'a>(
        &'a mut self,
        spec: DesiredTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted D05-H3 activation transaction. Exactly the fenced
    /// activation compare/range/denial shape and three durable catalog writes
    /// (meta, Active index and Activate receipt) are permitted.
    fn activation_txn<'a>(
        &'a mut self,
        spec: ActivationTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    /// Submit one admitted D05 enrolment transaction. Exactly the bootstrap,
    /// bind or deny shape is permitted; no other key or write is reachable.
    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>>;

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>>;

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>>;
}

/// The private connector producing one owned backend per operation.
pub(crate) trait Connector: Send + Sync {
    type Backend: ControlBackend;

    fn endpoint_count(&self) -> usize;

    fn cluster_id(&self) -> crate::catalog::ClusterId;

    fn native(&self) -> u64;

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = ControlResult<Self::Backend>> + Send + 'a>>;

    /// The attached test-only exact-read probe, if any.
    ///
    /// Production connectors return `None`; the probe and its counters are
    /// compiled out of non-test builds entirely.
    #[cfg(test)]
    fn read_probe(&self) -> Option<std::sync::Arc<super::etcd::ControlReadProbe>> {
        None
    }
}

/// Strict absolute-deadline await for an arbitrary future (plan §4.3).
///
/// Checks before polling, uses `timeout_at`, and rejects a ready-at-or-after
/// result even when the inner future had already completed.
pub(crate) async fn await_before<F, T>(
    deadline: tokio::time::Instant,
    future: F,
) -> ControlResult<T>
where
    F: Future<Output = T>,
{
    if tokio::time::Instant::now() >= deadline {
        return Err(ControlError::Deadline);
    }
    match tokio::time::timeout_at(deadline, future).await {
        Err(_elapsed) => Err(ControlError::Deadline),
        Ok(value) => {
            if tokio::time::Instant::now() >= deadline {
                return Err(ControlError::Deadline);
            }
            Ok(value)
        }
    }
}

/// Absolute-deadline check before observing/publishing a result.
pub(crate) fn check_deadline(deadline: tokio::time::Instant) -> ControlResult<()> {
    if tokio::time::Instant::now() >= deadline {
        Err(ControlError::Deadline)
    } else {
        Ok(())
    }
}

/// Map a sanitized D02 backend failure to a control failure.
pub(crate) fn map_range_failure(failure: KvFailure) -> ControlError {
    match failure {
        KvFailure::Deadline => ControlError::Deadline,
        KvFailure::Unavailable => ControlError::Unavailable,
        KvFailure::PermissionDenied => ControlError::PermissionDenied,
        KvFailure::Compacted => ControlError::SnapshotExpired,
        KvFailure::InvalidResponse => ControlError::Unavailable,
    }
}

// ---------------------------------------------------------------------------
// Read-only forwarding of the D02 Kv seam.
// ---------------------------------------------------------------------------

impl<T: Kv + ?Sized> Kv for &mut T {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        (**self).range(spec)
    }

    fn txn<'a>(
        &'a mut self,
        _spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        // The D02 transaction path is prohibited inside the read-only bridge.
        Box::pin(async { Err(KvFailure::InvalidResponse) })
    }
}
