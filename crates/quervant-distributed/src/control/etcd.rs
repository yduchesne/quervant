//! Production etcd adapter for the D03 control plane (plan §4.1–4.3).
//!
//! One owned client per operation, exactly bounded by the caller's absolute
//! deadline. No ambient endpoint discovery, no token refresh, no same-operation
//! retry. Lease grant/renewal require verified native/member/revision headers.

use std::future::Future;
use std::pin::Pin;

use etcd_client::{
    Compare, CompareOp, KvClient, LeaseClient, LeaseKeepAliveStream, LeaseKeeper, PutOptions, Txn,
    TxnOp,
};
use tonic::Code;

use crate::catalog::etcd::{
    EtcdCatalogConfig, build_get_options, connect_etcd_client, map_error, map_get_response,
    txn_reply_from,
};
use crate::catalog::kv::{Kv, KvFailure, RangeReply, RangeSpec, TxnReply, TxnSpec};

use super::backend::{
    Connector, ControlBackend, ControlCompare, ControlTxn, ControlWrite, DesiredTxn, EnrollmentTxn,
    GrantTxn, LeaseReply, ProvisioningTxn, RecoveryTxn, checked_kv_header, validate_lease_reply,
};
use super::types::{ControlError, ControlResult};

/// Max decoded gRPC message size for control reads/transactions.
const MAX_DECODING_BYTES: usize = 4 * 1024 * 1024;
/// Max encoded gRPC message size for a bounded control transaction.
const MAX_ENCODING_BYTES: usize = 512 * 1024;

/// The fixed number of exact control reads observed by the test-only probe.
#[cfg(test)]
pub(crate) const CONTROL_READ_CATEGORIES: usize = 8;

/// One exact production control-read boundary.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ControlReadCategory {
    ControlState = 0,
    EnrollmentCount = 1,
    EnrollmentPrincipal = 2,
    EnrollmentLeaf = 3,
    EnrollmentNode = 4,
    EnrollmentDenial = 5,
    Recovery = 6,
    CatalogSchema = 7,
}

#[cfg(test)]
impl ControlReadCategory {
    pub(crate) const ALL: [Self; CONTROL_READ_CATEGORIES] = [
        Self::ControlState,
        Self::EnrollmentCount,
        Self::EnrollmentPrincipal,
        Self::EnrollmentLeaf,
        Self::EnrollmentNode,
        Self::EnrollmentDenial,
        Self::Recovery,
        Self::CatalogSchema,
    ];

    const fn index(self) -> usize {
        self as usize
    }
}

#[cfg(test)]
struct ControlReadProbeState {
    active: bool,
    enabled: [bool; CONTROL_READ_CATEGORIES],
    keys: [Option<Vec<u8>>; CONTROL_READ_CATEGORIES],
    completions: [u64; CONTROL_READ_CATEGORIES],
    faulted: [u64; CONTROL_READ_CATEGORIES],
    revisions: [i64; CONTROL_READ_CATEGORIES],
    fault: Option<ControlReadCategory>,
}

/// A fixed-size, test-only record of completed exact control reads.
///
/// It is attached to one test connector and activated only around
/// `NodeDriver::reader_observation`, so an ordinary membership tick is excluded
/// and no production build contains the probe path.
#[cfg(test)]
pub(crate) struct ControlReadProbe {
    state: std::sync::Mutex<ControlReadProbeState>,
}

#[cfg(test)]
impl ControlReadProbe {
    pub(crate) fn new(keys: [Option<Vec<u8>>; CONTROL_READ_CATEGORIES]) -> Self {
        Self {
            state: std::sync::Mutex::new(ControlReadProbeState {
                active: false,
                enabled: [true; CONTROL_READ_CATEGORIES],
                keys,
                completions: [0; CONTROL_READ_CATEGORIES],
                faulted: [0; CONTROL_READ_CATEGORIES],
                revisions: [0; CONTROL_READ_CATEGORIES],
                fault: None,
            }),
        }
    }

    /// Activate the probe for one scoped observation and return its off-switch.
    pub(crate) fn activate(self: &std::sync::Arc<Self>) -> ControlReadProbeGuard {
        let mut state = self.state.lock().expect("control read probe lock");
        state.active = true;
        state.enabled = [true; CONTROL_READ_CATEGORIES];
        drop(state);
        ControlReadProbeGuard {
            probe: std::sync::Arc::clone(self),
        }
    }

