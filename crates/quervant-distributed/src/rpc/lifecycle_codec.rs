//! Mapping and independent validation for the D05-G lifecycle v1 wire.
//!
//! Generated transport DTOs are confined to `rpc`. Every field is revalidated
//! against the exact request identity, closed result oneof, D04 committed
//! publication/intent identity, grant/owner consistency and nonzero local
//! operation generation before it can become a positive domain observation.

use quervant_objectstore::{ContentDescriptor, ContentDigest};

use crate::catalog::{ClusterId, IndexId, LogicalShardId, RoutingTopology, SchemaVersion};
use crate::control::lifecycle::{LifecycleRequest, LifecycleResult, WriterSlotBinding};
use crate::control::placement::{SlotBinding, SlotTarget};
use crate::control::{Assignment, AssignmentRevision, AssignmentRole, Incarnation, NodeId};
use crate::local::LocalOperationId;
use crate::publication::{
    CommittedGeneration, CommittedGenerationId, GrantId, InstalledOwner, OwnerEpoch, PublicationId,
    RecoveryGeneration, WriterGrant,
};
use crate::service::{
    ErrorCode, HeaderInput, LifecycleMethod, PROTOCOL_V1, RequestId, ServiceError,
};

use super::client::{CallError, ProtocolViolation};
use super::lifecycle_wire as wire;

const SHA256_V1_TAG: u32 = 1;

fn violation() -> CallError {
    CallError::ProtocolViolation(ProtocolViolation::Reply)
}

fn wire_invalid(request_id: Option<RequestId>) -> ServiceError {
    ServiceError::new(ErrorCode::InvalidRequest, request_id)
}

fn internal() -> ServiceError {
    ServiceError::early(ErrorCode::Internal)
}

pub(crate) fn header_from_wire(header: wire::CallHeader) -> HeaderInput {
    HeaderInput {
        request_id: header.request_id,
        supported_versions: header.supported_versions,
        required_capabilities: header.required_capabilities,
        optional_capabilities: header.optional_capabilities,
        timeout_ms: header.timeout_ms,
    }
}

pub(crate) fn header_to_wire(header: &HeaderInput) -> wire::CallHeader {
    wire::CallHeader {
        request_id: header.request_id.clone(),
        supported_versions: header.supported_versions.clone(),
        required_capabilities: header.required_capabilities.clone(),
        optional_capabilities: header.optional_capabilities.clone(),
        timeout_ms: header.timeout_ms,
    }
}

fn descriptor_to_wire(descriptor: ContentDescriptor) -> wire::Descriptor {
    wire::Descriptor {
        algorithm: SHA256_V1_TAG,
        length: descriptor.length,
        digest: descriptor.digest.as_bytes().to_vec(),
    }
}

fn descriptor_from_wire_service(
    descriptor: &wire::Descriptor,
    request_id: Option<RequestId>,
) -> Result<ContentDescriptor, ServiceError> {
    if descriptor.algorithm != SHA256_V1_TAG || descriptor.length == 0 {
        return Err(wire_invalid(request_id));
    }
    let digest: [u8; 32] = descriptor
        .digest
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    Ok(ContentDescriptor::new(
        descriptor.length,
        ContentDigest::from_sha256_v1_bytes(digest),
    ))
}

fn descriptor_from_wire(descriptor: &wire::Descriptor) -> Result<ContentDescriptor, CallError> {
    if descriptor.algorithm != SHA256_V1_TAG || descriptor.length == 0 {
        return Err(violation());
    }
    let digest: [u8; 32] = descriptor
        .digest
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    Ok(ContentDescriptor::new(
        descriptor.length,
        ContentDigest::from_sha256_v1_bytes(digest),
    ))
}

fn committed_to_wire(committed: &CommittedGeneration) -> wire::CommittedGeneration {
    wire::CommittedGeneration {
        generation: committed.generation().get(),
        manifest: Some(descriptor_to_wire(committed.manifest())),
        publication_id: committed.publication_id().as_bytes().to_vec(),
        intent: Some(descriptor_to_wire(committed.intent())),
    }
}

fn committed_from_wire_service(
    committed: &wire::CommittedGeneration,
    request_id: Option<RequestId>,
) -> Result<CommittedGeneration, ServiceError> {
    let generation =
        CommittedGenerationId::new(committed.generation).map_err(|_| wire_invalid(request_id))?;
    let manifest = committed
        .manifest
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let manifest = descriptor_from_wire_service(manifest, request_id)?;
    let publication: [u8; 16] = committed
        .publication_id
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    let publication_id =
        PublicationId::from_bytes(publication).map_err(|_| wire_invalid(request_id))?;
    let intent = committed
        .intent
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let intent = descriptor_from_wire_service(intent, request_id)?;
    CommittedGeneration::new(generation, manifest, publication_id, intent)
        .map_err(|_| wire_invalid(request_id))
}

