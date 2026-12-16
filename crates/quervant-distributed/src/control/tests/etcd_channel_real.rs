//! Real etcd boundary for cached control-channel cancellation recovery.
//!
//! These cases are `#[ignore]`d by default and selected only through the
//! owned real-service runners. They use the production authenticated
//! `EtcdFactory`/`Store` over the owned three-member etcd fixture and an
//! opaque loopback TLS relay for one-shot downstream holds. The raw fixture
//! client is the independent authoritative oracle: it observes exact control
//! records, versions, revisions and lease TTL independently of the production
//! channel cache.

#![allow(dead_code)]
#![allow(clippy::duplicate_mod)]

#[path = "../../../tests/control/fixture.rs"]
mod cluster_fixture;
#[path = "../../../tests/control/proxy.rs"]
mod control_proxy;
#[path = "../../../tests/control/pki.rs"]
mod pki;

use std::sync::Arc;
use std::time::Duration;

use cluster_fixture::ClusterFixture;
use control_proxy::Proxy;

use crate::catalog::kv::{RangeReply, RangeSpec};
use crate::catalog::{EtcdCatalog, IndexName, OperationId};
use crate::control::backend::{
    ControlCompare, ControlTxn, ControlWrite, LEASE_TTL_SECONDS, LeaseReply,
};
use crate::control::store::Store;
use crate::control::{Connector, ControlError, ControlResult, EtcdFactory, bootstrap_control};
use crate::host::test_support::{self, HostTestHooks};

const TERM_KEY: &[u8] = b"/quervant/v1/control/term";
const TXN_KEY: &[u8] = b"/quervant/v1/control/nodes/0000000000000002/epoch";
const TXN_VALUE: &[u8] = b"stalled-txn-control";
const LIVE_KEY: &[u8] = b"/quervant/v1/control/nodes/0000000000000003/live";
const LIVE_VALUE: &[u8] = b"stalled-renew-live-control";

type RealStore = Store<<EtcdFactory as Connector>::Backend>;

struct ActiveHooks;

impl Drop for ActiveHooks {
    fn drop(&mut self) {
        test_support::clear();
    }
}

fn deadline(seconds: u64) -> tokio::time::Instant {
    tokio::time::Instant::now()
        .checked_add(Duration::from_secs(seconds))
        .expect("bounded deadline")
}

async fn connect_store(
    factory: &EtcdFactory,
    fixture: &ClusterFixture,
    at: tokio::time::Instant,
) -> ControlResult<RealStore> {
    let backend = factory.connect(0, at).await?;
    Ok(Store::new(
        backend,
        cluster_fixture::cluster_id(),
        fixture.native(),
    ))
}

async fn read_key(
    factory: &EtcdFactory,
    fixture: &ClusterFixture,
    key: &[u8],
    at: tokio::time::Instant,
) -> ControlResult<RangeReply> {
    let mut store = connect_store(factory, fixture, at).await?;
    store.range(at, RangeSpec::exact(key.to_vec(), None)).await
}

async fn wait_hold_engaged(proxy: &Proxy) {
    proxy
        .wait_hold_engaged(deadline(3))
        .await
        .expect("one-shot downstream hold engaged");
}

