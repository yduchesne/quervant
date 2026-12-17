//! D04-P1 provisioning lifecycle tests (I1–I6).
//!
//! These tests drive the real Coordinator driver over the independent in-memory
//! MVCC model and a real `FakeObjectStore`. Expected records are independently
//! assembled; the production encoders are compared against them, never used to
//! derive them.

use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, FakeObjectStore, ObjectKey,
    ObjectMetadata, ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome,
    PutPrecondition, TransferLimits, VersionedObject,
};

use crate::catalog::store::{grant_key, op_key, provisioning_key, recovery_key};
use crate::catalog::{
    EntryVersion, IndexLifecycle, LogicalShardId, OperationId, ProvisioningOperationId,
    RoutingTopology,
};
use crate::control::backend::ProvisioningKind;
use crate::control::{Incarnation, NodeId};
use crate::publication::{
    GrantId, InstalledOwner, OwnerEpoch, PointerRevision, PublicationPointer, PublicationResult,
    RecoveryGeneration, Transition,
};

use super::*;

fn provisioning_op(byte: u8) -> ProvisioningOperationId {
    ProvisioningOperationId::from_bytes([byte; 16]).unwrap()
}

fn op(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 16]).unwrap()
}

fn entry(version: u64) -> EntryVersion {
    EntryVersion::new(version).unwrap()
}

fn logical_shard(count: u32, shard: u32) -> LogicalShardId {
    RoutingTopology::new(count)
        .unwrap()
        .shard(cid(), id1(), shard)
        .unwrap()
}

/// The exact initial QPUB pointer bytes for one shard.
fn initial_pointer(count: u32, shard: u32) -> Vec<u8> {
    PublicationPointer::initial(logical_shard(count, shard))
        .encode()
        .unwrap()
}

/// A deterministic, structurally valid but non-initial pointer (an installed
/// generation-1 owner at revision 2).
fn non_initial_pointer(count: u32, shard: u32) -> Vec<u8> {
    let logical = logical_shard(count, shard);
    let generation = RecoveryGeneration::new(1).unwrap();
    let epoch = OwnerEpoch::new(1).unwrap();
    let owner = InstalledOwner::new(
        NodeId::new(1).unwrap(),
        Incarnation::new(1).unwrap(),
        epoch,
        GrantId::from_parts(generation, epoch),
        generation,
    )
    .unwrap();
    let changed: PublicationResult<Transition> = PublicationPointer::initial(logical)
        .install_owner(PointerRevision::new(1).unwrap(), logical, generation, owner);
    match changed.unwrap() {
        Transition::Changed(pointer) => pointer.encode().unwrap(),
        Transition::Unchanged => panic!("owner installation must propose bytes"),
    }
}

struct Fixture {
    model: Arc<Mutex<Model>>,
    connector: FakeConnector,
    coord: CoordinatorDriver<FakeConnector>,
    objects: FakeObjectStore,
    count: u32,
}

impl Fixture {
    async fn new(count: u32) -> Self {
        Self::with_objects(count, FakeObjectStore::immutable()).await
    }

    /// Build the same fixture over a caller-supplied object store so the D04-P2
    /// conditional path can be exercised without changing P1's read-only fakes.
    async fn with_objects(count: u32, objects: FakeObjectStore) -> Self {
        let (model, _seed) = model_with_catalog(count);
        let connector = FakeConnector::new(model.clone());
        bootstrap(&connector).await;
        let mut coord = CoordinatorDriver::new(connector.clone(), CoordinatorId::new(1).unwrap());
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        Self {
            model,
            connector,
            coord,
            objects,
            count,
        }
    }

    fn revision(&self) -> i64 {
        self.model.lock().unwrap().revision
    }

    fn value(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.model
            .lock()
            .unwrap()
            .current(key)
            .map(|version| version.value.clone())
    }

    fn absence(&self, key: &[u8]) -> bool {
        self.model.lock().unwrap().current(key).is_none()
    }

    fn index_record(&self) -> crate::catalog::codec::IndexRecord {
        crate::catalog::codec::IndexRecord::decode(&self.value(&index_key(1)).unwrap()).unwrap()
    }

    fn provisioning_record(&self) -> crate::catalog::codec::ProvisioningRecord {
        crate::catalog::codec::ProvisioningRecord::decode(
            &self.value(&provisioning_key(id1())).unwrap(),
        )
        .unwrap()
    }

    fn seed_pointer(&self, shard: u32) {
        let key = crate::publication::pointer_key(logical_shard(self.count, shard)).unwrap();
        self.objects
            .insert_raw(&key, &initial_pointer(self.count, shard));
    }

    fn seed_all_pointers(&self) {
        for shard in 0..self.count {
            self.seed_pointer(shard);
        }
    }

    async fn delete_pointer(&self, shard: u32) {
        let key = crate::publication::pointer_key(logical_shard(self.count, shard)).unwrap();
        assert_eq!(
            self.objects.object(&key).unwrap(),
            initial_pointer(self.count, shard)
        );
        self.objects.delete(&key).await.unwrap();
    }

