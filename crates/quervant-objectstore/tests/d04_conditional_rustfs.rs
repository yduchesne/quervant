//! D04-A R1–R6: conditional-update acceptance against real RustFS.
//!
//! These tests are `#[ignore]`d by default and must be selected explicitly by
//! `tests/rustfs/run-d04.sh` or an equivalent complete `QUERVANT_RUSTFS_*`
//! environment. A skipped default run is not provider evidence.

#![cfg(feature = "s3")]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey, ObjectStoreError,
    S3Config, S3ObjectStore, TransferLimits, rustfs_reference_capabilities,
};
use support::{Fault, Proxy, Rule};

const REV_1: &[u8] = b"d04-a revision 000001";
const REV_2: &[u8] = b"d04-a revision 000002";
const REV_3: &[u8] = b"d04-a revision 000003";
const REV_4: &[u8] = b"d04-a revision 000004";

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Env {
    endpoint: String,
    region: String,
    bucket: String,
    access_key: String,
    secret_key: String,
}

fn require_env() -> Env {
    let endpoint = std::env::var("QUERVANT_RUSTFS_ENDPOINT")
        .expect("QUERVANT_RUSTFS_ENDPOINT must be set for real RustFS acceptance");
    let bucket = std::env::var("QUERVANT_RUSTFS_BUCKET")
        .expect("QUERVANT_RUSTFS_BUCKET must be set for real RustFS acceptance");
    let access_key = std::env::var("QUERVANT_RUSTFS_ACCESS_KEY")
        .expect("QUERVANT_RUSTFS_ACCESS_KEY must be set for real RustFS acceptance");
    let secret_key = std::env::var("QUERVANT_RUSTFS_SECRET_KEY")
        .expect("QUERVANT_RUSTFS_SECRET_KEY must be set for real RustFS acceptance");
    let region = std::env::var("QUERVANT_RUSTFS_REGION")
        .expect("QUERVANT_RUSTFS_REGION must be set for real RustFS acceptance");
    assert!(
        !endpoint.trim().is_empty(),
        "QUERVANT_RUSTFS_ENDPOINT must not be empty"
    );
    assert!(
        !bucket.trim().is_empty(),
        "QUERVANT_RUSTFS_BUCKET must not be empty"
    );
    assert!(
        !access_key.trim().is_empty(),
        "QUERVANT_RUSTFS_ACCESS_KEY must not be empty"
    );
    assert!(
        !secret_key.trim().is_empty(),
        "QUERVANT_RUSTFS_SECRET_KEY must not be empty"
    );
    assert!(
        endpoint.starts_with("http://"),
        "real RustFS acceptance requires an http:// endpoint"
    );
    Env {
        endpoint,
        region,
        bucket,
        access_key,
        secret_key,
    }
}

fn parse_host_port(endpoint: &str) -> (String, u16) {
    let rest = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .unwrap_or(endpoint);
    let rest = rest.trim_end_matches('/');
    match rest.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().expect("port")),
        None => (rest.to_owned(), 80),
    }
}

fn run_id() -> u128 {
    static RUN: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *RUN.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    })
}

fn prefix(name: &str) -> String {
    let run = run_id();
    format!("d04/{name}/run-{}-{run}", std::process::id())
}

fn object_key(name: &str) -> ObjectKey {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    ObjectKey::parse(format!("{name}-{n}")).unwrap()
}

fn limits() -> TransferLimits {
    TransferLimits::new(16 * 1024 * 1024)
}

fn qualified_capabilities() -> quervant_objectstore::ObjectStoreCapabilities {
    rustfs_reference_capabilities().with_conditional_versioned_update(true)
}

fn config(env: &Env, endpoint: &str, prefix: &str) -> S3Config {
    S3Config::new(
        endpoint.to_owned(),
        env.region.clone(),
        env.bucket.clone(),
        env.access_key.clone(),
        env.secret_key.clone(),
    )
    .with_prefix(prefix)
    .with_capabilities(qualified_capabilities())
    .with_timeouts(Duration::from_secs(5), Duration::from_secs(20))
}

async fn direct_store(env: &Env, prefix: &str) -> S3ObjectStore {
    let store = S3ObjectStore::new(config(env, &env.endpoint, prefix)).expect("valid config");
    store.create_bucket_if_absent().await.expect("bucket");
    store
}

