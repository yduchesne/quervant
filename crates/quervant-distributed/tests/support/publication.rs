//! Owned real-provider fixture for D04-P2 authority initialization.
//!
//! Each fixture creates one fresh bucket plus separately scoped Authority,
//! Writer and Reader users, each with an identity policy covering the exact
//! cluster/index and one or two shard ordinals. Root credentials are used only
//! for provisioning, independent verification, deliberate corruption and owned
//! cleanup; production operations receive only the matching scoped
//! `S3ObjectStore`.
//!
//! The fixture reuses the D04-B test-only policy builder and signed raw
//! `Http` helper by module path. No S3 signing, cryptography or objectstore
//! support source is implemented or modified here.

#![allow(dead_code)]

use serde_json::{Value, json};

use quervant_distributed::catalog::{ClusterId, IndexId};
use quervant_objectstore::{
    ConditionalObjectStore, ContentDescriptor, ObjectKey, ObjectStore, PutPrecondition, S3Config,
    S3ObjectStore, TransferLimits, rustfs_reference_capabilities,
};

use super::credentials::{Layout, Role, policy_document};
use super::rustfs_fixture::{Creds, Http, ProviderEnv, RawResponse, encode_key, percent_encode};

fn random_hex<const N: usize>(context: &str) -> String {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)
        .unwrap_or_else(|error| panic!("could not draw {context} random bytes: {error}"));
    let mut out = String::with_capacity(N * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn flattened_policy(layouts: &[Layout], role: Role) -> Value {
    let mut statements = Vec::new();
    for layout in layouts {
        let document = policy_document(layout, role);
        let entries = document
            .get("Statement")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{} policy must contain statements", role.label()));
        statements.extend(entries.iter().cloned());
    }
    json!({
        "Version": "2012-10-17",
        "Statement": statements,
    })
}

fn assert_status(response: &RawResponse, expected: u16, operation: &str) {
    assert_eq!(
        response.status,
        expected,
        "{operation} returned {}: {}",
        response.status,
        response.body_text()
    );
}

/// One disposable bucket plus separately scoped Authority, Writer and Reader
/// principals.
pub struct PublicationFixture {
    /// Signed raw request helper for independent root/provider observations.
    pub http: Http,
    /// Root fixture credentials.
    pub root: Creds,
    /// Scoped Authority credentials.
    pub authority: Creds,
    /// Scoped create-only immutable-data Writer credentials.
    pub writer: Creds,
    /// Scoped read-only Reader credentials.
    pub reader: Creds,
    /// Second valid create-only Writer principal whose policy covers only
    /// shard 1 when the fixture has two shards; never a root/Authority credential.
    pub writer_shard1: Option<Creds>,
    /// Owned bucket name.
    pub bucket: String,
    /// Exact catalog cluster identity.
    pub cluster: ClusterId,
    /// Exact catalog index identity.
    pub index: IndexId,
    /// Canonical shard layouts covered by every role policy.
    pub layouts: Vec<Layout>,
    cleanup: CleanupGuard,
}

struct CleanupGuard {
    http: Http,
    root: Creds,
    bucket: String,
    users: Vec<String>,
    policies: Vec<String>,
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        // Best effort: a failed cleanup is surfaced by the next run's unique
        // names, never by a panic while unwinding.
        for user in &self.users {
            let _ = self.http.try_admin(
                &self.root,
                "DELETE",
                &format!("remove-user?accessKey={}", percent_encode(user)),
                &[],
                None,
            );
        }
        for policy in &self.policies {
            let _ = self.http.try_admin(
                &self.root,
                "DELETE",
                &format!("remove-canned-policy?name={}", percent_encode(policy)),
                &[],
                None,
            );
        }
        for key in list_keys(&self.http, &self.root, &self.bucket) {
            let _ = self.http.try_request(
                &self.root,
                "DELETE",
                &format!("/{}/{}", self.bucket, encode_key(&key)),
                &[],
                None,
            );
        }
        let _ = self.http.try_request(
            &self.root,
            "DELETE",
            &format!("/{}", self.bucket),
            &[],
            None,
        );
    }
}