async fn wait_forwarded_downstream(proxy: &Proxy, before: u64) {
    let at = deadline(3);
    while proxy.server_bytes_forwarded() == before {
        assert!(
            tokio::time::Instant::now() < at,
            "released hold never forwarded downstream bytes"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/distributed/run-publication.sh"]
async fn etcd_channel_real_stalled_transport_invalidates_cached_generation() {
    let mut fixture = ClusterFixture::start().await;
    let _ = EtcdCatalog::bootstrap_new(fixture.config(&fixture.pki.catalog_bootstrap))
        .await
        .expect("D02 bootstrap");
    let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer))
        .await
        .expect("D02 open");
    let _ = catalog
        .create(
            OperationId::from_bytes([1; 16]).unwrap(),
            IndexName::new("alpha").unwrap(),
            &super::simple_schema(),
            2,
        )
        .await
        .expect("create catalog index");
    bootstrap_control(fixture.endpoints(&fixture.pki.bootstrap))
        .await
        .expect("control bootstrap");

    let root_term = fixture.root().exact(TERM_KEY).await.expect("term record");
    assert_eq!(root_term.key, TERM_KEY);
    assert!(!root_term.value.is_empty());

    let proxy = Proxy::start(fixture.client_port_at(0))
        .await
        .expect("opaque TLS relay");
    let factory =
        EtcdFactory::new(fixture.endpoint_for_proxy(&fixture.pki.bootstrap, proxy.port()));

    let hooks = Arc::new(HostTestHooks::new(None, None));
    test_support::install(Arc::clone(&hooks));
    let _hooks_guard = ActiveHooks;

    // Cold authenticated read installs one generation and matches the raw
    // authoritative record; the next read reuses that generation with no dial.
    let cold_deadline = deadline(5);
    let mut cold_store = connect_store(&factory, &fixture, cold_deadline)
        .await
        .expect("cold connect");
    let cold = cold_store
        .range(cold_deadline, RangeSpec::exact(TERM_KEY.to_vec(), None))
        .await
        .expect("cold read");
    assert_eq!(cold.pairs.len(), 1);
    assert_eq!(cold.pairs[0].key, TERM_KEY);
    assert_eq!(cold.pairs[0].value, root_term.value);
    assert_eq!(hooks.control_physical_dials(), 1);
    drop(cold_store);

    let warm_deadline = deadline(5);
    let mut warm_store = connect_store(&factory, &fixture, warm_deadline)
        .await
        .expect("warm connect");
    let warm = warm_store
        .range(warm_deadline, RangeSpec::exact(TERM_KEY.to_vec(), None))
        .await
        .expect("warm read");
    assert_eq!(warm.pairs[0].value, root_term.value);
    assert_eq!(
        hooks.control_physical_dials(),
        1,
        "warm completed read must add zero physical dials"
    );
    drop(warm_store);

    // Structural validation rejects before dispatch: the installed healthy
    // generation stays cached and adds no dial.
    let invalid_deadline = deadline(5);
    let mut invalid_store = connect_store(&factory, &fixture, invalid_deadline)
        .await
        .expect("warm connect for invalid input");
    let invalid = RangeSpec {
        start: Vec::new(),
        end: None,
        revision: None,
        limit: 1,
    };
    assert_eq!(
        invalid_store.range(invalid_deadline, invalid).await,
        Err(ControlError::Unavailable)
    );
    assert_eq!(
        hooks.control_physical_dials(),
        1,
        "pre-dispatch invalid input must not dial or evict"
    );
    drop(invalid_store);

    // Armed downstream hold: a warm read dispatches, its bytes reach etcd,
    // its response is held, and the outer caller deadline drops the pending
    // backend transport future. The original Deadline is preserved.
    proxy.hold().await.expect("arm stalled read hold");
    let client_before = proxy.client_bytes_forwarded();
    let server_before = proxy.server_bytes_forwarded();
    let stalled_deadline = deadline(1);
    let mut stalled_store = connect_store(&factory, &fixture, stalled_deadline)
        .await
        .expect("warm connect for stalled read");
    let mut stalled_read =
        Box::pin(stalled_store.range(stalled_deadline, RangeSpec::exact(TERM_KEY.to_vec(), None)));
    tokio::select! {
        biased;
        result = &mut stalled_read => {
            panic!("stalled read completed before the downstream hold engaged: {result:?}")
        }
        held = wait_hold_engaged(&proxy) => held,
    }
    assert!(
        proxy.client_bytes_forwarded() > client_before,
        "post-arm client request bytes were not forwarded upstream"
    );
    assert_eq!(
        proxy.server_bytes_forwarded(),
        server_before,
        "downstream response bytes were not withheld"
    );
    assert_eq!(stalled_read.await, Err(ControlError::Deadline));
    proxy
        .release_hold()
        .await
        .expect("release stalled read hold");
    wait_forwarded_downstream(&proxy, server_before).await;
    drop(stalled_store);

    // The canceled generation must be evicted: the next read performs exactly
    // one authenticated physical redial and returns unchanged authoritative
    // bytes. On the pre-fix candidate this late oracle observes zero dials.
    let next_dials_before = hooks.control_physical_dials();
    let next = read_key(&factory, &fixture, TERM_KEY, deadline(5))
        .await
        .expect("fresh read after canceled cached RPC");
    assert_eq!(
        hooks.control_physical_dials(),
        next_dials_before + 1,
        "canceled cached RPC must invalidate its generation and redial exactly once"
    );
    assert_eq!(next.pairs[0].value, root_term.value);
    let post_reconnect_dials = hooks.control_physical_dials();
    let next_warm = read_key(&factory, &fixture, TERM_KEY, deadline(5))
        .await
        .expect("warm read after redial");
    assert_eq!(
        hooks.control_physical_dials(),
        post_reconnect_dials,
        "replacement generation stays warm"
    );
    assert_eq!(next_warm.pairs[0].value, root_term.value);

    // Submitted transaction timeout: the proxy proves the request was
    // forwarded and the acknowledgment withheld, so the caller keeps the
    // existing AmbiguousWrite classification. Raw etcd observes exactly one
    // applied mutation; reconciliation is read-only and never replays.
    assert!(fixture.root().exact(TXN_KEY).await.is_none());
    let before_txn_snapshot = fixture.root().snapshot(b"/quervant/v1/control/").await;
    let txn = ControlTxn {
        compares: vec![ControlCompare::VersionEq(TXN_KEY.to_vec(), 0)],
        writes: vec![ControlWrite::Put {
            key: TXN_KEY.to_vec(),
            value: TXN_VALUE.to_vec(),
            lease: None,
        }],
    };
    proxy.hold().await.expect("arm stalled transaction hold");
    let txn_client_before = proxy.client_bytes_forwarded();
    let txn_server_before = proxy.server_bytes_forwarded();
    let txn_deadline = deadline(1);
    let mut txn_store = connect_store(&factory, &fixture, txn_deadline)
        .await
        .expect("warm connect for stalled transaction");
    let mut submit = Box::pin(txn_store.submit(txn_deadline, txn, before_txn_snapshot.revision));
    tokio::select! {
        biased;
        result = &mut submit => {
            panic!("stalled transaction completed before the downstream hold engaged: {result:?}")
        }
        held = wait_hold_engaged(&proxy) => held,
    }
    assert!(proxy.client_bytes_forwarded() > txn_client_before);
    assert_eq!(proxy.server_bytes_forwarded(), txn_server_before);
    assert_eq!(submit.await, Err(ControlError::AmbiguousWrite));
    proxy
        .release_hold()
        .await
        .expect("release stalled transaction hold");
    wait_forwarded_downstream(&proxy, txn_server_before).await;
    drop(txn_store);

    let after_txn_snapshot = fixture.root().snapshot(b"/quervant/v1/control/").await;
    assert_eq!(
        after_txn_snapshot.revision,
        before_txn_snapshot.revision + 1,
        "submitted transaction must apply exactly one upstream mutation"
    );
    let raw_txn = fixture
        .root()
        .exact(TXN_KEY)
        .await
        .expect("applied transaction record");
    assert_eq!(raw_txn.value, TXN_VALUE);
    assert_eq!(raw_txn.version, 1);
    assert_eq!(raw_txn.lease, 0);
    assert_eq!(raw_txn.mod_revision, after_txn_snapshot.revision);

    let txn_reconcile_dials = hooks.control_physical_dials();
    let reconciled = read_key(&factory, &fixture, TXN_KEY, deadline(5))
        .await
        .expect("read-only transaction reconciliation");
    assert_eq!(
        hooks.control_physical_dials(),
        txn_reconcile_dials + 1,
        "canceled transaction generation must redial exactly once"
    );
    assert_eq!(reconciled.pairs.len(), 1);
    assert_eq!(reconciled.pairs[0].value, raw_txn.value);
    assert_eq!(reconciled.pairs[0].mod_revision, raw_txn.mod_revision);
    let after_reconcile_snapshot = fixture.root().snapshot(b"/quervant/v1/control/").await;
    assert_eq!(
        after_reconcile_snapshot.revision, after_txn_snapshot.revision,
        "read-only reconciliation must not replay or mutate the transaction"
    );
    assert_eq!(
        fixture
            .root()
            .exact(TXN_KEY)
            .await
            .expect("transaction record after reconciliation")
            .version,
        1
    );

    // Lease renewal timeout: grant one production lease, attach an exact live
    // record bound to it, and stall the renewal stream at the proxy. Caller
    // timeout drops that pending transport, preserving the original lease id
    // and raw TTL/live proof without rewriting the live record or registering a
    // fresh node/live authority.
    let grant_deadline = deadline(5);
    let mut lease_store = connect_store(&factory, &fixture, grant_deadline)
        .await
        .expect("warm connect for lease grant");
    let lease: LeaseReply = lease_store
        .grant(grant_deadline)
        .await
        .expect("grant lease");
    assert!(lease.id > 0 && lease.ttl > 0);

    let attach_deadline = deadline(5);
    let attach_revision = fixture
        .root()
        .snapshot(b"/quervant/v1/control/")
        .await
        .revision;
    let attach = ControlTxn {
        compares: vec![ControlCompare::VersionEq(LIVE_KEY.to_vec(), 0)],
        writes: vec![ControlWrite::Put {
            key: LIVE_KEY.to_vec(),
            value: LIVE_VALUE.to_vec(),
            lease: Some(lease.id),
        }],
    };
    let attached_revision = lease_store
        .commit(attach_deadline, attach, attach_revision)
        .await
        .expect("attach exact live record to granted lease");
    assert!(attached_revision > attach_revision);
    let raw_live_before = fixture
        .root()
        .exact(LIVE_KEY)
        .await
        .expect("attached live record");
    assert_eq!(raw_live_before.value, LIVE_VALUE);
    assert_eq!(raw_live_before.lease, lease.id);
    assert_eq!(raw_live_before.version, 1);
    let ttl_before = fixture
        .root()
        .lease_time_to_live(lease.id)
        .await
        .expect("raw lease TTL before stalled renewal");
    assert!(ttl_before > 0 && ttl_before <= LEASE_TTL_SECONDS.max(30));
    let before_renew_snapshot = fixture.root().snapshot(b"/quervant/v1/control/").await;

    proxy.hold().await.expect("arm stalled renewal hold");
    let renew_client_before = proxy.client_bytes_forwarded();
    let renew_server_before = proxy.server_bytes_forwarded();
    let renew_deadline = deadline(1);
    let mut renew_store = connect_store(&factory, &fixture, renew_deadline)
        .await
        .expect("warm connect for stalled renewal");
    let mut renew = Box::pin(renew_store.renew(renew_deadline, lease.id));
    tokio::select! {
        biased;
        result = &mut renew => {
            panic!("stalled renewal completed before the downstream hold engaged: {result:?}")
        }
        held = wait_hold_engaged(&proxy) => held,
    }
    assert!(
        proxy.client_bytes_forwarded() > renew_client_before,
        "renewal request bytes were not forwarded upstream"
    );
    assert_eq!(
        proxy.server_bytes_forwarded(),
        renew_server_before,
        "renewal response/stream bytes were not withheld"
    );
    assert_eq!(renew.await, Err(ControlError::Deadline));
    proxy
        .release_hold()
        .await
        .expect("release stalled renewal hold");
    wait_forwarded_downstream(&proxy, renew_server_before).await;
    drop(renew_store);

    let after_renew_snapshot = fixture.root().snapshot(b"/quervant/v1/control/").await;
    assert_eq!(
        after_renew_snapshot.records, before_renew_snapshot.records,
        "renewal uncertainty must not rewrite a live report or register a fresh node"
    );
    assert_eq!(
        after_renew_snapshot.revision,
        before_renew_snapshot.revision
    );
    let raw_live_after = fixture
        .root()
        .exact(LIVE_KEY)
        .await
        .expect("live record after renewal timeout");
    assert_eq!(raw_live_after, raw_live_before);
    let ttl_after = fixture
        .root()
        .lease_time_to_live(lease.id)
        .await
        .expect("raw original lease TTL after stalled renewal");
    assert!(
        ttl_after > 0,
        "the original granted lease id remains live after renewal timeout"
    );

    let renewal_reconcile_dials = hooks.control_physical_dials();
    let renewed_live = read_key(&factory, &fixture, LIVE_KEY, deadline(5))
        .await
        .expect("read-only live proof reconciliation");
    assert_eq!(
        hooks.control_physical_dials(),
        renewal_reconcile_dials + 1,
        "canceled renewal generation must redial exactly once"
    );
    assert_eq!(renewed_live.pairs.len(), 1);
    assert_eq!(renewed_live.pairs[0].value, LIVE_VALUE);
    assert_eq!(renewed_live.pairs[0].lease, lease.id);
    // The live lease TTL is time-varying: separate raw observations of the
    // same lease can legitimately differ while the lease and its attached
    // record remain intact. A bounded decrement control proves two independent
    // positive samples differ without rewriting the live record, changing the
    // control revision or touching the production physical-dial count.
    let ttl_control_deadline = deadline(4);
    let raw_ttl_dials_before = hooks.control_physical_dials();
    let raw_live_before_ttl_control =
        tokio::time::timeout_at(ttl_control_deadline, fixture.root().exact(LIVE_KEY))
            .await
            .expect("bounded raw live read before TTL control")
            .expect("live record before raw TTL control");
    let raw_snapshot_before_ttl_control = tokio::time::timeout_at(
        ttl_control_deadline,
        fixture.root().snapshot(b"/quervant/v1/control/"),
    )
    .await
    .expect("bounded raw control snapshot before TTL control");
    let mut ttl_sample_count = 0_u8;
    let mut later_ttl = None;
    while ttl_sample_count < 3 {
        if ttl_sample_count > 0 {
            let now = tokio::time::Instant::now();
            assert!(
                now < ttl_control_deadline,
                "raw lease TTL decrement control exceeded its bounded deadline"
            );
            let wait = Duration::from_millis(1100)
                .min(ttl_control_deadline.saturating_duration_since(now));
            tokio::time::sleep(wait).await;
        }
        ttl_sample_count += 1;
        let sample = tokio::time::timeout_at(
            ttl_control_deadline,
            fixture.root().lease_time_to_live(lease.id),
        )
        .await
        .expect("bounded raw lease TTL decrement observation")
        .expect("raw original lease TTL decrement observation");
        assert!(
            sample > 0,
            "the original granted lease expired during the raw TTL control"
        );
        if sample < ttl_after {
            later_ttl = Some(sample);
            break;
        }
    }
    let later_ttl = later_ttl
        .expect("bounded raw lease TTL decrement control did not observe a positive decrease");
    let raw_live_after_ttl_control =
        tokio::time::timeout_at(ttl_control_deadline, fixture.root().exact(LIVE_KEY))
            .await
            .expect("bounded raw live read after TTL control")
            .expect("live record after raw TTL control");
    assert_eq!(
        raw_live_after_ttl_control, raw_live_before_ttl_control,
        "raw lease TTL observations must not rewrite the live record"
    );
    let raw_snapshot_after_ttl_control = tokio::time::timeout_at(
        ttl_control_deadline,
        fixture.root().snapshot(b"/quervant/v1/control/"),
    )
    .await
    .expect("bounded raw control snapshot after TTL control");
    assert_eq!(
        raw_snapshot_after_ttl_control.revision, raw_snapshot_before_ttl_control.revision,
        "raw lease TTL observations must not mutate the control revision"
    );
    assert_eq!(
        raw_snapshot_after_ttl_control.records, raw_snapshot_before_ttl_control.records,
        "raw lease TTL observations must not mutate control records"
    );
    assert_eq!(
        hooks.control_physical_dials(),
        raw_ttl_dials_before,
        "raw lease TTL observations must not add production physical dials"
    );
    assert!(
        later_ttl > 0,
        "the later raw TTL sample for the original granted lease remains positive"
    );
    drop(lease_store);
    proxy.stop().await.expect("stop opaque relay");
}