    /// Abandon any current proof, expire its lease, and re-acquire leadership
    /// (the D03 policy abandons the session after an ambiguous/transport error).
    async fn reacquire(&mut self) {
        let leases: Vec<i64> = self.model.lock().unwrap().leases.keys().copied().collect();
        for id in leases {
            self.model.lock().unwrap().expire(id);
        }
        assert!(matches!(
            self.coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
    }

    async fn begin(&mut self, operation: ProvisioningOperationId) -> ControlResult<BeginOutcome> {
        self.coord
            .begin_provisioning(id1(), entry(1), operation)
            .await
    }

    async fn confirm(
        &mut self,
        operation: ProvisioningOperationId,
        shard: u32,
    ) -> ControlResult<ConfirmOutcome> {
        self.coord
            .confirm_provisioning_shard(id1(), operation, shard, &self.objects)
            .await
    }

    async fn initialize(
        &mut self,
        operation: ProvisioningOperationId,
        shard: u32,
    ) -> ControlResult<ConfirmOutcome> {
        self.coord
            .initialize_provisioning_shard(id1(), operation, shard, &self.objects)
            .await
    }

    async fn finish(
        &mut self,
        operation: ProvisioningOperationId,
        finish: OperationId,
    ) -> ControlResult<FinishOutcome> {
        self.coord
            .finish_provisioning(id1(), operation, finish, &self.objects)
            .await
    }
}

/// The last recorded provisioning transaction.
fn last_provisioning(connector: &FakeConnector) -> ProvisioningTxn {
    connector
        .invocations()
        .into_iter()
        .rev()
        .find_map(|invocation| match invocation {
            ScriptInvocation::Provisioning(spec) => Some(spec),
            _ => None,
        })
        .expect("a provisioning transaction was submitted")
}

fn write_keys(spec: &ProvisioningTxn) -> Vec<Vec<u8>> {
    spec.writes
        .iter()
        .map(|write| match write {
            ControlWrite::Put { key, .. } => key.clone(),
            ControlWrite::DeleteExact(key) => panic!("unexpected delete of {key:?}"),
        })
        .collect()
}

fn compare_keys(spec: &ProvisioningTxn) -> Vec<Vec<u8>> {
    spec.compares
        .iter()
        .map(|compare| match compare {
            ControlCompare::VersionEq(key, _)
            | ControlCompare::ModRevisionEq(key, _)
            | ControlCompare::ValueEq(key, _)
            | ControlCompare::LeaseEq(key, _)
            | ControlCompare::PrefixVersionZero(key) => key.clone(),
            ControlCompare::PrefixModRevisionBefore { prefix, .. } => prefix.clone(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// I1 — begin freezes the binding and rejects unauthorized state changes.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn begin_commits_exact_records_and_freezes_binding() {
    let mut fixture = Fixture::new(16).await;
    let operation = provisioning_op(0x51);
    let before = fixture.revision();
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::Admitted
    );
    assert!(fixture.revision() > before);

    // Exact catalog/index/progress/receipt state.
    let record = fixture.index_record();
    assert_eq!(record.lifecycle, IndexLifecycle::Provisioning);
    assert_eq!(record.entry_version, EntryVersion::new(2).unwrap());
    assert_eq!(
        record.schema_version,
        crate::catalog::SchemaVersion::INITIAL
    );
    assert_eq!(record.name.as_str(), "alpha");
    assert_eq!(record.routing.shard_count(), 16);

    let progress = fixture.provisioning_record();
    assert_eq!(progress.operation, operation);
    assert_eq!(progress.index_id, id1());
    assert_eq!(progress.cluster_id, cid());
    assert_eq!(progress.schema_version, record.schema_version);
    assert_eq!(progress.schema_sha, record.schema_sha);
    assert_eq!(progress.routing, record.routing);
    assert_eq!(progress.bitmap, vec![0u8; 2]);

    let begin_receipt = crate::catalog::codec::ReceiptRecord::decode(
        &fixture.value(&op_key(operation.operation_id())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        begin_receipt.command_kind,
        crate::catalog::types::command_tag::BEGIN_PROVISIONING
    );
    assert_eq!(
        begin_receipt.resulting_lifecycle,
        IndexLifecycle::Provisioning
    );
    assert_eq!(begin_receipt.index_id, id1());
    assert_eq!(begin_receipt.catalog_version.get(), 2);

    // Exactly the four approved writes, and no publication/domain write.
    let spec = last_provisioning(&fixture.connector);
    assert_eq!(spec.kind, ProvisioningKind::Begin);
    assert_eq!(spec.index, id1());
    assert_eq!(spec.operation, operation);
    assert_eq!(spec.shard, None);
    let keys = write_keys(&spec);
    assert_eq!(
        keys,
        vec![
            meta_key(),
            index_key(1),
            provisioning_key(id1()),
            op_key(operation.operation_id()),
        ]
    );
    assert!(fixture.absence(&grant_key(logical_shard(16, 0))));
    assert!(fixture.absence(&recovery_key(logical_shard(16, 0))));
    // Fencing comparisons: meta, term, state and the leased leader are guarded.
    let compares = compare_keys(&spec);
    for key in [
        meta_key(),
        term_key(),
        state_key(),
        leader_key(),
        index_key(1),
        schema_key(1, 1),
        name_key("alpha"),
        provisioning_key(id1()),
        op_key(operation.operation_id()),
    ] {
        assert!(compares.contains(&key), "missing compare for {key:?}");
    }
    assert!(
        spec.compares
            .iter()
            .any(|compare| matches!(compare, ControlCompare::LeaseEq(_, _)))
    );
    // No provider write was issued by Begin.
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.get_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);

    // Exact replay is admitted without a new write.
    let revision = fixture.revision();
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::Admitted
    );
    assert_eq!(fixture.revision(), revision);

    // The same operation id with a different command is an explicit conflict.
    assert_eq!(
        fixture
            .coord
            .begin_provisioning(id1(), entry(2), operation)
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(fixture.revision(), revision);
}

#[tokio::test]
async fn begin_rejects_stale_versions_and_non_creating_lifecycles() {
    let mut fixture = Fixture::new(4).await;
    let operation = provisioning_op(0x52);
    assert_eq!(
        fixture
            .coord
            .begin_provisioning(id1(), entry(7), operation)
            .await
            .unwrap_err(),
        ControlError::StaleEntry
    );
    assert!(fixture.absence(&provisioning_key(id1())));

    assert_eq!(
        fixture
            .coord
            .begin_provisioning(IndexId::new(9).unwrap(), entry(1), operation)
            .await
            .unwrap_err(),
        ControlError::NotFound
    );

    // A tombstoned index may never begin provisioning.
    force_index_lifecycle(&fixture.model, 1, IndexLifecycle::DeletingUnprovisioned);
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::InvalidLifecycle
    );
    assert!(fixture.absence(&provisioning_key(id1())));
}

#[tokio::test]
async fn begin_conflicts_when_another_writer_wins_first() {
    let mut fixture = Fixture::new(4).await;
    let operation = provisioning_op(0x53);
    // Another authorized writer changes the exact index bytes before submit.
    fixture.connector.script().push(
        ScriptInvocation::AnyProvisioningTxn,
        ScriptAction::BeforeTxn(Box::new(|model: &mut Model| {
            let pair = model.current(&index_key(1)).unwrap().clone();
            let mut record = crate::catalog::codec::IndexRecord::decode(&pair.value).unwrap();
            record.lifecycle = IndexLifecycle::DeletingUnprovisioned;
            record.entry_version = EntryVersion::new(2).unwrap();
            let at = model.revision + 1;
            model.put_at(at, index_key(1), record.encode().unwrap(), 0);
            let mut meta = Vec::new();
            meta.extend_from_slice(&CID_BYTES);
            meta.extend_from_slice(&NATIVE.to_be_bytes());
            meta.extend_from_slice(&2u64.to_be_bytes());
            meta.extend_from_slice(&2u64.to_be_bytes());
            model.put_at(at, meta_key(), qcat(1, &meta), 0);
        })),
    );
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::Conflict
    );
    // No progress record or Begin receipt was written by the loser.
    assert!(fixture.absence(&provisioning_key(id1())));
    assert!(fixture.absence(&op_key(operation.operation_id())));
    // The external winner is untouched and a later explicit call must use it.
    assert_eq!(
        fixture.index_record().lifecycle,
        IndexLifecycle::DeletingUnprovisioned
    );
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::StaleEntry
    );
}

#[tokio::test]
async fn begin_loses_to_a_schema_replacement_and_rebinds_on_retry() {
    let mut fixture = Fixture::new(4).await;
    let operation = provisioning_op(0x54);
    let replacement_op = op(0x55);
    let retry_operation = provisioning_op(0x56);
    let replacement = SchemaDescriptor::from_schema(&simple_schema_u64()).unwrap();
    let descriptor = replacement.bytes().to_vec();
    let replacement_sha = *replacement.sha();
    let routing = RoutingTopology::new(4).unwrap();
    let replacement_digest = replace_schema_digest(replacement_op, 1, 1, &descriptor);

    // Pre-existing immutable records the replacement must not touch.
    let original_schema = fixture.value(&schema_key(1, 1)).unwrap();
    let original_name = fixture.value(&name_key("alpha")).unwrap();
    let original_name_mod = fixture
        .model
        .lock()
        .unwrap()
        .current(&name_key("alpha"))
        .unwrap()
        .mod_revision;

    // A coherent D02 replacement commits exactly between Begin's pinned read
    // and its fenced transaction.
    fixture.connector.script().push(
        ScriptInvocation::AnyProvisioningTxn,
        ScriptAction::BeforeTxn(Box::new(move |model: &mut Model| {
            let at = model.revision + 1;
            model.put_at(at, meta_key(), raw_meta(2, 2), 0);
            model.put_at(
                at,
                index_key(1),
                raw_index(
                    1,
                    "alpha",
                    IndexLifecycle::Creating,
                    2,
                    2,
                    &replacement_sha,
                    routing,
                ),
                0,
            );
            model.put_at(
                at,
                schema_key(1, 2),
                raw_schema(1, 2, &descriptor, &replacement_sha),
                0,
            );
            model.put_at(
                at,
                op_key(replacement_op),
                raw_receipt(
                    replacement_op,
                    crate::catalog::types::command_tag::REPLACE_SCHEMA,
                    &replacement_digest,
                    2,
                    1,
                    "alpha",
                    IndexLifecycle::Creating,
                    2,
                    &replacement_sha,
                ),
                0,
            );
        })),
    );

    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::Conflict
    );

    // The losing Begin wrote no partial progress, receipt or publication state.
    assert!(fixture.absence(&provisioning_key(id1())));
    assert!(fixture.absence(&op_key(operation.operation_id())));
    assert!(fixture.absence(&grant_key(logical_shard(4, 0))));
    assert!(fixture.absence(&recovery_key(logical_shard(4, 0))));

    // Every replacement record shares the one external MVCC revision.
    let replacement_revision = fixture
        .model
        .lock()
        .unwrap()
        .current(&index_key(1))
        .unwrap()
        .mod_revision;
    assert_eq!(fixture.revision(), replacement_revision);
    for key in [
        meta_key(),
        index_key(1),
        schema_key(1, 2),
        op_key(replacement_op),
    ] {
        assert_eq!(
            fixture
                .model
                .lock()
                .unwrap()
                .current(&key)
                .unwrap()
                .mod_revision,
            replacement_revision,
            "record {key:?} must share the replacement revision"
        );
    }