fn provision_role(
    http: &Http,
    root: &Creds,
    layouts: &[Layout],
    role: Role,
    short: &str,
    cleanup: &mut CleanupGuard,
) -> Creds {
    let access_prefix = match role {
        Role::Authority => "qvp",
        Role::Writer => "qvw",
        Role::Reader => "qvr",
    };
    let access = format!("{access_prefix}{short}");
    let policy = format!("qvd04p2-{short}-{}", role.label());
    let credentials = Creds::new(
        access.clone(),
        random_hex::<16>(&format!("{} IAM secret", role.label())),
    );

    let users = http.admin(root, "GET", "list-users", &[], None);
    assert_status(&users, 200, "root user listing");
    let users: Value = serde_json::from_slice(&users.body).expect("list-users JSON");
    assert!(
        users.get(access.as_str()).is_none(),
        "fixture user {access} exists"
    );
    let policies = http.admin(root, "GET", "list-canned-policies", &[], None);
    assert_status(&policies, 200, "root policy listing");
    let policies: Value =
        serde_json::from_slice(&policies.body).expect("list-canned-policies JSON");
    assert!(
        policies.get(policy.as_str()).is_none(),
        "fixture policy {policy} exists"
    );

    let document = flattened_policy(layouts, role);
    let added = http.admin(
        root,
        "PUT",
        &format!("add-canned-policy?name={}", percent_encode(&policy)),
        &[("Content-Type", "application/json".to_owned())],
        Some(document.to_string().as_bytes()),
    );
    assert_status(&added, 200, "root role policy creation");
    cleanup.policies.push(policy.clone());

    let body = format!(
        "{{\"secretKey\":\"{}\",\"status\":\"enabled\"}}",
        credentials.secret
    );
    let added = http.admin(
        root,
        "PUT",
        &format!("add-user?accessKey={}", percent_encode(&access)),
        &[("Content-Type", "application/json".to_owned())],
        Some(body.as_bytes()),
    );
    assert_status(&added, 200, "root role user creation");
    cleanup.users.push(access.clone());

    let attached = http.admin(
        root,
        "PUT",
        &format!(
            "set-user-or-group-policy?policyName={}&userOrGroup={}&isGroup=false",
            percent_encode(&policy),
            percent_encode(&access)
        ),
        &[],
        None,
    );
    assert_status(&attached, 200, "root role policy attachment");

    // Independent attachment verification before any scoped denial is
    // interpreted.
    let users = http.admin(root, "GET", "list-users", &[], None);
    assert_status(&users, 200, "root attachment verification");
    let users: Value = serde_json::from_slice(&users.body).expect("list-users JSON");
    let record = users
        .get(access.as_str())
        .expect("created role user missing");
    assert_eq!(
        record.get("status").and_then(Value::as_str),
        Some("enabled")
    );
    assert_eq!(
        record.get("policyName").and_then(Value::as_str),
        Some(policy.as_str())
    );
    credentials
}