fn proxy_store(env: &Env, endpoint: &str, prefix: &str) -> S3ObjectStore {
    S3ObjectStore::new(config(env, endpoint, prefix)).expect("valid config")
}

async fn read(store: &S3ObjectStore, key: &ObjectKey) -> quervant_objectstore::VersionedObject {
    store.read_versioned(key, &limits()).await.unwrap()
}

async fn create(
    store: &S3ObjectStore,
    key: &ObjectKey,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    store
        .create_if_absent(key, &ContentDescriptor::of(body), body, &limits())
        .await
}

async fn swap(
    store: &S3ObjectStore,
    key: &ObjectKey,
    version: &quervant_objectstore::ObjectVersion,
    body: &[u8],
) -> Result<(), ConditionalWriteError> {
    store
        .compare_and_swap(key, version, &ContentDescriptor::of(body), body, &limits())
        .await
}

// R1: one whole-object GET provides both bytes and token; no HEAD participates.
#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r01_versioned_read_uses_one_get_and_no_head() {
    let env = require_env();
    let (host, port) = parse_host_port(&env.endpoint);
    let proxy = Proxy::start(&host, port).await;
    let prefix = prefix("r01");
    let direct = direct_store(&env, &prefix).await;
    let key = object_key("present");
    create(&direct, &key, REV_1).await.unwrap();

    let store = proxy_store(&env, &proxy.endpoint, &prefix);
    let observed = read(&store, &key).await;
    assert_eq!(observed.bytes, REV_1);
    assert_eq!(proxy.observed("GET", key.as_str()), 1);
    assert_eq!(proxy.observed("HEAD", key.as_str()), 0);

    let missing = object_key("missing");
    assert!(matches!(
        store.read_versioned(&missing, &limits()).await.unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    assert_eq!(proxy.observed("GET", missing.as_str()), 1);
    assert_eq!(proxy.observed("HEAD", missing.as_str()), 0);
    proxy.stop().await;
}

// R2: tokens are bound to the provider namespace and full key; stale tokens
// cannot replace a newer image.
#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail() {
    let env = require_env();
    let (host, port) = parse_host_port(&env.endpoint);
    let proxy = Proxy::start(&host, port).await;
    let prefix_a = prefix("r02-a");
    let prefix_b = prefix("r02-b");
    let direct_a = direct_store(&env, &prefix_a).await;
    let direct_b = direct_store(&env, &prefix_b).await;

    let primary = object_key("primary");
    let sibling = object_key("sibling");
    create(&direct_a, &primary, REV_1).await.unwrap();
    create(&direct_a, &sibling, REV_1).await.unwrap();
    create(&direct_b, &primary, REV_1).await.unwrap();
    let token = read(&direct_a, &primary).await.version;

    let wrong_key_store = proxy_store(&env, &proxy.endpoint, &prefix_a);
    assert!(matches!(
        swap(&wrong_key_store, &sibling, &token, REV_2)
            .await
            .unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));
    assert_eq!(proxy.observed("PUT", sibling.as_str()), 0);

    let wrong_namespace_store = proxy_store(&env, &proxy.endpoint, &prefix_b);
    assert!(matches!(
        swap(&wrong_namespace_store, &primary, &token, REV_2)
            .await
            .unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));
    assert_eq!(proxy.observed("PUT", primary.as_str()), 0);

    swap(&direct_a, &primary, &token, REV_2).await.unwrap();
    assert_eq!(read(&direct_a, &primary).await.bytes, REV_2);
    assert!(matches!(
        swap(&direct_a, &primary, &token, REV_3).await.unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(read(&direct_a, &primary).await.bytes, REV_2);
    proxy.stop().await;
}

// R3: strict create succeeds once and treats identical existing bytes as a
// conflict without reading them back.
#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r03_strict_create_conflicts_on_identical_existing_bytes() {
    let env = require_env();
    let (host, port) = parse_host_port(&env.endpoint);
    let proxy = Proxy::start(&host, port).await;
    let prefix = prefix("r03");
    let direct = direct_store(&env, &prefix).await;
    let key = object_key("strict");

    let store = proxy_store(&env, &proxy.endpoint, &prefix);
    create(&store, &key, REV_1).await.unwrap();
    assert!(matches!(
        create(&store, &key, REV_1).await.unwrap_err(),
        ConditionalWriteError::Conflict
    ));
    assert_eq!(proxy.observed("PUT", key.as_str()), 2);
    assert_eq!(proxy.observed("GET", key.as_str()), 0);
    assert_eq!(read(&direct, &key).await.bytes, REV_1);
    proxy.stop().await;
}

// R4: real two-writer contention has at most one confirmed winner, and a stale
// original token can never install an older image after a newer one commits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a running pinned RustFS instance"]
async fn r04_real_contention_and_stale_token_rejection() {
    let env = require_env();
    let store = Arc::new(direct_store(&env, &prefix("r04")).await);

    for _ in 0..16 {
        let key = object_key("race");
        create(&store, &key, REV_1).await.unwrap();
        let original = read(&store, &key).await.version;

        let left = {
            let store = Arc::clone(&store);
            let key = key.clone();
            let token = original.clone();
            tokio::spawn(async move {
                store
                    .compare_and_swap(
                        &key,
                        &token,
                        &ContentDescriptor::of(REV_2),
                        REV_2,
                        &limits(),
                    )
                    .await
            })
        };
        let right = {
            let store = Arc::clone(&store);
            let key = key.clone();
            let token = original.clone();
            tokio::spawn(async move {
                store
                    .compare_and_swap(
                        &key,
                        &token,
                        &ContentDescriptor::of(REV_3),
                        REV_3,
                        &limits(),
                    )
                    .await
            })
        };
        let (left, right) = tokio::join!(left, right);
        let outcomes = [left.unwrap(), right.unwrap()];
        let wins = outcomes.iter().filter(|result| result.is_ok()).count();
        assert!(
            wins <= 1,
            "at most one confirmed competing success: {outcomes:?}"
        );
        for outcome in &outcomes {
            assert!(
                matches!(
                    outcome,
                    Ok(())
                        | Err(ConditionalWriteError::Conflict)
                        | Err(ConditionalWriteError::OutcomeUnknown(_))
                ),
                "unexpected contention outcome: {outcome:?}"
            );
        }

        // Force a newer image to commit, then submit the loser/original token.
        let current = read(&store, &key).await;
        swap(&store, &key, &current.version, REV_4).await.unwrap();
        assert!(matches!(
            swap(&store, &key, &original, REV_1).await.unwrap_err(),
            ConditionalWriteError::Conflict
        ));
        assert_eq!(read(&store, &key).await.bytes, REV_4);
    }
}

// R5: lost responses and cancellation are unknown, not success or abort;
// pre-submit 503/403 remain unknown/rejected and never change bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a running pinned RustFS instance"]
async fn r05_unknown_outcomes_and_cancellation_are_not_reconciled() {
    let env = require_env();
    let (host, port) = parse_host_port(&env.endpoint);
    let proxy = Proxy::start(&host, port).await;
    let prefix = prefix("r05");
    let direct = direct_store(&env, &prefix).await;

    let dropped = object_key("forward-then-drop");
    proxy.add_rule(Rule {
        method: "PUT".to_owned(),
        key_contains: dropped.as_str().to_owned(),
        nth: 1,
        fault: Fault::ForwardThenDrop,
    });
    let store = proxy_store(&env, &proxy.endpoint, &prefix);
    assert!(matches!(
        create(&store, &dropped, REV_1).await.unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(_)
    ));
    assert_eq!(proxy.observed("PUT", dropped.as_str()), 1);
    assert_eq!(read(&direct, &dropped).await.bytes, REV_1);

    let conflict_status = object_key("pre-forward-409");
    proxy.add_rule(Rule {
        method: "PUT".to_owned(),
        key_contains: conflict_status.as_str().to_owned(),
        nth: 1,
        fault: Fault::ReturnStatus(409),
    });
    assert!(matches!(
        create(&store, &conflict_status, REV_1).await.unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(_)
    ));
    assert_eq!(proxy.observed("PUT", conflict_status.as_str()), 1);
    assert!(matches!(
        direct
            .read_versioned(&conflict_status, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));

    let unavailable = object_key("pre-forward-503");
    proxy.add_rule(Rule {
        method: "PUT".to_owned(),
        key_contains: unavailable.as_str().to_owned(),
        nth: 1,
        fault: Fault::Return503,
    });
    assert!(matches!(
        create(&store, &unavailable, REV_1).await.unwrap_err(),
        ConditionalWriteError::OutcomeUnknown(_)
    ));
    assert_eq!(proxy.observed("PUT", unavailable.as_str()), 1);
    assert!(matches!(
        direct
            .read_versioned(&unavailable, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));

    let forbidden = object_key("pre-forward-403");
    create(&direct, &forbidden, REV_1).await.unwrap();
    proxy.add_rule(Rule {
        method: "PUT".to_owned(),
        key_contains: forbidden.as_str().to_owned(),
        nth: 1,
        fault: Fault::ReturnStatus(403),
    });
    assert!(matches!(
        create(&store, &forbidden, REV_2).await.unwrap_err(),
        ConditionalWriteError::Rejected(ObjectStoreError::Backend { .. })
    ));
    assert_eq!(read(&direct, &forbidden).await.bytes, REV_1);

    let cancelled = object_key("cancelled-after-submit");
    proxy.add_rule(Rule {
        method: "PUT".to_owned(),
        key_contains: cancelled.as_str().to_owned(),
        nth: 1,
        fault: Fault::ForwardThenCheckpoint("d04-r05-cancelled".to_owned()),
    });
    let task = {
        let store = proxy_store(&env, &proxy.endpoint, &prefix);
        let key = cancelled.clone();
        tokio::spawn(async move { create(&store, &key, REV_1).await })
    };
    for _ in 0..200 {
        if proxy.checkpoint_hit("d04-r05-cancelled") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(proxy.checkpoint_hit("d04-r05-cancelled"));
    task.abort();
    let _ = task.await;
    assert_eq!(proxy.observed("PUT", cancelled.as_str()), 1);
    // The forwarded request may have applied; re-read rather than infer abort.
    assert_eq!(read(&direct, &cancelled).await.bytes, REV_1);
    proxy.stop().await;
}

// R6: truncated and ETag-invalid GET responses never yield bytes or a token.
#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r06_truncated_and_invalid_etag_reads_fail_closed() {
    let env = require_env();
    let (host, port) = parse_host_port(&env.endpoint);
    let proxy = Proxy::start(&host, port).await;
    let prefix = prefix("r06");
    let direct = direct_store(&env, &prefix).await;
    let store = proxy_store(&env, &proxy.endpoint, &prefix);
    let body: Vec<u8> = (0..=255).cycle().take(4096).collect();

    let truncated = object_key("truncated");
    create(&direct, &truncated, &body).await.unwrap();
    proxy.add_rule(Rule {
        method: "GET".to_owned(),
        key_contains: truncated.as_str().to_owned(),
        nth: 1,
        fault: Fault::TruncateBodyAfter(8),
    });
    let error = store
        .read_versioned(&truncated, &limits())
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { .. }
                | ObjectStoreError::Transient { .. }
                | ObjectStoreError::LengthMismatch { .. }
                | ObjectStoreError::LimitExceeded { .. }
        ),
        "unexpected truncated read error: {error:?}"
    );

    let missing_etag = object_key("missing-etag");
    create(&direct, &missing_etag, REV_1).await.unwrap();
    proxy.add_rule(Rule {
        method: "GET".to_owned(),
        key_contains: missing_etag.as_str().to_owned(),
        nth: 1,
        fault: Fault::RemoveHeader("ETag".to_owned()),
    });
    assert!(matches!(
        store
            .read_versioned(&missing_etag, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::Backend { .. }
    ));

    let empty_etag = object_key("empty-etag");
    create(&direct, &empty_etag, REV_1).await.unwrap();
    proxy.add_rule(Rule {
        method: "GET".to_owned(),
        key_contains: empty_etag.as_str().to_owned(),
        nth: 1,
        fault: Fault::SetHeader("ETag".to_owned(), String::new()),
    });
    assert!(matches!(
        store
            .read_versioned(&empty_etag, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::Backend { .. }
    ));

    assert_eq!(read(&direct, &truncated).await.bytes, body);
    proxy.stop().await;
}
