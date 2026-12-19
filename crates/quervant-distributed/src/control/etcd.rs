//! Production etcd adapter for the D03 control plane (plan §4.1–4.3).
//!
//! One persistent factory retains at most one authenticated client generation
//! per configured endpoint; each operation borrows that generation under its
//! absolute caller deadline. A backend transport future that was polled and
//! then abandoned before completion invalidates only its exact generation, so
//! the next operation reconnects instead of reusing a stalled channel. No
//! ambient endpoint discovery, no token refresh, no same-operation retry.
//! Lease grant/renewal require verified native/member/revision headers.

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
    ActivationTxn, Connector, ControlBackend, ControlCompare, ControlTxn, ControlWrite, DesiredTxn,
    EnrollmentTxn, GrantTxn, LeaseReply, ProvisioningTxn, RecoveryTxn, checked_kv_header,
    validate_lease_reply,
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

struct CachedClient<C> {
    generation: u64,
    client: C,
}

struct CacheSlotState<C> {
    current: Option<CachedClient<C>>,
    next_generation: u64,
}

struct CacheSlot<C> {
    state: std::sync::Mutex<CacheSlotState<C>>,
    initialize: tokio::sync::Mutex<()>,
}

/// One weak, generation-matched invalidation handle carried by a backend.
///
/// A stale in-flight backend may fail after a replacement client has been
/// installed; its invalidation attempts only the exact generation it used.
struct ChannelHandle<C> {
    cache: std::sync::Weak<ChannelCache<C>>,
    index: usize,
    generation: u64,
}

impl<C> ChannelHandle<C> {
    fn invalidate(&self) {
        let Some(cache) = self.cache.upgrade() else {
            return;
        };
        cache.invalidate_generation(self.index, self.generation);
    }
}

/// Armed only while one backend transport future is being polled.
///
/// Dropping this guard while its transport await is still pending invalidates
/// exactly the cached generation that backend borrowed. A future that was
/// never polled or that already completed leaves the healthy generation
/// installed.
struct PendingRpcGuard<'a, C> {
    channel: Option<&'a ChannelHandle<C>>,
    armed: bool,
}

impl<'a, C> PendingRpcGuard<'a, C> {
    fn new(channel: Option<&'a ChannelHandle<C>>) -> Self {
        Self {
            channel,
            armed: false,
        }
    }
}

impl<C> Drop for PendingRpcGuard<'_, C> {
    fn drop(&mut self) {
        if self.armed
            && let Some(channel) = self.channel
        {
            channel.invalidate();
        }
    }
}

/// Await one cached-channel transport stage, invalidating the exact generation
/// only if the polled future is abandoned before completion.
async fn await_cached_transport<C, F>(channel: Option<&ChannelHandle<C>>, future: F) -> F::Output
where
    F: Future,
{
    let mut future = std::pin::pin!(future);
    let mut guard = PendingRpcGuard::new(channel);
    std::future::poll_fn(|cx| {
        guard.armed = true;
        let poll = future.as_mut().poll(cx);
        if poll.is_ready() {
            guard.armed = false;
        }
        poll
    })
    .await
}

/// Bounded per-endpoint authenticated clients owned by one factory.
///
/// At most one client is installed per configured endpoint. Only a cold miss
/// serializes on that slot's initialization lock; a warm hit clones the
/// installed client without locking and every snapshot, transaction or lease
/// RPC runs after the slot lock is released.
struct ChannelCache<C> {
    slots: Vec<CacheSlot<C>>,
}

impl<C> ChannelCache<C> {
    fn invalidate_generation(&self, index: usize, generation: u64) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        let mut state = slot.state.lock().expect("channel cache lock");
        if state
            .current
            .as_ref()
            .is_some_and(|cached| cached.generation == generation)
        {
            state.current = None;
        }
    }

    #[cfg(test)]
    fn evict(&self, index: usize) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        slot.state.lock().expect("channel cache lock").current = None;
    }
}