impl PublicationFixture {
    /// Provision the owned fixture and prove scoped read/create plus the
    /// scoped denials before use.
    #[must_use]
    pub async fn provision(
        label: &str,
        cluster: ClusterId,
        index: IndexId,
        shard_count: u32,
    ) -> Self {
        assert!(
            (1..=2).contains(&shard_count),
            "the real D04-P2 fixture covers one or two shards"
        );
        let env = ProviderEnv::require();
        let http = Http::new(env.endpoint.clone(), env.region.clone());
        let short = random_hex::<8>("fixture suffix");
        let bucket = format!("qvd04p2-{label}-{short}");

        let cluster_text = cluster.to_string();
        let index_text = index.to_string();
        let layouts: Vec<Layout> = (0..shard_count)
            .map(|shard| {
                Layout::new(
                    bucket.clone(),
                    cluster_text.clone(),
                    index_text.clone(),
                    format!("{shard:08x}"),
                )
            })
            .collect();

        let buckets = http.request(&env.root, "GET", "/", &[], None);
        assert_status(&buckets, 200, "root bucket listing");
        assert!(
            !buckets.body_text().contains(&bucket),
            "fixture bucket {bucket} already exists"
        );

        let created = http.request(&env.root, "PUT", &format!("/{bucket}"), &[], None);
        assert_status(&created, 200, "root bucket creation");

        let mut cleanup = CleanupGuard {
            http: http.clone(),
            root: env.root.clone(),
            bucket: bucket.clone(),
            users: Vec::new(),
            policies: Vec::new(),
        };

        let authority = provision_role(
            &http,
            &env.root,
            &layouts,
            Role::Authority,
            &short,
            &mut cleanup,
        );
        let writer = provision_role(
            &http,
            &env.root,
            &layouts,
            Role::Writer,
            &short,
            &mut cleanup,
        );
        let reader = provision_role(
            &http,
            &env.root,
            &layouts,
            Role::Reader,
            &short,
            &mut cleanup,
        );
        let writer_shard1 = if layouts.len() == 2 {
            let second_short = format!("{short}1");
            Some(provision_role(
                &http,
                &env.root,
                &layouts[1..2],
                Role::Writer,
                &second_short,
                &mut cleanup,
            ))
        } else {
            None
        };

        let fixture = Self {
            http: http.clone(),
            root: env.root.clone(),
            authority,
            writer,
            reader,
            writer_shard1,
            bucket,
            cluster,
            index,
            layouts: layouts.clone(),
            cleanup,
        };

        let limits = TransferLimits::new(1024);

        // Positive scoped authority read/create proves the production adapter
        // can use the exact attached identity policy.
        let scoped = fixture.authority_store(0);
        let probe = ObjectKey::parse(fixture.layouts[0].full("authority/intents/probe.intent"))
            .expect("probe key");
        let body = b"d04-p2 scoped authority probe";
        let descriptor = ContentDescriptor::of(body);
        scoped
            .create_if_absent(&probe, &descriptor, body, &limits)
            .await
            .expect("scoped authority create must succeed");
        let read = scoped
            .get(&probe, None, &limits)
            .await
            .expect("scoped authority read");
        assert_eq!(read, body);

        // Positive scoped Writer create/read on the immutable data prefix.
        let writer_store = fixture.writer_store(0);
        let writer_probe =
            ObjectKey::parse(fixture.layouts[0].full("data/index/segments/probe.seg"))
                .expect("writer probe key");
        let writer_body = b"d04-i scoped writer probe";
        let writer_descriptor = ContentDescriptor::of(writer_body);
        writer_store
            .put(
                &writer_probe,
                &writer_descriptor,
                writer_body,
                PutPrecondition::IfAbsent,
                &limits,
            )
            .await
            .expect("scoped writer create must succeed");
        assert_eq!(
            writer_store
                .get(&writer_probe, None, &limits)
                .await
                .expect("scoped writer read"),
            writer_body
        );

        // The Writer identity can never create or replace `authority/CURRENT`.
        let pointer_probe = ObjectKey::parse(fixture.layouts[0].full("authority/CURRENT"))
            .expect("pointer probe key");
        let pointer_body = b"d04-i writer must not own CURRENT";
        assert!(
            writer_store
                .put(
                    &pointer_probe,
                    &ContentDescriptor::of(pointer_body),
                    pointer_body,
                    PutPrecondition::IfAbsent,
                    &limits,
                )
                .await
                .is_err(),
            "a scoped Writer must not create the authority pointer"
        );
        assert_ne!(
            fixture
                .root_get(&fixture.layouts[0].full("authority/CURRENT"))
                .status,
            200,
            "the denied Writer created no authority pointer"
        );

        // Positive scoped Reader read of committed data, with no write ability.
        let reader_store = fixture.reader_store(0);
        assert_eq!(
            reader_store
                .get(&writer_probe, None, &limits)
                .await
                .expect("scoped reader read"),
            writer_body
        );
        let reader_probe =
            ObjectKey::parse(fixture.layouts[0].full("data/index/segments/reader-probe.seg"))
                .expect("reader probe key");
        let reader_body = b"d04-i reader must not write";
        assert!(
            reader_store
                .put(
                    &reader_probe,
                    &ContentDescriptor::of(reader_body),
                    reader_body,
                    PutPrecondition::IfAbsent,
                    &limits,
                )
                .await
                .is_err(),
            "a scoped Reader must not create immutable data"
        );
        assert_ne!(
            fixture
                .root_get(&fixture.layouts[0].full("data/index/segments/reader-probe.seg"))
                .status,
            200,
            "the denied Reader created no data object"
        );

        fixture
    }