    /// Include or exclude one exact boundary within the scoped observation.
    ///
    /// The catalog snapshot loads the managed index schema internally; the
    /// reader's own pinned-schema boundary is enabled only immediately before
    /// its explicit read, so the two boundaries are never conflated.
    pub(crate) fn set_enabled(&self, category: ControlReadCategory, enabled: bool) {
        let mut state = self.state.lock().expect("control read probe lock");
        state.enabled[category.index()] = enabled;
    }

    /// Clear every completed and faulted count and revision.
    pub(crate) fn reset(&self) {
        let mut state = self.state.lock().expect("control read probe lock");
        state.completions = [0; CONTROL_READ_CATEGORIES];
        state.faulted = [0; CONTROL_READ_CATEGORIES];
        state.revisions = [0; CONTROL_READ_CATEGORIES];
        state.fault = None;
    }

    /// Arm one one-shot `Unavailable` at the selected exact key.
    pub(crate) fn arm_fault(&self, category: ControlReadCategory) {
        self.state.lock().expect("control read probe lock").fault = Some(category);
    }

    pub(crate) fn clear_fault(&self) {
        self.state.lock().expect("control read probe lock").fault = None;
    }

    pub(crate) fn completed(&self, category: ControlReadCategory) -> u64 {
        self.state
            .lock()
            .expect("control read probe lock")
            .completions[category.index()]
    }

    pub(crate) fn faulted(&self, category: ControlReadCategory) -> u64 {
        self.state.lock().expect("control read probe lock").faulted[category.index()]
    }

    pub(crate) fn revision(&self, category: ControlReadCategory) -> i64 {
        self.state
            .lock()
            .expect("control read probe lock")
            .revisions[category.index()]
    }

    fn category(&self, key: &[u8]) -> Option<ControlReadCategory> {
        let state = self.state.lock().expect("control read probe lock");
        ControlReadCategory::ALL
            .into_iter()
            .find(|category| state.keys[category.index()].as_deref() == Some(key))
    }

    /// Validate an exact request and inject one selected fault before dispatch.
    fn before_range(&self, spec: &RangeSpec) -> Option<KvFailure> {
        if spec.end.is_some() {
            return None;
        }
        let category = self.category(&spec.start)?;
        let mut state = self.state.lock().expect("control read probe lock");
        if !state.active || !state.enabled[category.index()] || state.fault != Some(category) {
            return None;
        }
        state.fault = None;
        state.faulted[category.index()] += 1;
        Some(KvFailure::Unavailable)
    }

    /// Record one successful exact read after the provider reply was validated.
    fn completed_range(&self, spec: &RangeSpec, reply: &RangeReply) {
        if spec.end.is_some() {
            return;
        }
        let Some(category) = self.category(&spec.start) else {
            return;
        };
        let mut state = self.state.lock().expect("control read probe lock");
        if !state.active || !state.enabled[category.index()] {
            return;
        }
        state.completions[category.index()] += 1;
        state.revisions[category.index()] = spec.revision.unwrap_or(reply.revision);
    }
}

/// Turns the probe off when one scoped observation ends.
#[cfg(test)]
pub(crate) struct ControlReadProbeGuard {
    probe: std::sync::Arc<ControlReadProbe>,
}

#[cfg(test)]
impl Drop for ControlReadProbeGuard {
    fn drop(&mut self) {
        self.probe
            .state
            .lock()
            .expect("control read probe lock")
            .active = false;
    }
}

/// 1..=3 explicit, unique, same-cluster endpoint configurations.
#[derive(Clone)]
pub struct ControlEndpoints {
    configs: Vec<EtcdCatalogConfig>,
}

impl ControlEndpoints {
    /// Validate the endpoint set: `1..=3`, unique endpoints, equal logical and
    /// physical cluster identities.
    pub fn new(configs: Vec<EtcdCatalogConfig>) -> ControlResult<Self> {
        if configs.is_empty() || configs.len() > 3 {
            return Err(ControlError::InvalidInput);
        }
        let first = &configs[0];
        for config in &configs[1..] {
            if config.cluster_id() != first.cluster_id()
                || config.expected_native_etcd_id() != first.expected_native_etcd_id()
            {
                return Err(ControlError::WrongCluster);
            }
        }
        for (index, config) in configs.iter().enumerate() {
            for other in &configs[index + 1..] {
                if config.endpoint_key() == other.endpoint_key() {
                    return Err(ControlError::InvalidInput);
                }
            }
        }
        Ok(Self { configs })
    }