    // The replacement is canonical and leaves the old schema/name intact.
    let index = fixture.index_record();
    assert_eq!(index.lifecycle, IndexLifecycle::Creating);
    assert_eq!(index.entry_version, EntryVersion::new(2).unwrap());
    assert_eq!(
        index.schema_version,
        crate::catalog::SchemaVersion::new(2).unwrap()
    );
    assert_eq!(index.schema_sha, replacement_sha);
    assert_eq!(index.name.as_str(), "alpha");
    assert_eq!(index.routing, routing);
    assert_eq!(fixture.value(&schema_key(1, 1)).unwrap(), original_schema);
    assert_eq!(fixture.value(&name_key("alpha")).unwrap(), original_name);
    assert_eq!(
        fixture
            .model
            .lock()
            .unwrap()
            .current(&name_key("alpha"))
            .unwrap()
            .mod_revision,
        original_name_mod
    );
    let replacement_receipt = crate::catalog::codec::ReceiptRecord::decode(
        &fixture.value(&op_key(replacement_op)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        replacement_receipt.command_kind,
        crate::catalog::types::command_tag::REPLACE_SCHEMA
    );
    assert_eq!(replacement_receipt.catalog_version.get(), 2);
    assert_eq!(
        replacement_receipt.resulting_lifecycle,
        IndexLifecycle::Creating
    );
    assert_eq!(replacement_receipt.resulting_schema_sha, replacement_sha);

    // A new explicit Begin from the schema-replacement version binds version 2.
    let before_retry = fixture.revision();
    assert_eq!(
        fixture
            .coord
            .begin_provisioning(id1(), entry(2), retry_operation)
            .await
            .unwrap(),
        BeginOutcome::Admitted
    );
    assert_eq!(fixture.revision(), before_retry + 1);
    let index = fixture.index_record();
    assert_eq!(index.lifecycle, IndexLifecycle::Provisioning);
    assert_eq!(
        index.schema_version,
        crate::catalog::SchemaVersion::new(2).unwrap()
    );
    assert_eq!(index.schema_sha, replacement_sha);
    assert_eq!(index.name.as_str(), "alpha");
    assert_eq!(index.routing, routing);

    // One canonical zero-bitmap progress record, independently assembled.
    let progress = fixture.provisioning_record();
    assert_eq!(progress.operation, retry_operation);
    assert_eq!(progress.schema_version, index.schema_version);
    assert_eq!(progress.schema_sha, replacement_sha);
    assert_eq!(progress.routing, routing);
    assert_eq!(progress.bitmap, vec![0u8]);
    assert_eq!(
        fixture.value(&provisioning_key(id1())).unwrap(),
        raw_progress(1, retry_operation, 2, &replacement_sha, routing, &[0u8],)
    );
    let begin_receipt = crate::catalog::codec::ReceiptRecord::decode(
        &fixture
            .value(&op_key(retry_operation.operation_id()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        begin_receipt.command_kind,
        crate::catalog::types::command_tag::BEGIN_PROVISIONING
    );
    assert_eq!(begin_receipt.catalog_version.get(), 3);
    assert_eq!(
        begin_receipt.resulting_lifecycle,
        IndexLifecycle::Provisioning
    );
    assert_eq!(begin_receipt.resulting_schema_sha, replacement_sha);

    // The retry never reached the provider nor created a publication domain.
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);
    for shard in 0..4 {
        assert!(fixture.absence(&grant_key(logical_shard(4, shard))));
        assert!(fixture.absence(&recovery_key(logical_shard(4, shard))));
    }
}

// ---------------------------------------------------------------------------
// I2/I3 — per-shard progress and atomic domains.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn confirm_sets_only_one_bit_and_creates_only_missing_domains() {
    let mut fixture = Fixture::new(9).await;
    let operation = provisioning_op(0x61);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();

    let before = fixture.revision();
    assert_eq!(
        fixture.confirm(operation, 4).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    assert!(fixture.revision() > before);
    let progress = fixture.provisioning_record();
    assert_eq!(progress.bitmap, vec![0b0001_0000, 0b0000_0000]);
    let shard = logical_shard(9, 4);
    let grant =
        crate::catalog::codec::GrantAllocation::decode(&fixture.value(&grant_key(shard)).unwrap())
            .unwrap();
    assert_eq!(
        grant,
        crate::catalog::codec::GrantAllocation::initial(shard)
    );
    let recovery = crate::catalog::codec::RecoveryControl::decode(
        &fixture.value(&recovery_key(shard)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        recovery,
        crate::catalog::codec::RecoveryControl::initial(shard)
    );
    // Exactly the progress record plus the two missing domains.
    let spec = last_provisioning(&fixture.connector);
    assert_eq!(spec.kind, ProvisioningKind::Progress);
    assert_eq!(spec.shard, Some(4));
    assert_eq!(
        write_keys(&spec),
        vec![
            provisioning_key(id1()),
            grant_key(shard),
            recovery_key(shard)
        ]
    );

    // Repeated confirmation is a no-op that still verifies the pointer.
    let revision = fixture.revision();
    let get_calls = fixture.objects.get_calls();
    assert_eq!(
        fixture.confirm(operation, 4).await.unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.objects.get_calls(), get_calls + 1);

    // Later confirmations never clear the earlier bit.
    fixture.confirm(operation, 0).await.unwrap();
    fixture.confirm(operation, 8).await.unwrap();
    let progress = fixture.provisioning_record();
    assert_eq!(progress.bitmap, vec![0b0001_0001, 0b0000_0001]);
    assert!(progress.bit(4).unwrap());
    assert!(!progress.is_complete());
}

#[tokio::test]
async fn confirm_never_rewrites_an_established_domain() {
    let mut fixture = Fixture::new(4).await;
    let operation = provisioning_op(0x62);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();
    let shard = logical_shard(4, 2);
    // One exact domain already exists; the other is absent.
    let grant = crate::catalog::codec::GrantAllocation::initial(shard)
        .encode()
        .unwrap();
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, grant_key(shard), grant.clone(), 0);

    assert_eq!(
        fixture.confirm(operation, 2).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    // Only the progress record and the missing recovery domain were written.
    let spec = last_provisioning(&fixture.connector);
    assert_eq!(
        write_keys(&spec),
        vec![provisioning_key(id1()), recovery_key(shard)]
    );
    assert!(spec.compares.iter().any(
        |compare| matches!(compare, ControlCompare::ValueEq(key, value)
                if key == &grant_key(shard) && value == &grant)
    ));
    let stored = fixture.model.lock().unwrap();
    let record = stored.current(&grant_key(shard)).unwrap();
    assert_eq!(
        record.version, 1,
        "established domain must not be rewritten"
    );
    assert_eq!(record.value, grant);
}

// ---------------------------------------------------------------------------
// I3/I4 — rejections: pointer, domain, identity and fencing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn confirm_rejects_missing_or_invalid_authority() {
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x63);
    fixture.begin(operation).await.unwrap();

    for (fault, expected) in [
        (
            quervant_objectstore::FaultKind::ReadInterrupt,
            ControlError::Unavailable,
        ),
        (
            quervant_objectstore::FaultKind::Timeout,
            ControlError::Deadline,
        ),
    ] {
        let revision = fixture.revision();
        fixture.objects.set_get_fault(fault);
        assert_eq!(fixture.confirm(operation, 0).await.unwrap_err(), expected);
        assert_eq!(fixture.revision(), revision);
        // A transport failure abandons the local proof (D03 policy).
        fixture.reacquire().await;
    }
    let revision = fixture.revision();

    // Missing object.
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);

    // Malformed pointer bytes.
    let key = crate::publication::pointer_key(logical_shard(2, 0)).unwrap();
    fixture.objects.insert_raw(&key, &[0u8; 12]);
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );

    // Well-formed pointer for a different shard.
    let other = crate::publication::pointer_key(logical_shard(2, 1)).unwrap();
    fixture.objects.insert_raw(
        &key,
        &PublicationPointer::initial(logical_shard(2, 1))
            .encode()
            .unwrap(),
    );
    let _ = other;
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );

    // Non-initial (recovering) pointer.
    fixture.objects.insert_raw(&key, &non_initial_pointer(2, 0));
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );

    // Oversized pointer object.
    fixture.objects.insert_raw(&key, &vec![0u8; 513]);
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert!(fixture.absence(&grant_key(logical_shard(2, 0))));
}

#[tokio::test]
async fn confirm_rejects_corrupt_or_confirmed_domains_without_repair() {
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x64);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();
    let shard = logical_shard(2, 0);

    // A wrong-generation allocation is corruption, never a rewrite invitation.
    let mut bad = crate::catalog::codec::GrantAllocation::initial(shard);
    bad.recovery_generation = 2;
    let bytes = raw_grant(&bad);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, grant_key(shard), bytes, 0);
    let revision = fixture.revision();
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.revision(), revision);
    // The existing D03 admin policy abandons the proof on a non-semantic
    // failure; re-acquire explicitly before the next observation.
    fixture.reacquire().await;

    // A non-NORMAL recovery gate is corruption too.
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .delete_at(at, &grant_key(shard));
    let mut gate = crate::catalog::codec::RecoveryControl::initial(shard);
    gate.phase = 2;
    let bytes = raw_recovery(&gate);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, recovery_key(shard), bytes, 0);
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    fixture.reacquire().await;

    // A present domain that was rewritten is no longer immutable.
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .delete_at(at, &recovery_key(shard));
    let exact = crate::catalog::codec::RecoveryControl::initial(shard)
        .encode()
        .unwrap();
    let at = fixture.revision() + 1;
    {
        let mut model = fixture.model.lock().unwrap();
        model.put_at(at, recovery_key(shard), exact.clone(), 0);
        model.put_at(at + 1, recovery_key(shard), exact, 0);
    }
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    fixture.reacquire().await;

    // Wrong operation binding is rejected.
    let verified = fixture.begin(operation).await.unwrap();
    assert_eq!(verified, BeginOutcome::Admitted);
    assert_eq!(
        fixture.confirm(provisioning_op(0x65), 0).await.unwrap_err(),
        ControlError::OperationConflict
    );
    // Out-of-range ordinal.
    assert_eq!(
        fixture.confirm(operation, 2).await.unwrap_err(),
        ControlError::InvalidInput
    );
}

#[tokio::test]
async fn confirm_rejects_operational_gate_and_later_empty_allocation_before_confirmation() {
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x67);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();
    let shard = logical_shard(2, 0);
    let mut pair = [0u8; 16];
    pair[..8].copy_from_slice(&1u64.to_be_bytes());
    pair[8..].copy_from_slice(&2u64.to_be_bytes());
    let gate = crate::catalog::codec::RecoveryControl::operational(
        shard,
        crate::catalog::codec::PHASE_FENCING,
        pair,
    )
    .unwrap();
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, recovery_key(shard), raw_recovery(&gate), 0);
    let revision = fixture.revision();
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata,
        "provisioning never accepts a closed operational gate"
    );
    assert_eq!(fixture.revision(), revision);
    fixture.reacquire().await;

    // Restore a fresh fixture for the later-generation empty allocation shape.
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x68);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();
    let empty = crate::catalog::codec::GrantAllocation::empty(shard, 2);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .put_at(at, grant_key(shard), raw_grant(&empty), 0);
    let revision = fixture.revision();
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata,
        "provisioning never creates a later-generation allocation reset"
    );
    assert_eq!(fixture.revision(), revision);
}