    /// Prove the scoped Writer identity cannot replace an occupied
    /// `authority/CURRENT` with the exact conditional request shape.
    ///
    /// The check runs only after the fixture has created a real pointer. It
    /// first proves the identity policy is still attached and the Writer's
    /// immutable-data create/read path still works, then observes the occupied
    /// pointer by root and by the scoped Writer. One signed raw Writer `PUT`
    /// carries the live quoted `If-Match` token and distinct bytes: only the
    /// provider authorization policy can reject that request. A root
    /// conditional replacement of a separate disposable object proves the
    /// request shape is well formed, so a signing or header fault cannot
    /// satisfy the denial.
    pub async fn assert_writer_cannot_replace_occupied_current(&self, shard: usize) {
        assert!(shard < self.layouts.len(), "covered shard");
        let limits = TransferLimits::new(1024);

        // The attachment and the existing Writer immutable-data path must still
        // be intact before any denial is interpreted.
        let users = self.http.admin(&self.root, "GET", "list-users", &[], None);
        assert_status(&users, 200, "root attachment verification");
        let users: Value = serde_json::from_slice(&users.body).expect("list-users JSON");
        let writer_record = users
            .get(self.writer.access.as_str())
            .expect("the scoped writer user exists");
        assert_eq!(
            writer_record.get("status").and_then(Value::as_str),
            Some("enabled"),
            "the scoped writer identity is enabled"
        );
        assert!(
            writer_record
                .get("policyName")
                .and_then(Value::as_str)
                .is_some(),
            "the scoped writer identity policy is attached"
        );
        let writer_probe =
            ObjectKey::parse(self.layouts[shard].full("data/index/segments/probe.seg"))
                .expect("writer probe key");
        assert_eq!(
            self.writer_store(shard)
                .get(&writer_probe, None, &limits)
                .await
                .expect("scoped writer read"),
            b"d04-i scoped writer probe".as_slice(),
            "the Writer immutable-data path is unchanged"
        );

        // The occupied authoritative pointer and its live token.
        let pointer_relative = self.layouts[shard].rel_current();
        let pointer_full = self.layouts[shard].full(&pointer_relative);
        let pointer = ObjectKey::parse(pointer_full.clone()).expect("pointer key");
        let occupied = self.root_get(&pointer_full);
        assert_status(&occupied, 200, "occupied CURRENT observation");
        let occupied_bytes = occupied.body.clone();
        let occupied_etag = occupied.etag().expect("the occupied CURRENT has an ETag");
        assert_eq!(
            self.writer_store(shard)
                .get(&pointer, None, &limits)
                .await
                .expect("scoped writer CURRENT read"),
            occupied_bytes,
            "the scoped Writer observes the same authoritative bytes"
        );

        // One signed raw Writer replacement using the live quoted token.
        let replacement = b"d04-i writer must not replace occupied CURRENT";
        let denied = self.http.request(
            &self.writer,
            "PUT",
            &format!("/{}/{}", self.bucket, encode_key(&pointer_full)),
            &[("If-Match", format!("\"{occupied_etag}\""))],
            Some(replacement),
        );
        let observed_bytes = self.root_get(&pointer_full);
        let observed_etag = self.root_etag(&pointer_full);
        assert_eq!(
            denied.status,
            403,
            "an occupied CURRENT Writer replacement returned {}: {}",
            denied.status,
            denied.body_text()
        );
        assert_eq!(
            denied.error_code().as_deref(),
            Some("AccessDenied"),
            "the provider directly denied the Writer replacement"
        );
        assert_eq!(
            observed_bytes.body, occupied_bytes,
            "the denied Writer replacement changed the authoritative bytes"
        );
        assert_eq!(
            observed_etag,
            Some(occupied_etag),
            "the denied Writer replacement changed the authoritative ETag"
        );

        // Request-shape control on a separate disposable object: the same exact
        // conditional header shape is accepted for root, so malformed signing
        // or a header fault cannot explain the denial above.
        let control_relative = format!(
            "data/index/state/if-match-{}.probe",
            random_hex::<8>("if-match probe")
        );
        let control_full = self.layouts[shard].full(&control_relative);
        let created = self.root_put(&control_full, b"d04-i if-match shape probe");
        assert_status(&created, 200, "root control object creation");
        let control_etag = self
            .root_etag(&control_full)
            .expect("root control object ETag");
        let replaced = self.http.request(
            &self.root,
            "PUT",
            &format!("/{}/{}", self.bucket, encode_key(&control_full)),
            &[("If-Match", format!("\"{control_etag}\""))],
            Some(b"d04-i if-match shape probe replaced"),
        );
        assert_status(&replaced, 200, "root conditional replacement control");
        assert_eq!(
            self.root_get(&control_full).body,
            b"d04-i if-match shape probe replaced",
            "the request-shape control replaced its own disposable object"
        );
        assert_ne!(
            self.root_etag(&control_full),
            Some(control_etag),
            "the request-shape control changed its own ETag"
        );
    }