fn committed_from_wire(
    committed: &wire::CommittedGeneration,
) -> Result<CommittedGeneration, CallError> {
    let generation = CommittedGenerationId::new(committed.generation).map_err(|_| violation())?;
    let manifest = committed.manifest.as_ref().ok_or_else(violation)?;
    let manifest = descriptor_from_wire(manifest)?;
    let publication: [u8; 16] = committed
        .publication_id
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let publication_id = PublicationId::from_bytes(publication).map_err(|_| violation())?;
    let intent = committed.intent.as_ref().ok_or_else(violation)?;
    let intent = descriptor_from_wire(intent)?;
    CommittedGeneration::new(generation, manifest, publication_id, intent).map_err(|_| violation())
}

fn base_to_wire(target: SlotTarget) -> wire::BaseGeneration {
    let kind = match target {
        SlotTarget::Empty => wire::base_generation::Kind::Empty(wire::EmptyBase {}),
        SlotTarget::Committed(committed) => {
            wire::base_generation::Kind::Committed(committed_to_wire(&committed))
        }
    };
    wire::BaseGeneration { kind: Some(kind) }
}

fn base_from_wire_service(
    base: &wire::BaseGeneration,
    request_id: Option<RequestId>,
) -> Result<SlotTarget, ServiceError> {
    match base.kind.as_ref() {
        Some(wire::base_generation::Kind::Empty(_)) => Ok(SlotTarget::Empty),
        Some(wire::base_generation::Kind::Committed(committed)) => Ok(SlotTarget::Committed(
            committed_from_wire_service(committed, request_id)?,
        )),
        None => Err(wire_invalid(request_id)),
    }
}

fn base_from_wire(base: &wire::BaseGeneration) -> Result<SlotTarget, CallError> {
    match base.kind.as_ref() {
        Some(wire::base_generation::Kind::Empty(_)) => Ok(SlotTarget::Empty),
        Some(wire::base_generation::Kind::Committed(committed)) => {
            Ok(SlotTarget::Committed(committed_from_wire(committed)?))
        }
        None => Err(violation()),
    }
}

fn routing_to_wire(routing: RoutingTopology) -> wire::RoutingIdentity {
    wire::RoutingIdentity {
        shard_count: routing.shard_count(),
        hash_tag: u32::from(routing.hash_tag()),
        routing_version: routing.routing_version(),
    }
}

fn routing_from_wire_service(
    routing: &wire::RoutingIdentity,
    request_id: Option<RequestId>,
) -> Result<RoutingTopology, ServiceError> {
    let hash_tag = u16::try_from(routing.hash_tag).map_err(|_| wire_invalid(request_id))?;
    RoutingTopology::decode(routing.shard_count, hash_tag, routing.routing_version)
        .map_err(|_| wire_invalid(request_id))
}

fn routing_from_wire(routing: &wire::RoutingIdentity) -> Result<RoutingTopology, CallError> {
    let hash_tag = u16::try_from(routing.hash_tag).map_err(|_| violation())?;
    RoutingTopology::decode(routing.shard_count, hash_tag, routing.routing_version)
        .map_err(|_| violation())
}

fn shard_to_wire(shard: LogicalShardId) -> wire::ShardIdentity {
    wire::ShardIdentity {
        cluster: shard.cluster().as_bytes().to_vec(),
        index: shard.index().get(),
        shard: shard.shard(),
    }
}

fn role_to_wire(role: AssignmentRole) -> wire::AssignmentRole {
    match role {
        AssignmentRole::Reader => wire::AssignmentRole::Reader,
        AssignmentRole::WriterIntent => wire::AssignmentRole::WriterIntent,
    }
}

fn role_from_wire_service(
    value: i32,
    request_id: Option<RequestId>,
) -> Result<AssignmentRole, ServiceError> {
    match wire::AssignmentRole::try_from(value).map_err(|_| wire_invalid(request_id))? {
        wire::AssignmentRole::Reader => Ok(AssignmentRole::Reader),
        wire::AssignmentRole::WriterIntent => Ok(AssignmentRole::WriterIntent),
        wire::AssignmentRole::Unspecified => Err(wire_invalid(request_id)),
    }
}