#[tokio::test]
async fn confirm_with_a_set_bit_and_lost_domain_is_corruption() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x66);
    fixture.begin(operation).await.unwrap();
    fixture.seed_pointer(0);
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    // Remove a confirmed domain out of band: the bit is now unsupported.
    let shard = logical_shard(1, 0);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .delete_at(at, &grant_key(shard));
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn provisioning_operations_require_current_leadership() {
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x67);
    // Losing the durable leader lease fences every provisioning operation.
    fixture.model.lock().unwrap().expire(100);
    assert_eq!(
        fixture.coord.tick().await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        fixture.finish(operation, op(0x68)).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert!(fixture.absence(&provisioning_key(id1())));
    assert!(fixture.absence(&op_key(operation.operation_id())));
    assert!(fixture.absence(&op_key(op(0x68))));

    // A fresh handle with no local proof cannot mutate either.
    let mut fresh =
        CoordinatorDriver::new(fixture.connector.clone(), CoordinatorId::new(3).unwrap());
    assert_eq!(
        fresh
            .begin_provisioning(id1(), entry(1), operation)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert!(fixture.absence(&provisioning_key(id1())));
}

// ---------------------------------------------------------------------------
// I5 — finalization, replay and ambiguity.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn finish_requires_the_complete_exact_set_and_is_idempotent() {
    let mut fixture = Fixture::new(3).await;
    let operation = provisioning_op(0x71);
    let finish_operation = op(0x72);
    fixture.begin(operation).await.unwrap();
    fixture.seed_all_pointers();

    // Incomplete bitmap blocks Finish with no write.
    let revision = fixture.revision();
    assert_eq!(
        fixture
            .finish(operation, finish_operation)
            .await
            .unwrap_err(),
        ControlError::InvalidTransition
    );
    assert_eq!(fixture.revision(), revision);
    assert!(fixture.absence(&op_key(finish_operation)));

    for shard in 0..3 {
        fixture.confirm(operation, shard).await.unwrap();
    }
    assert!(fixture.provisioning_record().is_complete());

    // Missing pointer blocks Finish.
    let deletes = fixture.objects.delete_calls();
    fixture.delete_pointer(2).await;
    assert_eq!(
        fixture
            .finish(operation, finish_operation)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert!(fixture.absence(&op_key(finish_operation)));
    // A non-initial pointer blocks Finish too.
    let key = crate::publication::pointer_key(logical_shard(3, 2)).unwrap();
    fixture.objects.insert_raw(&key, &non_initial_pointer(3, 2));
    assert_eq!(
        fixture
            .finish(operation, finish_operation)
            .await
            .unwrap_err(),
        ControlError::InvalidAuthority
    );
    fixture.seed_pointer(2);

    let revision = fixture.revision();
    assert_eq!(
        fixture.finish(operation, finish_operation).await.unwrap(),
        FinishOutcome::Provisioned
    );
    assert!(fixture.revision() > revision);
    let record = fixture.index_record();
    assert_eq!(record.lifecycle, IndexLifecycle::Provisioned);
    assert_eq!(record.entry_version, EntryVersion::new(3).unwrap());
    let receipt = crate::catalog::codec::ReceiptRecord::decode(
        &fixture.value(&op_key(finish_operation)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        receipt.command_kind,
        crate::catalog::types::command_tag::FINISH_PROVISIONING
    );
    assert_eq!(receipt.resulting_lifecycle, IndexLifecycle::Provisioned);
    let spec = last_provisioning(&fixture.connector);
    assert_eq!(spec.kind, ProvisioningKind::Finish);
    assert_eq!(
        write_keys(&spec),
        vec![meta_key(), index_key(1), op_key(finish_operation)]
    );
    // The progress record is retained, unchanged.
    assert!(fixture.provisioning_record().is_complete());

    // Exact replay of the same Finish operation is a no-op.
    let revision = fixture.revision();
    assert_eq!(
        fixture.finish(operation, finish_operation).await.unwrap(),
        FinishOutcome::AlreadyProvisioned
    );
    assert_eq!(fixture.revision(), revision);
    // A different Finish operation cannot create a second transition.
    assert_eq!(
        fixture.finish(operation, op(0x73)).await.unwrap(),
        FinishOutcome::AlreadyProvisioned
    );
    assert_eq!(fixture.revision(), revision);
    assert!(fixture.absence(&op_key(op(0x73))));
    // Begin replay after completion reports completion, never admission.
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::AlreadyProvisioned
    );
    // And confirmation remains a no-op.
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );

    // No P1 operation issued a provider write or delete.
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), deletes + 1);
    assert_eq!(fixture.objects.conditional_write_calls(), 0);
}

#[tokio::test]
async fn finish_rejects_a_missing_domain_without_repair() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x74);
    let finish_operation = op(0x75);
    fixture.begin(operation).await.unwrap();
    fixture.seed_pointer(0);
    fixture.confirm(operation, 0).await.unwrap();
    let shard = logical_shard(1, 0);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .delete_at(at, &recovery_key(shard));
    let revision = fixture.revision();
    assert_eq!(
        fixture
            .finish(operation, finish_operation)
            .await
            .unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.revision(), revision);
    assert!(fixture.absence(&op_key(finish_operation)));
    assert_eq!(
        fixture.index_record().lifecycle,
        IndexLifecycle::Provisioning
    );
}

#[tokio::test]
async fn uncertain_replies_are_ambiguous_and_reconcile_on_a_later_call() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x76);

    // Lost reply after the Begin actually applied: ambiguous, then replay works.
    fixture.connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(
        fixture.index_record().lifecycle,
        IndexLifecycle::Provisioning
    );
    fixture.connector.set_faults(Faults::default());
    fixture.reacquire().await;
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::Admitted
    );
    let revision = fixture.revision();
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::Admitted
    );
    assert_eq!(fixture.revision(), revision);

    // Lost reply before apply: still ambiguous, and the retry commits.
    fixture.connector.set_faults(Faults {
        txn: Some(TxnFault::FailBeforeApply),
        ..Faults::default()
    });
    fixture.seed_pointer(0);
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert!(!fixture.provisioning_record().bit(0).unwrap());
    fixture.connector.set_faults(Faults::default());
    fixture.reacquire().await;
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );

    // Lost reply after the Finish applied reconciles to AlreadyProvisioned.
    fixture.connector.set_faults(Faults {
        txn: Some(TxnFault::ApplyThenFail),
        ..Faults::default()
    });
    assert_eq!(
        fixture.finish(operation, op(0x77)).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    fixture.connector.set_faults(Faults::default());
    fixture.reacquire().await;
    assert_eq!(
        fixture.finish(operation, op(0x77)).await.unwrap(),
        FinishOutcome::AlreadyProvisioned
    );
}

#[tokio::test]
async fn provisioning_waits_for_a_typed_deadline_not_a_longer_budget() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x78);
    fixture.begin(operation).await.unwrap();
    fixture.seed_pointer(0);
    // A metadata read that never completes must surface as Deadline, with no
    // transaction submitted and no bit written.
    let txns = fixture.connector.txn_calls();
    fixture
        .connector
        .script()
        .push(ScriptInvocation::AnyRange, ScriptAction::Pending);
    let start = tokio::time::Instant::now();
    let result = fixture.confirm(operation, 0).await;
    assert_eq!(result.unwrap_err(), ControlError::Deadline);
    assert!(start.elapsed() <= crate::control::backend::OPERATION_BUDGET + Duration::from_secs(1));
    assert_eq!(fixture.connector.txn_calls(), txns);
    assert!(!fixture.provisioning_record().bit(0).unwrap());
}

// ---------------------------------------------------------------------------
// I2 — bitmap sizes across the admitted topology range.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn progress_bitmaps_are_canonical_for_one_eight_nine_and_1024_shards() {
    for count in [1u32, 8, 9, 1024] {
        let mut fixture = Fixture::new(count).await;
        let operation = provisioning_op(0x79);
        fixture.begin(operation).await.unwrap();
        let expected_len = usize::try_from(count.div_ceil(8)).unwrap();
        assert_eq!(fixture.provisioning_record().bitmap.len(), expected_len);
        fixture.seed_all_pointers();
        let mut seen = std::collections::BTreeSet::new();
        for shard in [0u32, count / 2, count - 1] {
            let expected = if seen.insert(shard) {
                ConfirmOutcome::Confirmed
            } else {
                ConfirmOutcome::AlreadyConfirmed
            };
            assert_eq!(fixture.confirm(operation, shard).await.unwrap(), expected);
        }
        let progress = fixture.provisioning_record();
        assert_eq!(progress.bitmap.len(), expected_len);
        assert!(!progress.is_complete() || count == 1);
        assert!(progress.bit(0).unwrap());
        assert!(progress.bit(count - 1).unwrap());
        // Complete the full set and finish.
        for shard in 0..count {
            fixture.confirm(operation, shard).await.unwrap();
        }
        assert!(fixture.provisioning_record().is_complete());
        assert_eq!(
            fixture
                .finish(operation, op(u8::try_from(count % 251).unwrap() + 1))
                .await
                .unwrap(),
            FinishOutcome::Provisioned
        );
    }
}

// ---------------------------------------------------------------------------
// I1/I6 — placement admission and lifecycle transitions.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn placement_survives_provisioning_and_rename() {
    let mut fixture = Fixture::new(4).await;
    assert_eq!(
        fixture.coord.manage_index(id1(), policy()).await.unwrap(),
        ChangeOutcome::Changed
    );
    let operation = provisioning_op(0x7a);
    fixture.begin(operation).await.unwrap();
    let view = read_view(&fixture.connector).await;
    assert_eq!(view.managed().len(), 1);
    assert!(view.managed()[0].catalog_current());
    // Lifecycle alone must not increment desired assignment revisions.
    let state_rev = view.state_revision();
    assert_eq!(
        read_view(&fixture.connector).await.state_revision(),
        state_rev
    );

    fixture.seed_all_pointers();
    for shard in 0..4 {
        fixture.confirm(operation, shard).await.unwrap();
    }
    assert_eq!(
        fixture.finish(operation, op(0x7b)).await.unwrap(),
        FinishOutcome::Provisioned
    );
    let view = read_view(&fixture.connector).await;
    assert!(view.managed()[0].catalog_current());
    assert_eq!(view.state_revision(), state_rev);

    // A rename in `Provisioned` still matches the frozen binding.
    rename_in_model(&fixture.model, 1, "alpha", "beta", 4, 2);
    let view = read_view(&fixture.connector).await;
    assert!(view.managed()[0].catalog_current());

    // A schema/routing mismatch still invalidates the binding.
    force_index_schema(&fixture.model, 1, 2);
    let view = read_view(&fixture.connector).await;
    assert!(!view.managed()[0].catalog_current());

    // Deleting/deleted removes placement.
    force_index_lifecycle(&fixture.model, 1, IndexLifecycle::Deleted);
    let view = read_view(&fixture.connector).await;
    assert!(!view.managed()[0].catalog_current());
}

#[tokio::test]
async fn scheduler_keeps_provisioning_and_provisioned_placements() {
    use crate::control::scheduler::{Step, choose_step};
    let mut fixture = Fixture::new(1).await;
    fixture
        .coord
        .manage_index(id1(), policy_one())
        .await
        .unwrap();
    let operation = provisioning_op(0x7c);
    // Creating is stable for an unmanaged candidate-free state (no nodes).
    let snapshot = snapshot_of(&fixture.connector, None, None).await.unwrap();
    assert!(!matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveManaged(_))
    ));

    fixture.begin(operation).await.unwrap();
    let snapshot = snapshot_of(&fixture.connector, None, None).await.unwrap();
    assert!(snapshot.catalog_current(&snapshot.state.managed[0]));
    assert_eq!(
        snapshot
            .matched_catalog_entry(&snapshot.state.managed[0])
            .expect("pinned placement binding")
            .lifecycle(),
        IndexLifecycle::Provisioning,
    );
    assert!(!matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveManaged(_))
    ));

    fixture.seed_pointer(0);
    fixture.confirm(operation, 0).await.unwrap();
    fixture.finish(operation, op(0x7d)).await.unwrap();
    let snapshot = snapshot_of(&fixture.connector, None, None).await.unwrap();
    assert!(snapshot.catalog_current(&snapshot.state.managed[0]));
    assert_eq!(
        snapshot
            .matched_catalog_entry(&snapshot.state.managed[0])
            .expect("pinned placement binding")
            .lifecycle(),
        IndexLifecycle::Provisioned,
    );
    assert!(!matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveManaged(_))
    ));

    force_index_lifecycle(&fixture.model, 1, IndexLifecycle::Deleted);
    let snapshot = snapshot_of(&fixture.connector, None, None).await.unwrap();
    assert!(!snapshot.catalog_current(&snapshot.state.managed[0]));
    assert!(matches!(
        choose_step(&snapshot).unwrap(),
        Some(Step::RemoveManaged(_))
    ));
}