impl<C: Clone> ChannelCache<C> {
    fn new(endpoint_count: usize) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            slots: (0..endpoint_count)
                .map(|_| CacheSlot {
                    state: std::sync::Mutex::new(CacheSlotState {
                        current: None,
                        next_generation: 0,
                    }),
                    initialize: tokio::sync::Mutex::new(()),
                })
                .collect(),
        })
    }

    fn cached(&self, index: usize) -> Option<(C, u64)> {
        let slot = self.slots.get(index)?;
        let state = slot.state.lock().expect("channel cache lock");
        state
            .current
            .as_ref()
            .map(|cached| (cached.client.clone(), cached.generation))
    }

    /// Return the installed client for one endpoint or perform the single
    /// bounded authenticated connect that installs it.
    async fn acquire<D, Fut>(
        self: &std::sync::Arc<Self>,
        index: usize,
        deadline: tokio::time::Instant,
        dial: D,
    ) -> ControlResult<(C, ChannelHandle<C>)>
    where
        D: FnOnce() -> Fut,
        Fut: Future<Output = ControlResult<C>>,
    {
        let slot = self.slots.get(index).ok_or(ControlError::Unavailable)?;
        crate::control::backend::check_deadline(deadline)?;
        if let Some((client, generation)) = self.cached(index) {
            return Ok((
                client,
                ChannelHandle {
                    cache: std::sync::Arc::downgrade(self),
                    index,
                    generation,
                },
            ));
        }
        let initialization =
            crate::control::backend::await_before(deadline, slot.initialize.lock()).await?;
        if let Some((client, generation)) = self.cached(index) {
            drop(initialization);
            return Ok((
                client,
                ChannelHandle {
                    cache: std::sync::Arc::downgrade(self),
                    index,
                    generation,
                },
            ));
        }
        crate::control::backend::check_deadline(deadline)?;
        let client = crate::control::backend::await_before(deadline, dial()).await??;
        // Publish only after the complete authenticated connect succeeded and
        // the absolute deadline is still in the future.
        crate::control::backend::check_deadline(deadline)?;
        let generation = {
            let mut state = slot.state.lock().expect("channel cache lock");
            let generation = state
                .next_generation
                .checked_add(1)
                .ok_or(ControlError::LimitExceeded)?;
            state.next_generation = generation;
            state.current = Some(CachedClient {
                generation,
                client: client.clone(),
            });
            generation
        };
        drop(initialization);
        Ok((
            client,
            ChannelHandle {
                cache: std::sync::Arc::downgrade(self),
                index,
                generation,
            },
        ))
    }
}

/// The production backend: bounded KV/lease clients for one connected member.
pub(crate) struct EtcdControlBackend {
    kv: KvClient,
    lease: LeaseClient,
    expected_native: u64,
    channel: Option<ChannelHandle<etcd_client::Client>>,
    #[cfg(test)]
    probe: Option<std::sync::Arc<ControlReadProbe>>,
}

impl EtcdControlBackend {
    fn build(
        client: etcd_client::Client,
        expected_native: u64,
        channel: ChannelHandle<etcd_client::Client>,
    ) -> Self {
        Self::build_parts(client, expected_native, Some(channel))
    }

    #[cfg(test)]
    fn build_with_probe(
        client: etcd_client::Client,
        expected_native: u64,
        channel: ChannelHandle<etcd_client::Client>,
        probe: std::sync::Arc<ControlReadProbe>,
    ) -> Self {
        let mut backend = Self::build_parts(client, expected_native, Some(channel));
        backend.probe = Some(probe);
        backend
    }

    fn build_parts(
        client: etcd_client::Client,
        expected_native: u64,
        channel: Option<ChannelHandle<etcd_client::Client>>,
    ) -> Self {
        Self {
            kv: client
                .kv_client()
                .max_decoding_message_size(MAX_DECODING_BYTES)
                .max_encoding_message_size(MAX_ENCODING_BYTES),
            lease: client.lease_client(),
            expected_native,
            channel,
            #[cfg(test)]
            probe: None,
        }
    }

    fn invalidate_channel(&self) {
        if let Some(channel) = self.channel.as_ref() {
            channel.invalidate();
        }
    }

    fn map_kv_rpc_error(&self, error: &etcd_client::Error) -> KvFailure {
        let failure = map_error(error);
        if kv_failure_invalidates(failure) {
            self.invalidate_channel();
        }
        failure
    }