fn role_from_wire(value: i32) -> Result<AssignmentRole, CallError> {
    match wire::AssignmentRole::try_from(value).map_err(|_| violation())? {
        wire::AssignmentRole::Reader => Ok(AssignmentRole::Reader),
        wire::AssignmentRole::WriterIntent => Ok(AssignmentRole::WriterIntent),
        wire::AssignmentRole::Unspecified => Err(violation()),
    }
}

fn slot_to_wire(request: &LifecycleRequest) -> wire::SlotIdentity {
    wire::SlotIdentity {
        cluster: request.cluster.as_bytes().to_vec(),
        native: request.native,
        shard: Some(shard_to_wire(request.assignment.shard())),
        role: role_to_wire(request.assignment.role()) as i32,
        node_id: request.assignment.node_id().get(),
        incarnation: request.assignment.incarnation().get(),
        assignment_revision: request.assignment.assignment_revision().get(),
    }
}

fn slot_from_wire_service(
    slot: &wire::SlotIdentity,
    request_id: Option<RequestId>,
) -> Result<(ClusterId, u64, Assignment), ServiceError> {
    let cluster: [u8; 16] = slot
        .cluster
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    let cluster = ClusterId::from_bytes(cluster).map_err(|_| wire_invalid(request_id))?;
    if slot.native == 0 {
        return Err(wire_invalid(request_id));
    }
    let role = role_from_wire_service(slot.role, request_id)?;
    let shard = slot
        .shard
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let shard_cluster: [u8; 16] = shard
        .cluster
        .as_slice()
        .try_into()
        .map_err(|_| wire_invalid(request_id))?;
    if shard_cluster != *cluster.as_bytes() {
        return Err(wire_invalid(request_id));
    }
    let index = IndexId::new(shard.index).map_err(|_| wire_invalid(request_id))?;
    let count = shard
        .shard
        .checked_add(1)
        .ok_or_else(|| wire_invalid(request_id))?;
    let logical = RoutingTopology::new(count)
        .and_then(|routing| routing.shard(cluster, index, shard.shard))
        .map_err(|_| wire_invalid(request_id))?;
    let node_id = NodeId::new(slot.node_id).map_err(|_| wire_invalid(request_id))?;
    let incarnation = Incarnation::new(slot.incarnation).map_err(|_| wire_invalid(request_id))?;
    let assignment_revision =
        AssignmentRevision::new(slot.assignment_revision).map_err(|_| wire_invalid(request_id))?;
    let assignment = Assignment::new(logical, role, node_id, incarnation, assignment_revision)
        .map_err(|_| wire_invalid(request_id))?;
    Ok((cluster, slot.native, assignment))
}

fn slot_from_wire(slot: &wire::SlotIdentity) -> Result<(ClusterId, u64, Assignment), CallError> {
    let cluster: [u8; 16] = slot
        .cluster
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let cluster = ClusterId::from_bytes(cluster).map_err(|_| violation())?;
    if slot.native == 0 {
        return Err(violation());
    }
    let role = role_from_wire(slot.role)?;
    let shard = slot.shard.as_ref().ok_or_else(violation)?;
    let shard_cluster: [u8; 16] = shard
        .cluster
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    if shard_cluster != *cluster.as_bytes() {
        return Err(violation());
    }
    let index = IndexId::new(shard.index).map_err(|_| violation())?;
    let count = shard.shard.checked_add(1).ok_or_else(violation)?;
    let logical = RoutingTopology::new(count)
        .and_then(|routing| routing.shard(cluster, index, shard.shard))
        .map_err(|_| violation())?;
    let node_id = NodeId::new(slot.node_id).map_err(|_| violation())?;
    let incarnation = Incarnation::new(slot.incarnation).map_err(|_| violation())?;
    let assignment_revision =
        AssignmentRevision::new(slot.assignment_revision).map_err(|_| violation())?;
    let assignment = Assignment::new(logical, role, node_id, incarnation, assignment_revision)
        .map_err(|_| violation())?;
    Ok((cluster, slot.native, assignment))
}

pub(crate) fn request_from_wire(
    message: &wire::ObserveSlotRequest,
    request_id: Option<RequestId>,
) -> Result<LifecycleRequest, ServiceError> {
    let slot = message
        .slot
        .as_ref()
        .ok_or_else(|| wire_invalid(request_id))?;
    let (cluster, native, assignment) = slot_from_wire_service(slot, request_id)?;
    let operation = match message.expected_operation.as_ref() {
        None => None,
        Some(expected) => {
            if expected.generation == 0 {
                return Err(wire_invalid(request_id));
            }
            Some(
                LocalOperationId::for_assignment(assignment, expected.generation)
                    .ok_or_else(|| wire_invalid(request_id))?,
            )
        }
    };
    LifecycleRequest::with_cluster(cluster, native, assignment, operation)
        .map_err(|_| wire_invalid(request_id))
}