// ---------------------------------------------------------------------------
// Fixture helpers: independent raw records and external D02-style mutations.
// ---------------------------------------------------------------------------

fn qcat_bytes(kind: u8, body: &[u8]) -> Vec<u8> {
    qcat(kind, body)
}

fn raw_grant(record: &crate::catalog::codec::GrantAllocation) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(record.cluster_id.as_bytes());
    body.extend_from_slice(&record.index_id.get().to_be_bytes());
    body.extend_from_slice(&record.shard.to_be_bytes());
    body.extend_from_slice(&record.recovery_generation.to_be_bytes());
    body.push(record.presence_flags());
    if let (Some(highest_epoch), Some(grant)) = (record.highest_epoch, record.grant) {
        body.extend_from_slice(&highest_epoch.to_be_bytes());
        body.extend_from_slice(&grant.grant_id);
        body.extend_from_slice(&grant.node.to_be_bytes());
        body.extend_from_slice(&grant.incarnation.to_be_bytes());
        body.extend_from_slice(&grant.assignment_revision.to_be_bytes());
        body.extend_from_slice(&grant.schema_version.to_be_bytes());
        body.extend_from_slice(&grant.schema_sha);
        body.extend_from_slice(&grant.routing_shard_count.to_be_bytes());
        body.extend_from_slice(&grant.routing_hash_tag.to_be_bytes());
        body.extend_from_slice(&grant.routing_version.to_be_bytes());
    }
    qcat_bytes(7, &body)
}

fn raw_recovery(record: &crate::catalog::codec::RecoveryControl) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(record.cluster_id.as_bytes());
    body.extend_from_slice(&record.index_id.get().to_be_bytes());
    body.extend_from_slice(&record.shard.to_be_bytes());
    body.extend_from_slice(&record.effective_generation.to_be_bytes());
    body.push(record.phase);
    body.push(record.operation_present());
    if let Some(operation) = record.operation() {
        body.extend_from_slice(&operation);
    }
    qcat_bytes(8, &body)
}

/// Independently assembled QCAT meta record (kind 1).
fn raw_meta(next_index: u64, catalog_version: u64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&NATIVE.to_be_bytes());
    body.extend_from_slice(&next_index.to_be_bytes());
    body.extend_from_slice(&catalog_version.to_be_bytes());
    qcat_bytes(1, &body)
}

/// Independently assembled QCAT index record (kind 2).
fn raw_index(
    id: u64,
    name: &str,
    lifecycle: IndexLifecycle,
    entry_version: u64,
    schema_version: u64,
    schema_sha: &[u8; 32],
    routing: RoutingTopology,
) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&id.to_be_bytes());
    body.push(u8::try_from(name_bytes.len()).unwrap());
    body.extend_from_slice(name_bytes);
    body.push(lifecycle.tag());
    body.extend_from_slice(&entry_version.to_be_bytes());
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(schema_sha);
    body.extend_from_slice(&routing.shard_count().to_be_bytes());
    body.extend_from_slice(&routing.hash_tag().to_be_bytes());
    body.extend_from_slice(&routing.routing_version().to_be_bytes());
    qcat_bytes(2, &body)
}

/// Independently assembled QCAT schema record (kind 4).
fn raw_schema(id: u64, version: u64, descriptor: &[u8], schema_sha: &[u8; 32]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&id.to_be_bytes());
    body.extend_from_slice(&version.to_be_bytes());
    body.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
    body.extend_from_slice(descriptor);
    body.extend_from_slice(schema_sha);
    qcat_bytes(4, &body)
}

/// Independently assembled QCAT operation receipt (kind 5).
#[allow(clippy::too_many_arguments)]
fn raw_receipt(
    operation: OperationId,
    command_kind: u8,
    command_sha: &[u8; 32],
    catalog_version: u64,
    id: u64,
    name: &str,
    lifecycle: IndexLifecycle,
    schema_version: u64,
    schema_sha: &[u8; 32],
) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(operation.as_bytes());
    body.push(command_kind);
    body.extend_from_slice(command_sha);
    body.extend_from_slice(&catalog_version.to_be_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    body.push(u8::try_from(name_bytes.len()).unwrap());
    body.extend_from_slice(name_bytes);
    body.push(lifecycle.tag());
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(schema_sha);
    qcat_bytes(5, &body)
}

/// Independently assembled QCAT provisioning progress record (kind 6).
fn raw_progress(
    id: u64,
    operation: ProvisioningOperationId,
    schema_version: u64,
    schema_sha: &[u8; 32],
    routing: RoutingTopology,
    bitmap: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&CID_BYTES);
    body.extend_from_slice(&id.to_be_bytes());
    body.extend_from_slice(operation.as_bytes());
    body.extend_from_slice(&schema_version.to_be_bytes());
    body.extend_from_slice(schema_sha);
    body.extend_from_slice(&routing.shard_count().to_be_bytes());
    body.extend_from_slice(&routing.hash_tag().to_be_bytes());
    body.extend_from_slice(&routing.routing_version().to_be_bytes());
    body.extend_from_slice(&u16::try_from(bitmap.len()).unwrap().to_be_bytes());
    body.extend_from_slice(bitmap);
    qcat_bytes(6, &body)
}