    /// A production `S3ObjectStore` scoped to one covered shard and explicitly
    /// qualified for conditional versioned updates.
    #[must_use]
    pub fn authority_store(&self, shard: usize) -> S3ObjectStore {
        assert!(shard < self.layouts.len(), "covered shard");
        S3ObjectStore::new(
            S3Config::new(
                self.http.endpoint().to_owned(),
                self.http.region().to_owned(),
                self.bucket.clone(),
                self.authority.access.clone(),
                self.authority.secret.clone(),
            )
            .with_capabilities(
                rustfs_reference_capabilities().with_conditional_versioned_update(true),
            )
            .with_timeouts(
                std::time::Duration::from_secs(3),
                std::time::Duration::from_secs(20),
            ),
        )
        .expect("valid scoped authority configuration")
    }

    /// A create-only immutable-data `S3ObjectStore` scoped to one covered
    /// shard. It is deliberately not qualified for conditional versioned
    /// updates, so it cannot be used as the publication authority.
    #[must_use]
    pub fn writer_store(&self, shard: usize) -> S3ObjectStore {
        assert!(shard < self.layouts.len(), "covered shard");
        S3ObjectStore::new(
            S3Config::new(
                self.http.endpoint().to_owned(),
                self.http.region().to_owned(),
                self.bucket.clone(),
                self.writer.access.clone(),
                self.writer.secret.clone(),
            )
            .with_capabilities(rustfs_reference_capabilities())
            .with_timeouts(
                std::time::Duration::from_secs(3),
                std::time::Duration::from_secs(20),
            ),
        )
        .expect("valid scoped writer configuration")
    }

    /// A create-only immutable-data `S3ObjectStore` bound to explicit scoped
    /// credentials for one covered shard (fixture negative/positive controls).
    #[must_use]
    pub fn writer_store_with(&self, credentials: &Creds, shard: usize) -> S3ObjectStore {
        assert!(shard < self.layouts.len(), "covered shard");
        S3ObjectStore::new(
            S3Config::new(
                self.http.endpoint().to_owned(),
                self.http.region().to_owned(),
                self.bucket.clone(),
                credentials.access.clone(),
                credentials.secret.clone(),
            )
            .with_capabilities(rustfs_reference_capabilities())
            .with_timeouts(
                std::time::Duration::from_secs(3),
                std::time::Duration::from_secs(20),
            ),
        )
        .expect("valid explicit scoped writer configuration")
    }