    fn map_lease_rpc_error(&self, error: &etcd_client::Error) -> ControlError {
        let mapped = map_lease_error(error);
        // Every mapped non-auth lease transport/status failure is
        // `LeaseUncertain`; both mapped variants invalidate this generation.
        self.invalidate_channel();
        mapped
    }

    async fn send_txn(&mut self, txn: Txn) -> Result<TxnReply, KvFailure> {
        let response = match await_cached_transport(self.channel.as_ref(), self.kv.txn(txn)).await {
            Ok(response) => response,
            Err(error) => {
                return Err(self.map_kv_rpc_error(&error));
            }
        };
        Self::validate_txn_reply(&response)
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

fn kv_failure_invalidates(failure: KvFailure) -> bool {
    matches!(
        failure,
        KvFailure::Unavailable | KvFailure::Deadline | KvFailure::PermissionDenied
    )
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
            ControlCompare::PrefixModRevisionBefore { prefix, end, bound } => {
                Compare::mod_revision(prefix.clone(), CompareOp::Less, *bound)
                    .with_range(end.clone())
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
            let response = match await_cached_transport(
                self.channel.as_ref(),
                self.kv.get(spec.start.clone(), Some(options)),
            )
            .await
            {
                Ok(response) => response,
                Err(error) => return Err(self.map_kv_rpc_error(&error)),
            };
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
            self.send_txn(txn).await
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
            self.send_txn(txn).await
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
            self.send_txn(txn).await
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
            self.send_txn(txn).await
        })
    }