/// The canonical D02 `ReplaceSchema` command digest, assembled independently.
fn replace_schema_digest(
    operation: OperationId,
    id: u64,
    expected: u64,
    descriptor: &[u8],
) -> [u8; 32] {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"quervant-catalog-command-v1\0");
    bytes.extend_from_slice(&CID_BYTES);
    bytes.extend_from_slice(operation.as_bytes());
    bytes.push(crate::catalog::types::command_tag::REPLACE_SCHEMA);
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(&expected.to_be_bytes());
    bytes.extend_from_slice(&u32::try_from(descriptor.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(descriptor);
    Sha256::digest(&bytes).into()
}

/// Replace the index lifecycle in place (external-writer fixture).
fn force_index_lifecycle(model: &Arc<Mutex<Model>>, id: u64, lifecycle: IndexLifecycle) {
    let mut model = model.lock().unwrap();
    let pair = model.current(&index_key(id)).unwrap().clone();
    let mut record = crate::catalog::codec::IndexRecord::decode(&pair.value).unwrap();
    record.lifecycle = lifecycle;
    let name_key = name_key(record.name.as_str());
    let at = model.revision + 1;
    model.put_at(at, index_key(id), record.encode().unwrap(), 0);
    if lifecycle == IndexLifecycle::Deleted {
        // A terminal tombstone releases its name binding.
        model.delete_at(at, &name_key);
    }
}

/// Replace the current schema reference with a real, independently written
/// schema record (schema/routing mismatch fixture).
fn force_index_schema(model: &Arc<Mutex<Model>>, id: u64, version: u64) {
    let descriptor = SchemaDescriptor::from_schema(&simple_schema_u64()).unwrap();
    let sha = *descriptor.sha();
    let mut model = model.lock().unwrap();
    let pair = model.current(&index_key(id)).unwrap().clone();
    let mut record = crate::catalog::codec::IndexRecord::decode(&pair.value).unwrap();
    let schema_version = crate::catalog::SchemaVersion::new(version).unwrap();
    record.schema_version = schema_version;
    record.schema_sha = sha;
    let at = model.revision + 1;
    let schema = crate::catalog::codec::SchemaRecord {
        cluster_id: cid(),
        index_id: IndexId::new(id).unwrap(),
        schema_version,
        descriptor: descriptor.bytes().to_vec(),
        schema_sha: sha,
    };
    model.put_at(at, schema_key(id, version), schema.encode().unwrap(), 0);
    model.put_at(at, index_key(id), record.encode().unwrap(), 0);
}

/// A valid external D02-style rename: new meta version, index name/entry version,
/// released old name binding and a new one. No product code runs here.
fn rename_in_model(
    model: &Arc<Mutex<Model>>,
    id: u64,
    old_name: &str,
    new_name: &str,
    count: u32,
    base: i64,
) {
    let mut model = model.lock().unwrap();
    let pair = model.current(&index_key(id)).unwrap().clone();
    let mut record = crate::catalog::codec::IndexRecord::decode(&pair.value).unwrap();
    assert_eq!(record.name.as_str(), old_name);
    let next = record.entry_version.get() + 1;
    record.name = crate::catalog::IndexName::new(new_name).unwrap();
    record.entry_version = EntryVersion::new(next).unwrap();
    let at = model.revision + 1;
    model.put_at(at, index_key(id), record.encode().unwrap(), 0);
    let mut meta = Vec::new();
    meta.extend_from_slice(&CID_BYTES);
    meta.extend_from_slice(&NATIVE.to_be_bytes());
    meta.extend_from_slice(&(id + 1).to_be_bytes());
    meta.extend_from_slice(&next.to_be_bytes());
    model.put_at(at, meta_key(), qcat(1, &meta), 0);
    model.delete_at(at, &name_key(old_name));
    let mut name_body = Vec::new();
    name_body.extend_from_slice(&CID_BYTES);
    name_body.push(u8::try_from(new_name.len()).unwrap());
    name_body.extend_from_slice(new_name.as_bytes());
    name_body.extend_from_slice(&id.to_be_bytes());
    model.put_at(at, name_key(new_name), qcat(3, &name_body), 0);
    let _ = (count, base);
}

// ---------------------------------------------------------------------------
// Provisioning transaction route policy (I3/I4 bounds and key admissibility).
// ---------------------------------------------------------------------------

fn put(key: Vec<u8>, value: Vec<u8>) -> ControlWrite {
    ControlWrite::Put {
        key,
        value,
        lease: None,
    }
}

fn value_eq(key: Vec<u8>, value: Vec<u8>) -> ControlCompare {
    ControlCompare::ValueEq(key, value)
}

fn begin_writes() -> Vec<ControlWrite> {
    vec![
        put(meta_key(), vec![1]),
        put(index_key(1), vec![2]),
        put(provisioning_key(id1()), vec![3]),
        put(op_key(op(0x11)), vec![4]),
    ]
}

fn begin_compares() -> Vec<ControlCompare> {
    vec![
        value_eq(meta_key(), vec![1]),
        ControlCompare::ModRevisionEq(index_key(1), 1),
        ControlCompare::LeaseEq(leader_key(), 1),
    ]
}

fn begin_spec() -> ProvisioningTxn {
    ProvisioningTxn {
        kind: ProvisioningKind::Begin,
        index: id1(),
        operation: provisioning_op(0x11),
        shard: None,
        compares: begin_compares(),
        writes: begin_writes(),
    }
}

fn progress_spec() -> ProvisioningTxn {
    let shard = logical_shard(4, 2);
    ProvisioningTxn {
        kind: ProvisioningKind::Progress,
        index: id1(),
        operation: provisioning_op(0x11),
        shard: Some(2),
        compares: vec![
            value_eq(meta_key(), vec![1]),
            ControlCompare::ModRevisionEq(provisioning_key(id1()), 3),
            ControlCompare::VersionEq(grant_key(shard), 0),
            ControlCompare::ValueEq(recovery_key(shard), vec![9]),
        ],
        writes: vec![
            put(provisioning_key(id1()), vec![3]),
            put(grant_key(shard), vec![5]),
            put(recovery_key(shard), vec![6]),
        ],
    }
}

#[test]
fn provisioning_transaction_route_is_exact_and_bounded() {
    // The committed shapes are admitted.
    begin_spec().validate().unwrap();
    progress_spec().validate().unwrap();
    let finish = ProvisioningTxn {
        kind: ProvisioningKind::Finish,
        compares: begin_compares(),
        writes: vec![
            put(meta_key(), vec![1]),
            put(index_key(1), vec![2]),
            put(op_key(op(0x12)), vec![4]),
        ],
        ..begin_spec()
    };
    finish.validate().unwrap();

    // Beginning with the wrong number of writes is rejected.
    let mut too_many = begin_spec();
    too_many.writes.push(put(name_key("alpha"), vec![1]));
    assert_eq!(
        too_many.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut too_few = begin_spec();
    too_few.writes.pop();
    assert_eq!(
        too_few.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Finish may write exactly its three records.
    let mut finish_too_many = finish.clone();
    finish_too_many
        .writes
        .push(put(provisioning_key(id1()), vec![1]));
    assert_eq!(
        finish_too_many.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Begin never writes a publication domain.
    let mut begin_domain = begin_spec();
    begin_domain
        .writes
        .push(put(grant_key(logical_shard(4, 0)), vec![1]));
    assert_eq!(
        begin_domain.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Progress writes only its exact shard's domains plus progress.
    for (kind, shard) in [
        (ProvisioningKind::Progress, None),
        (ProvisioningKind::Progress, Some(1024)),
    ] {
        let mut spec = progress_spec();
        spec.kind = kind;
        spec.shard = shard;
        assert_eq!(
            spec.validate().unwrap_err(),
            ControlError::CorruptMetadata,
            "progress shard {shard:?}"
        );
    }
    let mut progress_other_shard = progress_spec();
    progress_other_shard
        .writes
        .push(put(grant_key(logical_shard(4, 3)), vec![1]));
    assert_eq!(
        progress_other_shard.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut progress_index_write = progress_spec();
    progress_index_write.writes.push(put(index_key(1), vec![1]));
    assert_eq!(
        progress_index_write.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut progress_compare_other = progress_spec();
    progress_compare_other
        .compares
        .push(ControlCompare::VersionEq(grant_key(logical_shard(4, 3)), 0));
    assert_eq!(
        progress_compare_other.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut progress_op_compare = progress_spec();
    progress_op_compare
        .compares
        .push(ControlCompare::VersionEq(op_key(op(1)), 0));
    assert_eq!(
        progress_op_compare.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Deletes, leased writes and prefix compares are never provisioning writes.
    let mut delete = begin_spec();
    delete.writes = vec![
        put(meta_key(), vec![1]),
        put(index_key(1), vec![2]),
        put(provisioning_key(id1()), vec![3]),
        ControlWrite::DeleteExact(op_key(op(0x11))),
    ];
    assert_eq!(
        delete.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut leased = begin_spec();
    leased.writes[0] = ControlWrite::Put {
        key: meta_key(),
        value: vec![1],
        lease: Some(7),
    };
    assert_eq!(
        leased.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut prefix = begin_spec();
    prefix
        .compares
        .push(ControlCompare::PrefixVersionZero(meta_key()));
    assert_eq!(
        prefix.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // A lease compare is only meaningful on the leader key.
    let mut wrong_lease = begin_spec();
    wrong_lease
        .compares
        .push(ControlCompare::LeaseEq(meta_key(), 1));
    assert_eq!(
        wrong_lease.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Duplicate writes and duplicate compare identities are rejected.
    let mut duplicate = begin_spec();
    duplicate.writes[1] = put(index_key(1), vec![9]);
    duplicate.writes.push(put(index_key(1), vec![10]));
    assert_eq!(
        duplicate.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut duplicate_compare = begin_spec();
    duplicate_compare
        .compares
        .push(ControlCompare::ValueEq(meta_key(), vec![2]));
    assert_eq!(
        duplicate_compare.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // Foreign, uppercase and unknown keys are rejected at this boundary.
    for key in [
        b"/quervant/v1/catalog/indexes/0000000000000002".to_vec(),
        b"/quervant/v1/catalog/provisioning/0000000000000002".to_vec(),
        b"/quervant/v1/catalog/ops/FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF".to_vec(),
        b"/quervant/v1/publication/grants/0000000000000001/0000000A".to_vec(),
        b"/quervant/v1/other".to_vec(),
        b"/quervant/v1/catalog/schemas/0000000000000002/0000000000000001".to_vec(),
        b"/quervant/v1/catalog/names/Bad".to_vec(),
    ] {
        let mut spec = begin_spec();
        spec.compares
            .push(ControlCompare::VersionEq(key.clone(), 0));
        assert_eq!(
            spec.validate().unwrap_err(),
            ControlError::CorruptMetadata,
            "key {key:?}"
        );
    }
    // Wrong argument bounds.
    let mut no_compares = begin_spec();
    no_compares.compares.clear();
    assert_eq!(
        no_compares.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut no_writes = begin_spec();
    no_writes.writes.clear();
    assert_eq!(
        no_writes.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut too_many_compares = begin_spec();
    for _ in 0..96 {
        too_many_compares
            .compares
            .push(ControlCompare::VersionEq(name_key("alpha"), 0));
    }
    assert_eq!(
        too_many_compares.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut empty_value = begin_spec();
    empty_value.compares = vec![value_eq(meta_key(), Vec::new())];
    assert_eq!(
        empty_value.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut bad_revision = begin_spec();
    bad_revision.compares = vec![ControlCompare::ModRevisionEq(meta_key(), 0)];
    assert_eq!(
        bad_revision.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let mut negative_version = begin_spec();
    negative_version.compares = vec![ControlCompare::VersionEq(meta_key(), -1)];
    assert_eq!(
        negative_version.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    // Aggregate input stays bounded.
    let mut oversized = begin_spec();
    oversized.compares = (0..5)
        .map(|_| value_eq(meta_key(), vec![0u8; 60 * 1024]))
        .collect();
    assert_eq!(
        oversized.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );

    // The ordinary control route keeps its three-write cap and key policy.
    let ordinary = ControlTxn {
        compares: vec![ControlCompare::ModRevisionEq(meta_key(), 1)],
        writes: vec![
            put(meta_key(), vec![1]),
            put(index_key(1), vec![2]),
            put(provisioning_key(id1()), vec![3]),
            put(op_key(op(1)), vec![4]),
        ],
    };
    assert_eq!(
        ordinary.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
    let ordinary_key = ControlTxn {
        compares: vec![ControlCompare::ModRevisionEq(term_key(), 1)],
        writes: vec![put(index_key(1), vec![2])],
    };
    assert_eq!(
        ordinary_key.validate().unwrap_err(),
        ControlError::CorruptMetadata
    );
}

#[tokio::test]
async fn stale_term_and_leader_fence_provisioning_without_writes() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x7e);
    // Install a valid later term and matching leader record for another
    // Coordinator in one revision: the old session's proof is now stale.
    let next_term = 2u64; // `acquired` elected term 1
    let leader = LeaderRecord {
        term: LeadershipTerm::new(next_term).unwrap(),
        coordinator_id: CoordinatorId::new(2).unwrap(),
        lease_id: 77,
    };
    let release = fixture.revision() + 1;
    let install = release + 1;
    {
        let mut model = fixture.model.lock().unwrap();
        model.delete_at(release, &leader_key());
        model.put_at(
            install,
            term_key(),
            crate::control::codec::encode_term(&CID_BYTES, NATIVE, TermRecord { term: next_term }),
            0,
        );
        model.put_at(
            install,
            leader_key(),
            crate::control::codec::encode_leader(&CID_BYTES, NATIVE, leader),
            77,
        );
    }
    let revision = fixture.revision();
    assert_eq!(
        fixture.begin(operation).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(
        fixture.finish(operation, op(0x7f)).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(fixture.revision(), revision);
    assert!(fixture.absence(&provisioning_key(id1())));
}

#[tokio::test]
async fn foreign_or_malformed_submitted_replies_are_ambiguous() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x80);
    for fault in [TxnFault::WrongNative, TxnFault::ZeroRevision] {
        fixture.connector.set_faults(Faults {
            txn: Some(fault),
            ..Faults::default()
        });
        assert_eq!(
            fixture.begin(operation).await.unwrap_err(),
            ControlError::AmbiguousWrite
        );
        // The uncertain reply is never treated as a definite abort or success.
        assert!(fixture.absence(&provisioning_key(id1())));
        fixture.connector.set_faults(Faults::default());
        fixture.reacquire().await;
    }
    // A later explicit call commits from a fresh view.
    assert_eq!(
        fixture.begin(operation).await.unwrap(),
        BeginOutcome::Admitted
    );
}

#[tokio::test]
async fn compacted_pinned_provisioning_read_is_a_typed_failure() {
    let mut fixture = Fixture::new(1).await;
    let operation = provisioning_op(0x81);
    fixture.begin(operation).await.unwrap();
    fixture.seed_pointer(0);
    // Capture the first confirm range, then compact exactly that revision so
    // the next pinned read can no longer be served.
    fixture.connector.script().push(
        ScriptInvocation::AnyRange,
        ScriptAction::CaptureRangeThen(Box::new(|model: &mut Model| {
            // Advance one revision, then compact it so the captured pinned
            // revision can no longer be served.
            let next = model.revision + 1;
            model.put_at(next, b"/quervant/v1/test/external".to_vec(), vec![1], 0);
            model.compact(next);
        })),
    );
    assert_eq!(
        fixture.confirm(operation, 0).await.unwrap_err(),
        ControlError::SnapshotExpired
    );
    // The operation itself wrote no progress or domain record (the external
    // fixture advance/compaction is the only revision change).
    assert!(!fixture.provisioning_record().bit(0).unwrap());
    assert!(fixture.absence(&grant_key(logical_shard(1, 0))));
}

// ---------------------------------------------------------------------------
// D04-P2 — durable authority initialization (I1–I6).
// ---------------------------------------------------------------------------

fn qualified_store() -> FakeObjectStore {
    FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    )
}

fn pointer_object(fixture: &Fixture, shard: u32) -> Vec<u8> {
    let key = crate::publication::pointer_key(logical_shard(fixture.count, shard)).unwrap();
    fixture.objects.object(&key).expect("pointer object")
}

fn pointer_key_of(fixture: &Fixture, shard: u32) -> ObjectKey {
    crate::publication::pointer_key(logical_shard(fixture.count, shard)).unwrap()
}

/// A forwarding conditional store whose read/create outcomes can be scripted
/// once for the exact initialization ordering under test. All unscripted calls
/// reach the real fake provider boundary.
struct ScriptedStore {
    inner: FakeObjectStore,
    state: Mutex<ScriptState>,
}

#[derive(Default)]
struct ScriptState {
    reads: VecDeque<ReadScript>,
    creates: VecDeque<CreateScript>,
    read_calls: u64,
    create_calls: u64,
    cas_calls: u64,
    delete_calls: u64,
}

#[derive(Clone, Copy)]
enum ReadScript {
    Absent,
}

#[derive(Clone, Copy)]
enum CreateScript {
    Conflict,
    OkWithoutWriting,
    OutcomeUnknownWithoutWriting,
}

impl ScriptedStore {
    fn new(inner: FakeObjectStore) -> Self {
        Self {
            inner,
            state: Mutex::new(ScriptState::default()),
        }
    }

    fn script_read(&self, script: ReadScript) {
        self.state.lock().unwrap().reads.push_back(script);
    }

    fn script_create(&self, script: CreateScript) {
        self.state.lock().unwrap().creates.push_back(script);
    }

    fn counts(&self) -> (u64, u64, u64, u64) {
        let state = self.state.lock().unwrap();
        (
            state.read_calls,
            state.create_calls,
            state.cas_calls,
            state.delete_calls,
        )
    }
}

impl ObjectStore for ScriptedStore {
    fn capabilities(&self) -> ObjectStoreCapabilities {
        self.inner.capabilities()
    }

    async fn put(
        &self,
        key: &ObjectKey,
        expected: &ContentDescriptor,
        body: &[u8],
        precondition: PutPrecondition,
        limits: &TransferLimits,
    ) -> Result<PutOutcome, ObjectStoreError> {
        self.inner
            .put(key, expected, body, precondition, limits)
            .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        range: Option<quervant_objectstore::ByteRange>,
        limits: &TransferLimits,
    ) -> Result<Vec<u8>, ObjectStoreError> {
        self.inner.get(key, range, limits).await
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, ObjectStoreError> {
        self.inner.head(key).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStoreError> {
        self.state.lock().unwrap().delete_calls += 1;
        self.inner.delete(key).await
    }
}

impl ConditionalObjectStore for ScriptedStore {
    async fn read_versioned(
        &self,
        key: &ObjectKey,
        limits: &TransferLimits,
    ) -> Result<VersionedObject, ObjectStoreError> {
        let script = {
            let mut state = self.state.lock().unwrap();
            state.read_calls += 1;
            state.reads.pop_front()
        };
        match script {
            Some(ReadScript::Absent) => Err(ObjectStoreError::NotFound { key: key.clone() }),
            None => self.inner.read_versioned(key, limits).await,
        }
    }

    async fn create_if_absent(
        &self,
        key: &ObjectKey,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        let script = {
            let mut state = self.state.lock().unwrap();
            state.create_calls += 1;
            state.creates.pop_front()
        };
        match script {
            Some(CreateScript::Conflict) => Err(ConditionalWriteError::Conflict),
            Some(CreateScript::OkWithoutWriting) => Ok(()),
            Some(CreateScript::OutcomeUnknownWithoutWriting) => Err(
                ConditionalWriteError::OutcomeUnknown(ObjectStoreError::Timeout),
            ),
            None => {
                self.inner
                    .create_if_absent(key, content, body, limits)
                    .await
            }
        }
    }

    async fn compare_and_swap(
        &self,
        key: &ObjectKey,
        expected_version: &quervant_objectstore::ObjectVersion,
        content: &ContentDescriptor,
        body: &[u8],
        limits: &TransferLimits,
    ) -> Result<(), ConditionalWriteError> {
        self.state.lock().unwrap().cas_calls += 1;
        self.inner
            .compare_and_swap(key, expected_version, content, body, limits)
            .await
    }
}

#[tokio::test]
async fn initialize_creates_one_canonical_pointer_and_guarded_progress() {
    let mut fixture = Fixture::with_objects(2, qualified_store()).await;
    let operation = provisioning_op(0x90);
    fixture.begin(operation).await.unwrap();
    assert_eq!(fixture.objects.versioned_read_calls(), 0);

    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    // Exactly one conditional create, no immutable put, CAS or delete.
    assert_eq!(fixture.objects.conditional_write_calls(), 1);
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);
    assert_eq!(pointer_object(&fixture, 0), initial_pointer(2, 0));
    let progress = fixture.provisioning_record();
    assert!(progress.bit(0).unwrap());
    assert!(!progress.bit(1).unwrap());
    for (key, value) in [
        (
            grant_key(logical_shard(2, 0)),
            crate::catalog::codec::GrantAllocation::initial(logical_shard(2, 0))
                .encode()
                .unwrap(),
        ),
        (
            recovery_key(logical_shard(2, 0)),
            crate::catalog::codec::RecoveryControl::initial(logical_shard(2, 0))
                .encode()
                .unwrap(),
        ),
    ] {
        assert_eq!(fixture.value(&key).unwrap(), value);
    }

    // Confirmed replay is read-only and never creates again.
    let revision = fixture.revision();
    let writes = fixture.objects.conditional_write_calls();
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.objects.conditional_write_calls(), writes);

    // An exact pre-existing pointer is accepted without a create.
    fixture.seed_pointer(1);
    assert_eq!(
        fixture.initialize(operation, 1).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(fixture.objects.conditional_write_calls(), writes);
    assert_eq!(pointer_object(&fixture, 1), initial_pointer(2, 1));

    // Finish sees the complete set, then initialization is strictly read-only.
    assert_eq!(
        fixture.finish(operation, op(0x91)).await.unwrap(),
        FinishOutcome::Provisioned
    );
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(fixture.objects.conditional_write_calls(), writes);
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);
}

#[tokio::test]
async fn initialize_rejects_foreign_noninitial_malformed_and_oversized_pointers() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("noninitial", non_initial_pointer(2, 0)),
        (
            "foreign shard",
            PublicationPointer::initial(logical_shard(2, 1))
                .encode()
                .unwrap(),
        ),
        ("malformed", vec![0u8; 12]),
        ("oversized", vec![0u8; 513]),
    ];
    for (label, bytes) in cases {
        let mut fixture = Fixture::with_objects(2, qualified_store()).await;
        let operation = provisioning_op(0x92);
        fixture.begin(operation).await.unwrap();
        let key = pointer_key_of(&fixture, 0);
        fixture.objects.insert_raw(&key, &bytes);
        let revision = fixture.revision();
        assert_eq!(
            fixture.initialize(operation, 0).await.unwrap_err(),
            ControlError::InvalidAuthority,
            "{label}"
        );
        assert_eq!(fixture.revision(), revision, "{label}");
        assert_eq!(fixture.objects.conditional_write_calls(), 0, "{label}");
        assert_eq!(fixture.objects.object(&key).unwrap(), bytes, "{label}");
        assert!(!fixture.provisioning_record().bit(0).unwrap());
        assert!(fixture.absence(&grant_key(logical_shard(2, 0))));
    }
}

#[tokio::test]
async fn initialize_rejects_an_unqualified_store_before_provider_mutation() {
    let mut fixture = Fixture::new(2).await;
    let operation = provisioning_op(0x93);
    fixture.begin(operation).await.unwrap();
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::Unavailable
    );
    assert_eq!(fixture.objects.versioned_read_calls(), 0);
    assert_eq!(fixture.objects.conditional_write_calls(), 0);
    assert_eq!(fixture.objects.put_calls(), 0);
    assert_eq!(fixture.objects.delete_calls(), 0);
}

#[tokio::test]
async fn initialize_maps_read_and_create_faults_without_progress() {
    use quervant_objectstore::FaultKind;
    let mut fixture = Fixture::with_objects(1, qualified_store()).await;
    let operation = provisioning_op(0x94);
    fixture.begin(operation).await.unwrap();

    // Read transport failures are typed and never create.
    for (fault, expected) in [
        (FaultKind::ReadInterrupt, ControlError::Unavailable),
        (FaultKind::Timeout, ControlError::Deadline),
        (FaultKind::UnsupportedConditional, ControlError::Unavailable),
    ] {
        fixture.objects.set_conditional_read_fault(fault);
        assert_eq!(
            fixture.initialize(operation, 0).await.unwrap_err(),
            expected
        );
        assert_eq!(fixture.objects.conditional_write_calls(), 0);
        assert!(
            fixture
                .objects
                .object(&pointer_key_of(&fixture, 0))
                .is_none()
        );
        fixture.reacquire().await;
    }

    // A corrupted read image is an invalid authority, not a create invitation.
    let key = pointer_key_of(&fixture, 0);
    fixture.objects.insert_raw(&key, &initial_pointer(1, 0));
    fixture
        .objects
        .set_conditional_read_fault(FaultKind::CorruptRead);
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::InvalidAuthority
    );
    assert_eq!(fixture.objects.conditional_write_calls(), 0);
    assert_eq!(
        pointer_object(&fixture, 0),
        initial_pointer(1, 0),
        "the existing image is never overwritten"
    );
    fixture.delete_pointer(0).await;

    // A definitively rejected create performs no progress.
    for fault in [FaultKind::BeforeWrite, FaultKind::MidWrite] {
        fixture.objects.set_conditional_write_fault(fault);
        assert_eq!(
            fixture.initialize(operation, 0).await.unwrap_err(),
            ControlError::Unavailable
        );
        assert!(
            fixture
                .objects
                .object(&pointer_key_of(&fixture, 0))
                .is_none()
        );
        assert!(!fixture.provisioning_record().bit(0).unwrap());
        fixture.reacquire().await;
    }

    // Unknown outcome plus an absent fresh read stays ambiguous and never
    // reports success or retries the create in this invocation.
    fixture
        .objects
        .set_conditional_write_fault(FaultKind::Timeout);
    let creates = fixture.objects.conditional_write_calls();
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::AmbiguousWrite
    );
    assert_eq!(fixture.objects.conditional_write_calls(), creates + 1);
    assert!(
        fixture
            .objects
            .object(&pointer_key_of(&fixture, 0))
            .is_none()
    );
    assert!(!fixture.provisioning_record().bit(0).unwrap());
    fixture.reacquire().await;

    // Unknown outcome after an actual create reconciles from a fresh exact read
    // and then commits exactly one guarded progress transaction.
    fixture
        .objects
        .set_conditional_write_fault(FaultKind::AfterCommitBeforeAck);
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    assert!(fixture.provisioning_record().bit(0).unwrap());
    assert_eq!(pointer_object(&fixture, 0), initial_pointer(1, 0));
}

#[tokio::test]
async fn initialize_reconciles_conflict_ok_and_unknown_outcomes_from_fresh_reads() {
    let operation = provisioning_op(0x95);
    let key = crate::publication::pointer_key(logical_shard(1, 0)).unwrap();

    // Conflict with an exact pointer that another initializer won: accept the
    // existing canonical image and commit progress without a second create.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let store = ScriptedStore::new(qualified_store());
        store.inner.insert_raw(&key, &initial_pointer(1, 0));
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::Conflict);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap(),
            ConfirmOutcome::Confirmed
        );
        assert_eq!(store.counts().1, 1);
        assert_eq!(store.inner.object(&key), Some(initial_pointer(1, 0)));
        assert!(fixture.provisioning_record().bit(0).unwrap());
    }

    // Conflict with no surviving pointer is a definitive conflict, never a
    // second create.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let store = ScriptedStore::new(qualified_store());
        store.script_read(ReadScript::Absent);
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::Conflict);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap_err(),
            ControlError::Conflict
        );
        assert_eq!(store.counts().1, 1);
        assert!(store.inner.object(&key).is_none());
        assert!(!fixture.provisioning_record().bit(0).unwrap());
    }

    // Conflict with a present noninitial pointer fails closed and preserves it.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let existing = non_initial_pointer(1, 0);
        let store = ScriptedStore::new(qualified_store());
        store.inner.insert_raw(&key, &existing);
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::Conflict);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap_err(),
            ControlError::InvalidAuthority
        );
        assert_eq!(store.counts().1, 1);
        assert_eq!(store.inner.object(&key), Some(existing));
    }

    // A create that reports success without producing an object is ambiguous.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let store = ScriptedStore::new(qualified_store());
        store.script_read(ReadScript::Absent);
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::OkWithoutWriting);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap_err(),
            ControlError::AmbiguousWrite
        );
        assert_eq!(store.counts().1, 1);
        assert!(store.inner.object(&key).is_none());
        assert!(!fixture.provisioning_record().bit(0).unwrap());
    }

    // An unknown create without a resulting object is ambiguous too.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let store = ScriptedStore::new(qualified_store());
        store.script_read(ReadScript::Absent);
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::OutcomeUnknownWithoutWriting);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap_err(),
            ControlError::AmbiguousWrite
        );
        assert_eq!(store.counts().1, 1);
        assert!(store.inner.object(&key).is_none());
        assert!(!fixture.provisioning_record().bit(0).unwrap());
    }

    // A successful create whose fresh read sees another writer's exact initial
    // pointer is accepted without a second write.
    {
        let mut fixture = Fixture::new(1).await;
        fixture.begin(operation).await.unwrap();
        let store = ScriptedStore::new(qualified_store());
        store.inner.insert_raw(&key, &initial_pointer(1, 0));
        store.script_read(ReadScript::Absent);
        store.script_create(CreateScript::OkWithoutWriting);
        assert_eq!(
            fixture
                .coord
                .initialize_provisioning_shard(id1(), operation, 0, &store)
                .await
                .unwrap(),
            ConfirmOutcome::Confirmed
        );
        assert_eq!(store.counts().1, 1);
        assert!(fixture.provisioning_record().bit(0).unwrap());
    }
}