    /// The configured endpoints.
    #[must_use]
    pub(crate) fn configs(&self) -> &[EtcdCatalogConfig] {
        &self.configs
    }

    /// The number of configured endpoints.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.configs.len()
    }

    /// The shared logical cluster identity.
    #[must_use]
    pub(crate) fn cluster_id(&self) -> crate::catalog::ClusterId {
        self.configs[0].cluster_id()
    }

    /// The shared expected native etcd id.
    #[must_use]
    pub(crate) fn native_id(&self) -> u64 {
        self.configs[0].expected_native_etcd_id()
    }
}

impl std::fmt::Debug for ControlEndpoints {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControlEndpoints")
            .field("endpoints", &self.configs.len())
            .field("cluster_id", &self.cluster_id())
            .field("native_id", &self.native_id())
            .finish()
    }
}

/// The production backend: bounded KV/lease clients for one connected member.
pub(crate) struct EtcdControlBackend {
    kv: KvClient,
    lease: LeaseClient,
    expected_native: u64,
    #[cfg(test)]
    probe: Option<std::sync::Arc<ControlReadProbe>>,
}

impl EtcdControlBackend {
    fn build(client: etcd_client::Client, expected_native: u64) -> Self {
        Self::build_parts(client, expected_native)
    }

    #[cfg(test)]
    fn build_with_probe(
        client: etcd_client::Client,
        expected_native: u64,
        probe: std::sync::Arc<ControlReadProbe>,
    ) -> Self {
        let mut backend = Self::build_parts(client, expected_native);
        backend.probe = Some(probe);
        backend
    }

    fn build_parts(client: etcd_client::Client, expected_native: u64) -> Self {
        Self {
            kv: client
                .kv_client()
                .max_decoding_message_size(MAX_DECODING_BYTES)
                .max_encoding_message_size(MAX_ENCODING_BYTES),
            lease: client.lease_client(),
            expected_native,
            #[cfg(test)]
            probe: None,
        }
    }

    fn validate_txn_reply(response: &etcd_client::TxnResponse) -> Result<TxnReply, KvFailure> {
        let (native, revision) = checked_kv_header(header_tuple3(response.header()))?;
        txn_reply_from(Some((native, revision)), response.succeeded())
    }
}

fn header_tuple3(header: Option<&etcd_client::ResponseHeader>) -> Option<(u64, u64, i64)> {
    header.map(|header| (header.cluster_id(), header.member_id(), header.revision()))
}

pub(crate) fn checked_lease_header(
    fields: Option<(u64, u64, i64)>,
    expected_native: u64,
) -> ControlResult<(u64, u64, i64)> {
    let (native, member, revision) = fields.ok_or(ControlError::LeaseUncertain)?;
    if native == 0 || member == 0 || revision <= 0 {
        return Err(ControlError::LeaseUncertain);
    }
    if native != expected_native {
        return Err(ControlError::WrongCluster);
    }
    Ok((native, member, revision))
}

fn map_lease_error(error: &etcd_client::Error) -> ControlError {
    use etcd_client::Error as E;
    match error {
        E::GRpcStatus(status) => match status.code() {
            Code::PermissionDenied | Code::Unauthenticated => ControlError::PermissionDenied,
            _ => ControlError::LeaseUncertain,
        },
        _ => ControlError::LeaseUncertain,
    }
}

fn build_control_txn(compares: &[ControlCompare], writes: &[ControlWrite]) -> Txn {
    let compares: Vec<Compare> = compares
        .iter()
        .map(|compare| match compare {
            ControlCompare::VersionEq(key, value) => {
                Compare::version(key.clone(), CompareOp::Equal, *value)
            }
            ControlCompare::ModRevisionEq(key, value) => {
                Compare::mod_revision(key.clone(), CompareOp::Equal, *value)
            }
            ControlCompare::ValueEq(key, value) => {
                Compare::value(key.clone(), CompareOp::Equal, value.clone())
            }
            ControlCompare::LeaseEq(key, value) => {
                Compare::lease(key.clone(), CompareOp::Equal, *value)
            }
            ControlCompare::PrefixVersionZero(prefix) => {
                Compare::version(prefix.clone(), CompareOp::Equal, 0).with_prefix()
            }
        })
        .collect();
    let writes: Vec<TxnOp> = writes
        .iter()
        .map(|write| match write {
            ControlWrite::Put { key, value, lease } => {
                let options = lease.map(|id| PutOptions::new().with_lease(id));
                TxnOp::put(key.clone(), value.clone(), options)
            }
            ControlWrite::DeleteExact(key) => TxnOp::delete(key.clone(), None),
        })
        .collect();
    Txn::new()
        .when(compares)
        .and_then(writes)
        .or_else(Vec::new())
}