    fn desired_txn<'a>(
        &'a mut self,
        spec: DesiredTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let txn = build_control_txn(&spec.compares, &spec.writes);
            self.send_txn(txn).await
        })
    }

    fn activation_txn<'a>(
        &'a mut self,
        spec: ActivationTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let (compares, writes) = spec.parts();
            let txn = build_control_txn(compares, writes);
            self.send_txn(txn).await
        })
    }

    fn enrollment_txn<'a>(
        &'a mut self,
        spec: EnrollmentTxn,
    ) -> Pin<Box<dyn Future<Output = Result<TxnReply, KvFailure>> + Send + 'a>> {
        Box::pin(async move {
            spec.validate().map_err(|_| KvFailure::InvalidResponse)?;
            let txn = build_control_txn(&spec.compares, &spec.writes);
            self.send_txn(txn).await
        })
    }

    fn grant_lease<'a>(
        &'a mut self,
        ttl: i64,
    ) -> Pin<Box<dyn Future<Output = ControlResult<LeaseReply>> + Send + 'a>> {
        Box::pin(async move {
            let response =
                match await_cached_transport(self.channel.as_ref(), self.lease.grant(ttl, None))
                    .await
                {
                    Ok(response) => response,
                    Err(error) => return Err(self.map_lease_rpc_error(&error)),
                };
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
            let (mut keeper, mut stream): (LeaseKeeper, LeaseKeepAliveStream) =
                match await_cached_transport(self.channel.as_ref(), self.lease.keep_alive(id)).await
                {
                    Ok(stream) => stream,
                    Err(error) => return Err(self.map_lease_rpc_error(&error)),
                };
            // The first stream response is consumed upstream and does not expose
            // its header; require an explicit second verified response.
            if keeper.id() != id {
                return Err(ControlError::LeaseUncertain);
            }
            if let Err(error) =
                await_cached_transport(self.channel.as_ref(), keeper.keep_alive()).await
            {
                return Err(self.map_lease_rpc_error(&error));
            }
            let response =
                match await_cached_transport(self.channel.as_ref(), stream.message()).await {
                    Ok(Some(response)) => response,
                    Ok(None) => return Err(ControlError::LeaseUncertain),
                    Err(error) => return Err(self.map_lease_rpc_error(&error)),
                };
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
    cache: std::sync::Arc<ChannelCache<etcd_client::Client>>,
    #[cfg(test)]
    probe: Option<std::sync::Arc<ControlReadProbe>>,
}

impl EtcdFactory {
    pub(crate) fn new(endpoints: ControlEndpoints) -> Self {
        let cache = ChannelCache::new(endpoints.len());
        Self {
            endpoints,
            cache,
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
            #[cfg(test)]
            if crate::host::test_support::r05_extra_dial_due() {
                // Deliberate one-shot negative control: force the selected
                // slot to miss and perform one extra genuine authenticated
                // endpoint connect before the normal reconnect attempt.
                self.cache.evict(index);
                let _ = connect_etcd_client(config, deadline).await;
            }
            let (client, channel) = self
                .cache
                .acquire(index, deadline, || async {
                    connect_etcd_client(config, deadline)
                        .await
                        .map_err(super::types::map_catalog)
                })
                .await?;
            #[cfg(test)]
            if let Some(probe) = self.probe.as_ref() {
                return Ok(EtcdControlBackend::build_with_probe(
                    client,
                    config.expected_native_etcd_id(),
                    channel,
                    std::sync::Arc::clone(probe),
                ));
            }
            Ok(EtcdControlBackend::build(
                client,
                config.expected_native_etcd_id(),
                channel,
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

#[cfg(test)]
mod cache_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct TestClient(u64);

    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(3)
    }

    fn dial_counter(
        counters: Arc<AtomicU64>,
    ) -> impl FnMut() -> std::future::Ready<ControlResult<TestClient>> {
        move || {
            let id = counters.fetch_add(1, Ordering::SeqCst) + 1;
            std::future::ready(Ok(TestClient(id)))
        }
    }

    const CACHE_OBSERVATION_BOUND: Duration = Duration::from_secs(5);

    fn cache_slot_diagnostic(
        cache: &ChannelCache<TestClient>,
        index: usize,
        dials: &AtomicU64,
        stage: &str,
    ) -> String {
        let slot = match cache.cached(index) {
            Some((client, generation)) => {
                format!("cached_client={client:?} cached_generation={generation}")
            }
            None => "cached_client=none cached_generation=none".to_owned(),
        };
        format!(
            "stage={stage} slot_index={index} {slot} dials={}",
            dials.load(Ordering::SeqCst),
        )
    }

    async fn try_bounded_cache_wait<F: std::future::Future>(
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
        future: F,
    ) -> Result<F::Output, String> {
        let mut deadline = crate::local::test_wait::Deadline::new(limit);
        let future = future;
        tokio::pin!(future);
        tokio::select! {
            output = &mut future => Ok(output),
            () = deadline.expired() => Err(format!(
                "bounded cache wait timed out after {limit:?}: stage={stage} {}",
                diagnostic()
            )),
        }
    }

    async fn bounded_cache_wait<F: std::future::Future>(
        limit: Duration,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
        future: F,
    ) -> F::Output {
        try_bounded_cache_wait(limit, stage, diagnostic, future)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    async fn abort_and_reap_cache_task<T: Send + 'static>(
        handle: &mut tokio::task::JoinHandle<T>,
        stage: &str,
        diagnostic: impl FnOnce() -> String,
    ) {
        handle.abort();
        let mut deadline = crate::local::test_wait::Deadline::new(CACHE_OBSERVATION_BOUND);
        tokio::select! {
            outcome = &mut *handle => match outcome {
                Err(error) if error.is_cancelled() => {}
                Err(error) => panic!(
                    "{stage}: checked abort join failed: {error:?} ({})",
                    diagnostic()
                ),
                Ok(_) => panic!(
                    "{stage}: expected an aborted task but it completed ({})",
                    diagnostic()
                ),
            },
            () = deadline.expired() => panic!(
                "{stage}: aborted task did not terminate within {CACHE_OBSERVATION_BOUND:?} ({})",
                diagnostic()
            ),
        }
    }

    #[tokio::test]
    async fn cache_cold_miss_warm_reuse_matching_eviction_and_stale_non_eviction() {
        let cache = ChannelCache::<TestClient>::new(2);
        let dials = Arc::new(AtomicU64::new(0));
        let mut dial = dial_counter(Arc::clone(&dials));

        let (cold, first_handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("cold miss");
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        assert_eq!(cold, TestClient(1));

        let (warm, second_handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("warm reuse");
        assert_eq!(dials.load(Ordering::SeqCst), 1, "warm acquire adds no dial");
        assert_eq!(warm, cold);
        assert_eq!(first_handle.generation, second_handle.generation);

        // A second configured endpoint has an independent slot.
        let (other, other_handle) = cache
            .acquire(1, deadline(), &mut dial)
            .await
            .expect("second endpoint cold miss");
        assert_eq!(dials.load(Ordering::SeqCst), 2);
        assert_eq!(other, TestClient(2));

        // Matching-generation transport/auth invalidation removes only that
        // endpoint's installed client and the next operation dials again.
        first_handle.invalidate();
        assert!(cache.cached(0).is_none());
        assert_eq!(
            cache.cached(1).map(|(client, _)| client),
            Some(TestClient(2))
        );
        let (replacement, replacement_handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("dial after matching invalidation");
        assert_eq!(dials.load(Ordering::SeqCst), 3);
        assert_eq!(replacement, TestClient(3));
        assert!(replacement_handle.generation > first_handle.generation);

        // A stale in-flight backend failing after the replacement installed
        // must not evict the newer generation.
        first_handle.invalidate();
        second_handle.invalidate();
        assert_eq!(
            cache.cached(0).map(|(client, _)| client),
            Some(replacement.clone()),
            "stale generation invalidation cannot evict a newer client"
        );
        let (still_warm, _) = cache
            .acquire(0, deadline(), dial)
            .await
            .expect("warm after stale invalidation");
        assert_eq!(still_warm, replacement);
        assert_eq!(dials.load(Ordering::SeqCst), 3);

        // Invalidation of the second endpoint did not disturb slot zero.
        other_handle.invalidate();
        assert!(cache.cached(1).is_none());
        assert_eq!(cache.cached(0).map(|(client, _)| client), Some(replacement));
    }

    #[tokio::test]
    async fn cache_serializes_only_one_cold_miss_per_slot() {
        use std::future::Future;
        use std::task::{Context, Poll};

        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(0));
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let arrived_tx = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
        let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));

        let first_cache = Arc::clone(&cache);
        let first_dials = Arc::clone(&dials);
        let first_arrived = Arc::clone(&arrived_tx);
        let first_release = Arc::clone(&release_rx);
        let mut first = tokio::spawn(async move {
            first_cache
                .acquire(0, deadline(), || async move {
                    let id = first_dials.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(tx) = first_arrived.lock().unwrap().take() {
                        tx.send(()).expect("first dial arrival");
                    }
                    let receiver = first_release
                        .lock()
                        .await
                        .take()
                        .expect("first dial release receiver");
                    receiver.await.map_err(|_| ControlError::Unavailable)?;
                    Ok(TestClient(id))
                })
                .await
        });
        match try_bounded_cache_wait(
            CACHE_OBSERVATION_BOUND,
            "cold-miss arrival",
            || cache_slot_diagnostic(&cache, 0, &dials, "cold-miss arrival"),
            arrived_rx,
        )
        .await
        {
            Ok(arrived) => {
                arrived.expect("first dial started");
            }
            Err(error) => {
                abort_and_reap_cache_task(&mut first, "cold-miss owner", || {
                    cache_slot_diagnostic(&cache, 0, &dials, "cold-miss owner reap")
                })
                .await;
                panic!("{error}");
            }
        }
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        assert!(
            cache.cached(0).is_none(),
            "first dial has not installed yet"
        );

        let second_cache = Arc::clone(&cache);
        let second_dials = Arc::clone(&dials);
        let mut second = Box::pin(second_cache.acquire(0, deadline(), || async move {
            let id = second_dials.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(TestClient(id))
        }));
        let waker = std::task::Waker::noop();
        let mut context = Context::from_waker(waker);
        assert!(
            matches!(second.as_mut().poll(&mut context), Poll::Pending),
            "waiter must be directly Pending at the empty slot initialization lock"
        );
        assert_eq!(
            dials.load(Ordering::SeqCst),
            1,
            "waiter must not begin a second dial while the slot initializes"
        );
        assert!(
            matches!(second.as_mut().poll(&mut context), Poll::Pending),
            "waiter remains Pending while the first dial owns initialization"
        );
        assert_eq!(dials.load(Ordering::SeqCst), 1);

        release_tx.send(()).expect("release first dial");
        let (first_client, first_handle) = match try_bounded_cache_wait(
            CACHE_OBSERVATION_BOUND,
            "cold-miss first completion",
            || cache_slot_diagnostic(&cache, 0, &dials, "cold-miss first completion"),
            &mut first,
        )
        .await
        {
            Ok(joined) => joined.unwrap().expect("first acquire"),
            Err(error) => {
                abort_and_reap_cache_task(&mut first, "cold-miss first owner", || {
                    cache_slot_diagnostic(&cache, 0, &dials, "cold-miss first owner reap")
                })
                .await;
                drop(second);
                panic!("{error}");
            }
        };
        let (second_client, second_handle) = match try_bounded_cache_wait(
            CACHE_OBSERVATION_BOUND,
            "cold-miss second completion",
            || cache_slot_diagnostic(&cache, 0, &dials, "cold-miss second completion"),
            second.as_mut(),
        )
        .await
        {
            Ok(acquired) => acquired.expect("second acquire"),
            Err(error) => {
                drop(second);
                panic!("{error}");
            }
        };
        assert_eq!(dials.load(Ordering::SeqCst), 1, "exactly one cold dial");
        assert_eq!(first_client, second_client);
        assert_eq!(first_handle.generation, second_handle.generation);
    }

    #[tokio::test]
    async fn cache_error_and_deadline_are_not_published_or_cached() {
        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(0));

        // Authentication failure returns the typed error and installs nothing.
        let auth = cache
            .acquire(0, deadline(), || async {
                Err(ControlError::PermissionDenied)
            })
            .await;
        assert_eq!(auth.err(), Some(ControlError::PermissionDenied));
        assert!(cache.cached(0).is_none());
        let (after_auth, _) = cache
            .acquire(0, deadline(), || async {
                dials.fetch_add(1, Ordering::SeqCst);
                Ok(TestClient(7))
            })
            .await
            .expect("dial after auth failure");
        assert_eq!(after_auth, TestClient(7));
        assert_eq!(dials.load(Ordering::SeqCst), 1);

        // A client that completes after the absolute deadline is neither
        // returned nor installed.
        let cache = ChannelCache::<TestClient>::new(1);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
        let late = cache
            .acquire(0, deadline, || async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(TestClient(9))
            })
            .await;
        assert_eq!(late.err(), Some(ControlError::Deadline));
        assert!(
            cache.cached(0).is_none(),
            "expired connect must not publish a cached client"
        );
        let fresh = cache
            .acquire(
                0,
                tokio::time::Instant::now() + Duration::from_secs(1),
                || async { Ok(TestClient(10)) },
            )
            .await
            .expect("fresh connect after deadline");
        assert_eq!(fresh.0, TestClient(10));
    }

    #[tokio::test(start_paused = true)]
    async fn cache_waiter_deadline_and_cancellation_release_the_miss_lock() {
        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(0));
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let arrived_tx = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));

        let first_cache = Arc::clone(&cache);
        let first_dials = Arc::clone(&dials);
        let mut first = tokio::spawn(async move {
            first_cache
                .acquire(
                    0,
                    tokio::time::Instant::now() + Duration::from_secs(10),
                    || async move {
                        let id = first_dials.fetch_add(1, Ordering::SeqCst) + 1;
                        if let Some(tx) = arrived_tx.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        std::future::pending::<()>().await;
                        Ok(TestClient(id))
                    },
                )
                .await
        });
        match try_bounded_cache_wait(
            CACHE_OBSERVATION_BOUND,
            "paused cold-miss arrival",
            || cache_slot_diagnostic(&cache, 0, &dials, "paused cold-miss arrival"),
            arrived_rx,
        )
        .await
        {
            Ok(arrived) => arrived.expect("dial started"),
            Err(error) => {
                abort_and_reap_cache_task(&mut first, "paused cold-miss owner", || {
                    cache_slot_diagnostic(&cache, 0, &dials, "paused cold-miss owner reap")
                })
                .await;
                panic!("{error}");
            }
        }
        let waiter_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        let waiter = cache.acquire(0, waiter_deadline, || async { Ok(TestClient(99)) });
        let waiter_result = bounded_cache_wait(
            CACHE_OBSERVATION_BOUND,
            "paused waiter deadline completion",
            || cache_slot_diagnostic(&cache, 0, &dials, "paused waiter deadline completion"),
            waiter,
        )
        .await;
        assert_eq!(
            waiter_result.err(),
            Some(ControlError::Deadline),
            "a waiter behind a hung miss is bounded by its own absolute deadline"
        );
        assert!(tokio::time::Instant::now() >= waiter_deadline);
        assert_eq!(dials.load(Ordering::SeqCst), 1);

        abort_and_reap_cache_task(&mut first, "paused cold-miss owner abort", || {
            cache_slot_diagnostic(&cache, 0, &dials, "paused cold-miss owner abort reap")
        })
        .await;
        // Dropping the cancelled owner released the slot initialization lock;
        // a subsequent fresh operation can dial exactly once.
        let (client, _) = cache
            .acquire(
                0,
                tokio::time::Instant::now() + Duration::from_secs(1),
                || async {
                    dials.fetch_add(1, Ordering::SeqCst);
                    Ok(TestClient(11))
                },
            )
            .await
            .expect("dial after cancellation");
        assert_eq!(client, TestClient(11));
        assert_eq!(dials.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn cache_withheld_arrival_and_completion_fail_bounded_with_slot_state() {
        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(0));
        let (_withheld_arrival, arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let mut owner = tokio::spawn(std::future::pending::<()>());
        let error = try_bounded_cache_wait(
            Duration::from_millis(50),
            "withheld cold-miss arrival",
            || cache_slot_diagnostic(&cache, 0, &dials, "withheld cold-miss arrival"),
            arrived_rx,
        )
        .await
        .expect_err("withheld arrival must time out with slot state");
        abort_and_reap_cache_task(&mut owner, "withheld arrival owner", || {
            cache_slot_diagnostic(&cache, 0, &dials, "withheld arrival owner reap")
        })
        .await;
        assert!(
            error.contains("stage=withheld cold-miss arrival")
                && error.contains("cached_client=none cached_generation=none")
                && error.contains("dials=0"),
            "{error}"
        );

        let (installed, handle) = cache
            .acquire(0, deadline(), || async {
                dials.fetch_add(1, Ordering::SeqCst);
                Ok(TestClient(2))
            })
            .await
            .expect("installed cached client");
        assert_eq!(installed, TestClient(2));
        assert_eq!(handle.generation, 1);
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        let mut pending_owner = tokio::spawn(std::future::pending::<()>());
        let error = try_bounded_cache_wait(
            Duration::from_millis(50),
            "withheld post-release completion",
            || cache_slot_diagnostic(&cache, 0, &dials, "withheld post-release completion"),
            &mut pending_owner,
        )
        .await
        .expect_err("withheld completion must time out with cached generation");
        abort_and_reap_cache_task(&mut pending_owner, "withheld completion owner", || {
            cache_slot_diagnostic(&cache, 0, &dials, "withheld completion owner reap")
        })
        .await;
        assert!(
            error.contains("stage=withheld post-release completion")
                && error.contains("cached_client=TestClient(2)")
                && error.contains("cached_generation=1")
                && error.contains("dials=1"),
            "{error}"
        );
        let (reused, reused_handle) = cache
            .acquire(0, deadline(), || async { Ok(TestClient(99)) })
            .await
            .expect("healthy cached client remains usable");
        assert_eq!(reused, TestClient(2));
        assert_eq!(reused_handle.generation, 1);
        assert_eq!(dials.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pending_cached_transport_timeout_invalidates_only_its_generation() {
        let cache = ChannelCache::<TestClient>::new(2);
        let dials = Arc::new(AtomicU64::new(0));
        let mut dial = dial_counter(Arc::clone(&dials));
        let (_, handle0) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("endpoint zero cold miss");
        let (_, _handle1) = cache
            .acquire(1, deadline(), &mut dial)
            .await
            .expect("endpoint one cold miss");
        assert_eq!(dials.load(Ordering::SeqCst), 2);

        let timed_out = tokio::time::timeout(
            Duration::from_millis(20),
            await_cached_transport(Some(&handle0), std::future::pending::<()>()),
        )
        .await;
        assert!(timed_out.is_err());
        assert!(
            cache.cached(0).is_none(),
            "timed-out pending transport evicts its exact generation"
        );
        assert_eq!(
            cache.cached(1).map(|(client, _)| client),
            Some(TestClient(2)),
            "unrelated endpoint remains cached"
        );

        let (replacement, replacement_handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("redial after timeout");
        assert_eq!(dials.load(Ordering::SeqCst), 3);
        assert_eq!(replacement, TestClient(3));

        // A delayed guard from the stale generation must not evict the
        // replacement installed while that old future was pending.
        let mut delayed = Box::pin(await_cached_transport(
            Some(&handle0),
            std::future::pending::<()>(),
        ));
        let _ = tokio::time::timeout(Duration::from_millis(10), delayed.as_mut()).await;
        drop(delayed);
        assert_eq!(
            cache.cached(0).map(|(client, _)| client),
            Some(replacement.clone()),
            "stale generation guard cannot evict a newer healthy client"
        );
        assert_eq!(
            cache.cached(1).map(|(client, _)| client),
            Some(TestClient(2))
        );
        replacement_handle.invalidate();
        assert!(cache.cached(0).is_none());
        assert!(
            cache.cached(1).is_some(),
            "matching invalidation still isolates the other endpoint"
        );
    }

    #[tokio::test]
    async fn explicit_task_cancellation_of_pending_transport_invalidates_generation() {
        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(0));
        let mut dial = dial_counter(Arc::clone(&dials));
        let (_, handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("cold miss");
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            await_cached_transport(Some(&handle), async move {
                let _ = started_tx.send(());
                std::future::pending::<()>().await
            })
            .await
        });
        started_rx.await.expect("transport future polled");
        task.abort();
        let _ = task.await;
        assert!(
            cache.cached(0).is_none(),
            "aborted pending transport evicts its exact generation"
        );
        let (fresh, _) = cache
            .acquire(0, deadline(), || async { Ok(TestClient(7)) })
            .await
            .expect("fresh dial after task cancellation");
        assert_eq!(fresh, TestClient(7));
        assert_eq!(dials.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn completed_or_unpolled_transport_keeps_healthy_generation() {
        let cache = ChannelCache::<TestClient>::new(1);
        let dials = Arc::new(AtomicU64::new(100));
        let mut dial = dial_counter(Arc::clone(&dials));
        let (client, handle) = cache
            .acquire(0, deadline(), &mut dial)
            .await
            .expect("cold miss");
        assert_eq!(client, TestClient(101));

        // Constructing a transport await and dropping it before its first poll
        // is a pre-dispatch rejection, never a channel eviction.
        let unpolled = await_cached_transport(Some(&handle), std::future::pending::<()>());
        drop(unpolled);
        assert!(
            cache.cached(0).is_some(),
            "pre-dispatch drop must not invalidate the healthy generation"
        );

        // The transport completes and disarms its guard; a later outer caller
        // deadline still reports Deadline without evicting the healthy channel.
        let at = tokio::time::Instant::now() + Duration::from_millis(50);
        let result = crate::control::backend::await_before(at, async {
            let value = await_cached_transport(Some(&handle), async {
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok::<_, ControlError>(9u8)
            })
            .await?;
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok::<_, ControlError>(value)
        })
        .await;
        assert_eq!(result, Err(ControlError::Deadline));
        assert!(
            cache.cached(0).is_some(),
            "completed transport must not be evicted by a later deadline check"
        );
    }

    #[test]
    fn mapped_transport_and_authentication_failures_invalidate_cached_generation() {
        use etcd_client::Error as EtcdError;
        use tonic::{Code, Status};

        for code in [
            Code::Unauthenticated,
            Code::PermissionDenied,
            Code::Unavailable,
            Code::DeadlineExceeded,
        ] {
            let failure = map_error(&EtcdError::GRpcStatus(Status::new(code, "x")));
            assert!(
                kv_failure_invalidates(failure),
                "mapped {code:?} must invalidate the matching cached generation"
            );
            assert!(matches!(
                map_lease_error(&EtcdError::GRpcStatus(Status::new(code, "x"))),
                ControlError::PermissionDenied | ControlError::LeaseUncertain
            ));
        }
        let invalid = map_error(&EtcdError::InvalidArgs("x".into()));
        assert_eq!(invalid, KvFailure::InvalidResponse);
        assert!(
            !kv_failure_invalidates(invalid),
            "local argument validation failure is not a channel failure"
        );
    }
}