pub(crate) fn request_to_wire(
    header: &HeaderInput,
    request: &LifecycleRequest,
) -> Result<wire::ObserveSlotRequest, ServiceError> {
    if request.cluster != request.assignment.shard().cluster()
        || request.native == 0
        || request.operation.is_some_and(|operation| {
            operation.assignment() != request.assignment || operation.generation() == 0
        })
    {
        return Err(internal());
    }
    Ok(wire::ObserveSlotRequest {
        header: Some(header_to_wire(header)),
        slot: Some(slot_to_wire(request)),
        expected_operation: request.operation.map(|operation| wire::ExpectedOperation {
            generation: operation.generation(),
        }),
    })
}

fn reader_binding_to_wire(slot: &wire::SlotIdentity, binding: &SlotBinding) -> wire::ReaderBinding {
    wire::ReaderBinding {
        slot: Some(slot.clone()),
        operation_generation: binding.operation.generation(),
        schema_version: binding.schema_version.get(),
        schema_sha: binding.schema_sha.to_vec(),
        routing: Some(routing_to_wire(binding.routing)),
        base: Some(base_to_wire(binding.target)),
    }
}

fn reader_binding_from_wire(
    binding: &wire::ReaderBinding,
    expected: &LifecycleRequest,
) -> Result<SlotBinding, CallError> {
    let slot = binding.slot.as_ref().ok_or_else(violation)?;
    let (cluster, native, assignment) = slot_from_wire(slot)?;
    if cluster != expected.cluster
        || native != expected.native
        || assignment != expected.assignment
        || assignment.role() != AssignmentRole::Reader
    {
        return Err(violation());
    }
    if binding.operation_generation == 0 {
        return Err(violation());
    }
    let operation = LocalOperationId::for_assignment(assignment, binding.operation_generation)
        .ok_or_else(violation)?;
    let schema_version = SchemaVersion::new(binding.schema_version).map_err(|_| violation())?;
    let schema_sha: [u8; 32] = binding
        .schema_sha
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let routing = routing_from_wire(binding.routing.as_ref().ok_or_else(violation)?)?;
    if assignment.shard().shard() >= routing.shard_count() {
        return Err(violation());
    }
    let target = base_from_wire(binding.base.as_ref().ok_or_else(violation)?)?;
    Ok(SlotBinding {
        assignment,
        operation,
        schema_version,
        schema_sha,
        routing,
        target,
    })
}

fn writer_grant_to_wire(grant: WriterGrant) -> wire::WriterGrantIdentity {
    wire::WriterGrantIdentity {
        grant_id: grant.grant_id().as_bytes().to_vec(),
        recovery_generation: grant.recovery_generation().get(),
        owner_epoch: grant.epoch().get(),
        node_id: grant.node_id().get(),
        incarnation: grant.incarnation().get(),
        assignment_revision: grant.assignment_revision().get(),
        schema_version: grant.schema_version().get(),
        schema_sha: grant.schema_sha().to_vec(),
        routing: Some(routing_to_wire(grant.routing())),
    }
}

fn owner_to_wire(owner: InstalledOwner) -> wire::InstalledOwnerIdentity {
    wire::InstalledOwnerIdentity {
        node_id: owner.node_id().get(),
        incarnation: owner.incarnation().get(),
        owner_epoch: owner.epoch().get(),
        grant_id: owner.grant_id().as_bytes().to_vec(),
    }
}

fn writer_binding_to_wire(
    slot: &wire::SlotIdentity,
    binding: &WriterSlotBinding,
) -> wire::WriterBinding {
    wire::WriterBinding {
        slot: Some(slot.clone()),
        operation_generation: binding.operation.generation(),
        grant: Some(writer_grant_to_wire(binding.grant)),
        owner: Some(owner_to_wire(binding.owner)),
        base: Some(base_to_wire(binding.target)),
    }
}