    /// One signed raw request using explicit scoped credentials against an
    /// exact full fixture key (no root credential is involved).
    #[must_use]
    pub fn request_as(&self, credentials: &Creds, method: &str, full_key: &str) -> RawResponse {
        self.http.request(
            credentials,
            method,
            &format!("/{}/{}", self.bucket, encode_key(full_key)),
            &[],
            None,
        )
    }

    /// A read-only `S3ObjectStore` scoped to one covered shard.
    #[must_use]
    pub fn reader_store(&self, shard: usize) -> S3ObjectStore {
        assert!(shard < self.layouts.len(), "covered shard");
        S3ObjectStore::new(
            S3Config::new(
                self.http.endpoint().to_owned(),
                self.http.region().to_owned(),
                self.bucket.clone(),
                self.reader.access.clone(),
                self.reader.secret.clone(),
            )
            .with_capabilities(rustfs_reference_capabilities())
            .with_timeouts(
                std::time::Duration::from_secs(3),
                std::time::Duration::from_secs(20),
            ),
        )
        .expect("valid scoped reader configuration")
    }

    /// Independent root listing of every object key in this owned bucket.
    #[must_use]
    pub fn list_keys(&self) -> Vec<String> {
        list_keys(&self.http, &self.root, &self.bucket)
    }

    /// Root observation of one exact full bucket key.
    #[must_use]
    pub fn root_get(&self, key: &str) -> RawResponse {
        self.http.request(
            &self.root,
            "GET",
            &format!("/{}/{}", self.bucket, encode_key(key)),
            &[],
            None,
        )
    }

    /// Root `ETag` observation of one exact full bucket key.
    #[must_use]
    pub fn root_etag(&self, key: &str) -> Option<String> {
        self.http
            .request(
                &self.root,
                "HEAD",
                &format!("/{}/{}", self.bucket, encode_key(key)),
                &[],
                None,
            )
            .etag()
    }

    /// Root write of an exact full bucket key (deliberate corruption fixtures).
    #[must_use]
    pub fn root_put(&self, key: &str, body: &[u8]) -> RawResponse {
        self.http.request(
            &self.root,
            "PUT",
            &format!("/{}/{}", self.bucket, encode_key(key)),
            &[],
            Some(body),
        )
    }

    /// Root deletion of an exact full bucket key (deliberate missing state).
    #[must_use]
    pub fn root_delete(&self, key: &str) -> RawResponse {
        self.http.request(
            &self.root,
            "DELETE",
            &format!("/{}/{}", self.bucket, encode_key(key)),
            &[],
            None,
        )
    }
}

fn list_keys(http: &Http, root: &Creds, bucket: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..100 {
        let mut query = String::from("?list-type=2&max-keys=1000");
        if let Some(token) = &token {
            query.push_str(&format!("&continuation-token={}", percent_encode(token)));
        }
        let Ok(response) = http.try_request(root, "GET", &format!("/{bucket}{query}"), &[], None)
        else {
            break;
        };
        if response.status != 200 {
            break;
        }
        let text = response.body_text();
        keys.extend(xml_element_values(&text, "Key"));
        match xml_element_values(&text, "NextContinuationToken")
            .into_iter()
            .next()
        {
            Some(next) if !next.is_empty() => token = Some(next),
            _ => break,
        }
    }
    keys
}

/// Extract one simple element's text from the provider's list response.
///
/// Only owned canonical keys are requested from the fixture; a provider error
/// or unexpected markup yields no key, and cleanup remains best effort.
fn xml_element_values(text: &str, element: &str) -> Vec<String> {
    let open = format!("<{element}>");
    let close = format!("</{element}>");
    let mut rest = text;
    let mut values = Vec::new();
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        values.push(after[..end].to_owned());
        rest = &after[end + close.len()..];
    }
    values
}