impl Kv for EtcdControlBackend {
    fn range<'a>(
        &'a mut self,
        spec: RangeSpec,
    ) -> Pin<Box<dyn Future<Output = Result<RangeReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate()?;
            #[cfg(test)]
            if let Some(probe) = self.probe.as_ref()
                && let Some(failure) = probe.before_range(&spec)
            {
                return Err(failure);
            }
            let options = build_get_options(&spec);
            let response = self
                .kv
                .get(spec.start.clone(), Some(options))
                .await
                .map_err(|error| map_error(&error))?;
            checked_kv_header(header_tuple3(response.header()))?;
            let reply = map_get_response(&response, &spec)?;
            #[cfg(test)]
            if let Some(probe) = self.probe.as_ref() {
                probe.completed_range(&spec, &reply);
            }
            Ok(reply)
        })
    }

    fn txn<'a>(
        &'a mut self,
        _spec: TxnSpec,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        // D02 write transactions are prohibited through the control adapter.
        Box::pin(async { Err(KvFailure::InvalidResponse) })
    }
}

impl ControlBackend for EtcdControlBackend {
    fn control_txn<'a>(
        &'a mut self,
        spec: ControlTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let txn = build_control_txn(&spec.compares, &spec.writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn provisioning_txn<'a>(
        &'a mut self,
        spec: ProvisioningTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let (compares, writes) = spec.parts();
            let txn = build_control_txn(compares, writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn grant_txn<'a>(
        &'a mut self,
        spec: GrantTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let (compares, writes) = spec.parts();
            let txn = build_control_txn(compares, writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn recovery_txn<'a>(
        &'a mut self,
        spec: RecoveryTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let (compares, writes) = spec.parts();
            let txn = build_control_txn(compares, writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: DesiredTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let txn = build_control_txn(&spec.compares, &spec.writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let txn = build_control_txn(&spec.compares, &spec.writes);
            let response = self.kv.txn(txn).await.map_err(|error| map_error(&error))?;
            Self::validate_txn_reply(&response)
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>> {
        Box::pin(async move {
            let response = self
                .lease
                .grant(ttl, None)
                .await
                .map_err(|error| map_lease_error(&error))?;
            if !response.error().is_empty() {
                return Err(ControlError::LeaseUncertain);
            }
            let (native, member, revision) =
                checked_lease_header(header_tuple3(response.header()), self.expected_native)?;
            let id = response.id();
            let granted_ttl = response.ttl();
            validate_lease_reply(
                LeaseReply {
                    native,
                    member,
                    revision,
                    id,
                    ttl: granted_ttl,
                },
                self.expected_native,
                None,
            )
        })
    }

    fn renew_lease<'a>(
        &'a mut self,
        id: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>> {
        Box::pin(async move {
            if id <= 0 {
                return Err(ControlError::LeaseLost);
            }
            let (mut keeper, mut stream): (LeaseKeeper, LeaseKeepAliveStream) = self
                .lease
                .keep_alive(id)
                .await
                .map_err(|error| map_lease_error(&error))?;
            // The first stream response is consumed upstream and does not expose
            // its header; require an explicit second verified response.
            if keeper.id() != id {
                return Err(ControlError::LeaseUncertain);
            }
            keeper
                .keep_alive()
                .await
                .map_err(|error| map_lease_error(&error))?;
            let response = stream
                .message()
                .await
                .map_err(|error| map_lease_error(&error))?
                .ok_or(ControlError::LeaseUncertain)?;
            drop(keeper);
            drop(stream);
            if response.id() != id {
                return Err(ControlError::LeaseUncertain);
            }
            let (native, member, revision) =
                checked_lease_header(header_tuple3(response.header()), self.expected_native)?;
            validate_lease_reply(
                LeaseReply {
                    native,
                    member,
                    revision,
                    id,
                    ttl: response.ttl(),
                },
                self.expected_native,
                Some(id),
            )
        })
    }
}

/// The production endpoint connector.
pub(crate) struct EtcdFactory {
    endpoints: ControlEndpoints,
    #[cfg(test)]
    probe: Option<std::sync::Arc<ControlReadProbe>>,
}

impl EtcdFactory {
    pub(crate) fn new(endpoints: ControlEndpoints) -> Self {
        Self {
            endpoints,
            #[cfg(test)]
            probe: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_read_probe(&mut self, probe: std::sync::Arc<ControlReadProbe>) {
        self.probe = Some(probe);
    }
}

impl Connector for EtcdFactory {
    type Backend = EtcdControlBackend;

    fn endpoint_count(&self) -> usize {
        self.endpoints.len()
    }

    fn cluster_id(&self) -> crate::catalog::ClusterId {
        self.endpoints.cluster_id()
    }

    fn native(&self) -> u64 {
        self.endpoints.native_id()
    }

    fn connect<'a>(
        &'a self,
        index: usize,
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = ControlResult<Self::Backend>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(test)]
            crate::host::test_support::record_control_connect_attempt();
            let config = self
                .endpoints
                .configs()
                .get(index)
                .ok_or(ControlError::Unavailable)?;
            let client = connect_etcd_client(config, deadline)
                .await
                .map_err(super::types::map_catalog)?;
            #[cfg(test)]
            if let Some(probe) = self.probe.as_ref() {
                return Ok(EtcdControlBackend::build_with_probe(
                    client,
                    config.expected_native_etcd_id(),
                    std::sync::Arc::clone(probe),
                ));
            }
            Ok(EtcdControlBackend::build(
                client,
                config.expected_native_etcd_id(),
            ))
        })
    }

    #[cfg(test)]
    fn read_probe(&self) -> Option<std::sync::Arc<ControlReadProbe>> {
        self.probe.clone()
    }
}

#[cfg(test)]
mod probe_tests {
    use std::sync::Arc;

    use super::*;

    fn probe_keys() -> [Option<Vec<u8>>; CONTROL_READ_CATEGORIES] {
        std::array::from_fn(|index| Some(format!("probe-key-{index}").into_bytes()))
    }

    fn reply(revision: i64) -> RangeReply {
        RangeReply {
            native_cluster_id: 1,
            revision,
            pairs: Vec::new(),
            more: false,
        }
    }

    #[test]
    fn control_read_probe_counts_completions_faults_and_scope() {
        let probe = Arc::new(ControlReadProbe::new(probe_keys()));
        let state = RangeSpec::exact(b"probe-key-0".to_vec(), Some(11));
        let recovery = RangeSpec::exact(b"probe-key-6".to_vec(), Some(11));
        let guard = probe.activate();

        assert_eq!(probe.before_range(&state), None);
        probe.completed_range(&state, &reply(12));
        assert_eq!(probe.completed(ControlReadCategory::ControlState), 1);
        assert_eq!(probe.revision(ControlReadCategory::ControlState), 11);

        // A disabled boundary is neither counted nor faulted.
        probe.set_enabled(ControlReadCategory::Recovery, false);
        probe.completed_range(&recovery, &reply(12));
        assert_eq!(probe.completed(ControlReadCategory::Recovery), 0);
        probe.arm_fault(ControlReadCategory::Recovery);
        assert_eq!(probe.before_range(&recovery), None);
        assert_eq!(probe.faulted(ControlReadCategory::Recovery), 0);

        // Enabling the exact boundary exposes one one-shot typed fault.
        probe.set_enabled(ControlReadCategory::Recovery, true);
        assert_eq!(probe.before_range(&recovery), Some(KvFailure::Unavailable));
        assert_eq!(probe.faulted(ControlReadCategory::Recovery), 1);
        assert_eq!(probe.before_range(&recovery), None);

        // Only exact reads are observed; a prefix read is not one boundary.
        let prefix = RangeSpec::prefix(b"probe-key-0", Some(11), 4);
        assert_eq!(probe.before_range(&prefix), None);
        probe.completed_range(&prefix, &reply(12));
        assert_eq!(probe.completed(ControlReadCategory::ControlState), 1);

        // Dropping the scope deactivates the probe.
        drop(guard);
        probe.arm_fault(ControlReadCategory::ControlState);
        assert_eq!(probe.before_range(&state), None);
        assert_eq!(probe.faulted(ControlReadCategory::ControlState), 0);

        // Reset clears completed counts, revisions and faults.
        probe.reset();
        let guard = probe.activate();
        probe.completed_range(&state, &reply(12));
        assert_eq!(probe.completed(ControlReadCategory::ControlState), 1);
        probe.reset();
        assert_eq!(probe.completed(ControlReadCategory::ControlState), 0);
        assert_eq!(probe.revision(ControlReadCategory::ControlState), 0);
        drop(guard);
    }
}