fn writer_binding_from_wire(
    binding: &wire::WriterBinding,
    expected: &LifecycleRequest,
) -> Result<WriterSlotBinding, CallError> {
    let slot = binding.slot.as_ref().ok_or_else(violation)?;
    let (cluster, native, assignment) = slot_from_wire(slot)?;
    if cluster != expected.cluster
        || native != expected.native
        || assignment != expected.assignment
        || assignment.role() != AssignmentRole::WriterIntent
    {
        return Err(violation());
    }
    if binding.operation_generation == 0 {
        return Err(violation());
    }
    let operation = LocalOperationId::for_assignment(assignment, binding.operation_generation)
        .ok_or_else(violation)?;
    let grant = binding.grant.as_ref().ok_or_else(violation)?;
    let grant_bytes: [u8; 16] = grant
        .grant_id
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let grant_id = GrantId::from_bytes(grant_bytes).map_err(|_| violation())?;
    let recovery_generation =
        RecoveryGeneration::new(grant.recovery_generation).map_err(|_| violation())?;
    let owner_epoch = OwnerEpoch::new(grant.owner_epoch).map_err(|_| violation())?;
    let node_id = NodeId::new(grant.node_id).map_err(|_| violation())?;
    let incarnation = Incarnation::new(grant.incarnation).map_err(|_| violation())?;
    let assignment_revision =
        AssignmentRevision::new(grant.assignment_revision).map_err(|_| violation())?;
    let schema_version = SchemaVersion::new(grant.schema_version).map_err(|_| violation())?;
    let schema_sha: [u8; 32] = grant
        .schema_sha
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let routing = routing_from_wire(grant.routing.as_ref().ok_or_else(violation)?)?;
    let grant = WriterGrant::new(
        assignment.shard(),
        recovery_generation,
        owner_epoch,
        grant_id,
        node_id,
        incarnation,
        assignment_revision,
        schema_version,
        schema_sha,
        routing,
    )
    .map_err(|_| violation())?;
    let owner = binding.owner.as_ref().ok_or_else(violation)?;
    let owner_grant_bytes: [u8; 16] = owner
        .grant_id
        .as_slice()
        .try_into()
        .map_err(|_| violation())?;
    let owner_grant_id = GrantId::from_bytes(owner_grant_bytes).map_err(|_| violation())?;
    let owner_node = NodeId::new(owner.node_id).map_err(|_| violation())?;
    let owner_incarnation = Incarnation::new(owner.incarnation).map_err(|_| violation())?;
    let owner_epoch_value = OwnerEpoch::new(owner.owner_epoch).map_err(|_| violation())?;
    let installed = InstalledOwner::new(
        owner_node,
        owner_incarnation,
        owner_epoch_value,
        owner_grant_id,
        recovery_generation,
    )
    .map_err(|_| violation())?;
    let target = base_from_wire(binding.base.as_ref().ok_or_else(violation)?)?;
    WriterSlotBinding::new(assignment, operation, grant, installed, target).map_err(|_| violation())
}

/// Builds one complete echo/result reply from a typed observation.
pub(crate) fn reply_from_result(
    request_id: RequestId,
    request: &LifecycleRequest,
    result: &LifecycleResult,
    selected_version: u32,
) -> Result<wire::ObserveSlotReply, ServiceError> {
    if selected_version != PROTOCOL_V1 {
        return Err(internal());
    }
    let slot = slot_to_wire(request);
    let kind = match result {
        LifecycleResult::ReaderEmpty(binding) => {
            if request.assignment.role() != AssignmentRole::Reader
                || binding.assignment != request.assignment
                || binding.operation.assignment() != request.assignment
                || request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
                || binding.target != SlotTarget::Empty
            {
                return Err(internal());
            }
            wire::slot_result::Kind::ReaderEmpty(reader_binding_to_wire(&slot, binding))
        }
        LifecycleResult::ReaderCommitted(binding) => {
            if request.assignment.role() != AssignmentRole::Reader
                || binding.assignment != request.assignment
                || binding.operation.assignment() != request.assignment
                || request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
                || !matches!(binding.target, SlotTarget::Committed(_))
            {
                return Err(internal());
            }
            wire::slot_result::Kind::ReaderCommitted(reader_binding_to_wire(&slot, binding))
        }
        LifecycleResult::WriterEmpty(binding) => {
            WriterSlotBinding::new(
                binding.assignment,
                binding.operation,
                binding.grant,
                binding.owner,
                binding.target,
            )
            .map_err(|_| internal())?;
            if request.assignment.role() != AssignmentRole::WriterIntent
                || binding.assignment != request.assignment
                || binding.operation.assignment() != request.assignment
                || request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
                || binding.target != SlotTarget::Empty
            {
                return Err(internal());
            }
            wire::slot_result::Kind::WriterEmpty(writer_binding_to_wire(&slot, binding))
        }
        LifecycleResult::WriterCommitted(binding) => {
            WriterSlotBinding::new(
                binding.assignment,
                binding.operation,
                binding.grant,
                binding.owner,
                binding.target,
            )
            .map_err(|_| internal())?;
            if request.assignment.role() != AssignmentRole::WriterIntent
                || binding.assignment != request.assignment
                || binding.operation.assignment() != request.assignment
                || request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
                || !matches!(binding.target, SlotTarget::Committed(_))
            {
                return Err(internal());
            }
            wire::slot_result::Kind::WriterCommitted(writer_binding_to_wire(&slot, binding))
        }
        LifecycleResult::Released { assignment } => {
            if *assignment != request.assignment || request.operation.is_some() {
                return Err(internal());
            }
            wire::slot_result::Kind::Released(wire::ReleasedSlot {})
        }
        LifecycleResult::Unavailable => {
            wire::slot_result::Kind::Unavailable(wire::UnavailableSlot {})
        }
    };
    Ok(wire::ObserveSlotReply {
        request_id: request_id.to_bytes().to_vec(),
        selected_version,
        capability: LifecycleMethod::ObserveSlot.required_capability(),
        slot: Some(slot),
        result: Some(wire::SlotResult { kind: Some(kind) }),
    })
}