#[tokio::test]
async fn initialize_never_recreates_confirmed_or_provisioned_authority() {
    let mut fixture = Fixture::with_objects(1, qualified_store()).await;
    let operation = provisioning_op(0x96);
    fixture.begin(operation).await.unwrap();
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    let creates = fixture.objects.conditional_write_calls();

    // A confirmed bit with a missing pointer fails closed and never recreates.
    let revision = fixture.revision();
    fixture.delete_pointer(0).await;
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.revision(), revision);
    assert_eq!(fixture.objects.conditional_write_calls(), creates);
    assert!(
        fixture
            .objects
            .object(&pointer_key_of(&fixture, 0))
            .is_none()
    );

    // A confirmed bit with a missing explicit domain is corruption, not an
    // invitation to repair it.
    fixture.seed_pointer(0);
    let shard = logical_shard(1, 0);
    let at = fixture.revision() + 1;
    fixture
        .model
        .lock()
        .unwrap()
        .delete_at(at, &grant_key(shard));
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::CorruptMetadata
    );
    assert_eq!(fixture.objects.conditional_write_calls(), creates);
    // A non-semantic failure abandons the local proof; re-acquire explicitly
    // before the next operation.
    fixture.reacquire().await;

    // Finish cannot provision while the pointer/domain set is incomplete.
    let finish_operation = op(0x97);
    let restore_at = fixture.revision() + 1;
    fixture.model.lock().unwrap().put_at(
        restore_at,
        grant_key(shard),
        crate::catalog::codec::GrantAllocation::initial(shard)
            .encode()
            .unwrap(),
        0,
    );
    // A missing pointer blocks Finish even with the complete bitmap/domains.
    fixture.delete_pointer(0).await;
    assert_eq!(
        fixture
            .finish(operation, finish_operation)
            .await
            .unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(
        fixture.index_record().lifecycle,
        IndexLifecycle::Provisioning
    );
    fixture.seed_pointer(0);
    assert_eq!(
        fixture.finish(operation, finish_operation).await.unwrap(),
        FinishOutcome::Provisioned
    );
    // After `Provisioned`, a missing pointer blocks any false success and no
    // ObjectStore mutation occurs.
    fixture.delete_pointer(0).await;
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::MissingAuthority
    );
    assert_eq!(fixture.objects.conditional_write_calls(), creates);
}