/// Independently validates every echoed field and the closed result oneof.
pub(crate) fn result_from_reply(
    reply: &wire::ObserveSlotReply,
    expected_request_id: RequestId,
    expected_request: &LifecycleRequest,
    expected_capability: u32,
) -> Result<LifecycleResult, CallError> {
    if reply.request_id.as_slice() != expected_request_id.as_bytes().as_slice() {
        return Err(violation());
    }
    if reply.selected_version != PROTOCOL_V1 {
        return Err(violation());
    }
    let required = LifecycleMethod::ObserveSlot.required_capability();
    if expected_capability != required || reply.capability != required {
        return Err(violation());
    }
    let slot = reply.slot.as_ref().ok_or_else(violation)?;
    let (cluster, native, assignment) = slot_from_wire(slot)?;
    if cluster != expected_request.cluster
        || native != expected_request.native
        || assignment != expected_request.assignment
    {
        return Err(violation());
    }
    let result = reply.result.as_ref().ok_or_else(violation)?;
    let kind = result.kind.as_ref().ok_or_else(violation)?;
    match kind {
        wire::slot_result::Kind::ReaderEmpty(binding) => {
            if assignment.role() != AssignmentRole::Reader {
                return Err(violation());
            }
            let binding = reader_binding_from_wire(binding, expected_request)?;
            if binding.target != SlotTarget::Empty
                || expected_request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
            {
                return Err(violation());
            }
            Ok(LifecycleResult::ReaderEmpty(binding))
        }
        wire::slot_result::Kind::ReaderCommitted(binding) => {
            if assignment.role() != AssignmentRole::Reader {
                return Err(violation());
            }
            let binding = reader_binding_from_wire(binding, expected_request)?;
            if !matches!(binding.target, SlotTarget::Committed(_))
                || expected_request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
            {
                return Err(violation());
            }
            Ok(LifecycleResult::ReaderCommitted(binding))
        }
        wire::slot_result::Kind::WriterEmpty(binding) => {
            if assignment.role() != AssignmentRole::WriterIntent {
                return Err(violation());
            }
            let binding = writer_binding_from_wire(binding, expected_request)?;
            if binding.target != SlotTarget::Empty
                || expected_request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
            {
                return Err(violation());
            }
            Ok(LifecycleResult::WriterEmpty(binding))
        }
        wire::slot_result::Kind::WriterCommitted(binding) => {
            if assignment.role() != AssignmentRole::WriterIntent {
                return Err(violation());
            }
            let binding = writer_binding_from_wire(binding, expected_request)?;
            if !matches!(binding.target, SlotTarget::Committed(_))
                || expected_request
                    .operation
                    .is_some_and(|expected| expected != binding.operation)
            {
                return Err(violation());
            }
            Ok(LifecycleResult::WriterCommitted(binding))
        }
        wire::slot_result::Kind::Released(_) => {
            if expected_request.operation.is_some() {
                return Err(violation());
            }
            Ok(LifecycleResult::Released { assignment })
        }
        wire::slot_result::Kind::Unavailable(_) => Ok(LifecycleResult::Unavailable),
    }
}