#[tokio::test]
async fn initialize_requires_current_leadership_and_the_bound_operation() {
    let mut fixture = Fixture::with_objects(1, qualified_store()).await;
    let operation = provisioning_op(0x98);

    // No local proof: no create.
    let mut fresh =
        CoordinatorDriver::new(fixture.connector.clone(), CoordinatorId::new(3).unwrap());
    assert_eq!(
        fresh
            .initialize_provisioning_shard(id1(), operation, 0, &fixture.objects)
            .await
            .unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(fixture.objects.conditional_write_calls(), 0);

    fixture.begin(operation).await.unwrap();
    // A different operation is rejected before any provider read/create.
    assert_eq!(
        fixture
            .initialize(provisioning_op(0x99), 0)
            .await
            .unwrap_err(),
        ControlError::OperationConflict
    );
    assert_eq!(fixture.objects.versioned_read_calls(), 0);
    assert_eq!(fixture.objects.conditional_write_calls(), 0);

    // An expired lease fences the operation with no create.
    let leases: Vec<i64> = fixture
        .model
        .lock()
        .unwrap()
        .leases
        .keys()
        .copied()
        .collect();
    for id in leases {
        fixture.model.lock().unwrap().expire(id);
    }
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap_err(),
        ControlError::NotLeader
    );
    assert_eq!(fixture.objects.conditional_write_calls(), 0);

    // A fresh explicit invocation re-observes and initializes.
    fixture.reacquire().await;
    assert_eq!(
        fixture.initialize(operation, 0).await.unwrap(),
        ConfirmOutcome::Confirmed
    );
    assert_eq!(fixture.objects.conditional_write_calls(), 1);
}
