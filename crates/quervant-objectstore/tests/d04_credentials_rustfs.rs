//! D04-B R1–R7: provider-enforced storage credential isolation on real RustFS.
//!
//! These tests are `#[ignore]`d by default and are selected explicitly by
//! `tests/rustfs/run-d04.sh` or an equivalent complete `QUERVANT_RUSTFS_*`
//! environment. A skipped default run is not provider evidence.
//!
//! Authorization probes that must remain untrusting of the cooperative
//! `ObjectStore` adapter are issued as signed raw S3 REST calls through
//! `curl --aws-sigv4`. Positive controls use the production `S3ObjectStore` and
//! `ConditionalObjectStore` paths with the scoped credentials.
//!
//! The ordinary `u01`/`u02` tests validate the generated policy documents
//! against an independent literal permission table. They are not provider
//! acceptance; provider acceptance is R1–R7 only.

#![cfg(feature = "s3")]

mod support;

use std::sync::Arc;
use std::time::Duration;

use md5::{Digest as _, Md5};
use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey, ObjectStore,
    ObjectStoreCapabilities, ObjectStoreError, S3Config, S3ObjectStore, TransferLimits,
    rustfs_reference_capabilities,
};
use serde_json::{Value, json};
use support::credentials::{
    Layout, Role, create_only_condition, exact_replace_condition, policy_document, policy_json,
};
use support::rustfs_fixture::{Creds, Fixture, RawResponse, encode_key, percent_encode};
use support::{Fault, Proxy, Rule};
use tokio::sync::Barrier;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

const REV_1: &[u8] = b"d04-b revision 000001";
const REV_2: &[u8] = b"d04-b revision 000002";
const REV_3: &[u8] = b"d04-b revision 000003";
const INTENT_1: &[u8] = b"d04-b intent record 000001";
const INTENT_2: &[u8] = b"d04-b intent record 000002";
const INTENT_RACE_A: &[u8] = b"d04-b competing intent A";
const INTENT_RACE_B: &[u8] = b"d04-b competing intent B";
const HISTORY_1: &[u8] = b"d04-b history record 000001";
const MANIFEST_1: &[u8] = b"d04-b manifest bytes 000001";
const SEGMENT_1: &[u8] = b"d04-b segment bytes 000001";
const STATE_1: &[u8] = b"d04-b state bytes 000001";
const SEGMENT_RACE_A: &[u8] = b"d04-b competing segment A";
const SEGMENT_RACE_B: &[u8] = b"d04-b competing segment B";
const FOREIGN_SENTINEL: &[u8] = b"d04-b foreign-shard sentinel";

/// The canonical digest used for fixture manifest/segment/state names.
fn fixture_digest(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

fn limits() -> TransferLimits {
    TransferLimits::new(64 * 1024)
}

fn qualified() -> ObjectStoreCapabilities {
    rustfs_reference_capabilities().with_conditional_versioned_update(true)
}

fn store(
    fixture: &Fixture,
    creds: &Creds,
    layout: &Layout,
    endpoint: &str,
    request_timeout: Duration,
) -> S3ObjectStore {
    S3ObjectStore::new(
        S3Config::new(
            endpoint.to_owned(),
            fixture.http.region().to_owned(),
            fixture.bucket.clone(),
            creds.access.clone(),
            creds.secret.clone(),
        )
        .with_prefix(layout.shard_root())
        .with_capabilities(qualified())
        .with_timeouts(Duration::from_secs(3), request_timeout),
    )
    .expect("valid scoped S3 configuration")
}

fn scoped(fixture: &Fixture, creds: &Creds, layout: &Layout) -> S3ObjectStore {
    store(
        fixture,
        creds,
        layout,
        fixture.http.endpoint(),
        Duration::from_secs(20),
    )
}

fn key(relative: &str) -> ObjectKey {
    ObjectKey::parse(relative.to_owned()).expect("canonical fixture key")
}

fn conditionals(
    if_match: Option<&str>,
    if_none_match: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut headers = Vec::new();
    if let Some(value) = if_match {
        headers.push(("If-Match", value.to_owned()));
    }
    if let Some(value) = if_none_match {
        headers.push(("If-None-Match", value.to_owned()));
    }
    headers
}

fn quoted(etag: &str) -> String {
    format!("\"{etag}\"")
}

fn assert_access_denied(response: &RawResponse, context: &str) {
    assert_eq!(
        response.status,
        403,
        "{context}: expected a provider authorization denial, got {} ({})",
        response.status,
        response.body_text()
    );
    assert_eq!(
        response.error_code().as_deref(),
        Some("AccessDenied"),
        "{context}: expected AccessDenied, got {}",
        response.body_text()
    );
}

fn assert_precondition_failed(response: &RawResponse, context: &str) {
    assert_eq!(
        response.status,
        412,
        "{context}: expected a provider precondition conflict, got {} ({})",
        response.status,
        response.body_text()
    );
    assert_eq!(
        response.error_code().as_deref(),
        Some("PreconditionFailed"),
        "{context}: expected PreconditionFailed, got {}",
        response.body_text()
    );
}

fn assert_non_bypass(response: &RawResponse, context: &str) {
    assert!(
        !(200..300).contains(&response.status),
        "{context}: expected a non-success response, got {} ({})",
        response.status,
        response.body_text()
    );
}

fn assert_batch_delete_denied(response: &RawResponse, key: &str, context: &str) {
    if response.status == 403 {
        assert_access_denied(response, context);
        return;
    }
    assert_eq!(
        response.status,
        200,
        "{context}: unexpected batch delete status {} ({})",
        response.status,
        response.body_text()
    );
    let text = response.body_text();
    let expected_key = format!("<Key>{key}</Key>");
    let mut named_denial = false;
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<Error>") {
        let after = &rest[start + "<Error>".len()..];
        let Some(end) = after.find("</Error>") else {
            break;
        };
        let block = &after[..end];
        if block.contains("AccessDenied") && block.contains(&expected_key) {
            named_denial = true;
            break;
        }
        rest = &after[end + "</Error>".len()..];
    }
    assert!(
        named_denial,
        "{context}: expected an AccessDenied error block naming the exact protected key {key}, got {text}"
    );
}

fn assert_bytes(fixture: &Fixture, full_key: &str, expected: &[u8], context: &str) {
    let response = fixture.root_get(full_key);
    assert_eq!(
        response.status,
        200,
        "{context}: root could not read the protected object ({})",
        response.body_text()
    );
    assert_eq!(
        response.body, expected,
        "{context}: authoritative bytes changed"
    );
}

fn assert_absent(fixture: &Fixture, full_key: &str, context: &str) {
    let response = fixture.root_get(full_key);
    assert_eq!(
        response.status,
        404,
        "{context}: expected the target to remain absent, got {} ({})",
        response.status,
        response.body_text()
    );
}

fn root_etag(fixture: &Fixture, full_key: &str, context: &str) -> String {
    fixture
        .root_etag(full_key)
        .unwrap_or_else(|| panic!("{context}: root HEAD returned no ETag"))
}

// ---------------------------------------------------------------------------
// u01/u02: fixture policy-shape oracle (ordinary, not provider acceptance)
// ---------------------------------------------------------------------------

fn shape_layout() -> Layout {
    Layout::new(
        "qvd04b-shape-fixture",
        "0123456789abcdef0123456789abcdef",
        "fedcba9876543210",
        "00000000",
    )
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            let mut sorted = serde_json::Map::new();
            for (name, value) in entries {
                sorted.insert(name.clone(), canonical(value));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

fn canonical_text(value: Option<&Value>) -> Option<String> {
    value.map(|value| canonical(value).to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct StatementShape {
    actions: Vec<String>,
    resources: Vec<String>,
    condition: Option<String>,
}

impl StatementShape {
    fn new(actions: &[&str], resources: Vec<String>, condition: Option<Value>) -> Self {
        let mut actions: Vec<String> = actions.iter().map(|action| (*action).to_owned()).collect();
        actions.sort();
        let mut resources = resources;
        resources.sort();
        Self {
            actions,
            resources,
            condition: canonical_text(condition.as_ref()),
        }
    }
}

fn actual_shapes(document: &Value) -> Vec<StatementShape> {
    let statements = document["Statement"]
        .as_array()
        .expect("policy document has a Statement array");
    let mut shapes: Vec<StatementShape> = statements
        .iter()
        .map(|statement| {
            let actions: Vec<String> = statement["Action"]
                .as_array()
                .expect("Action array")
                .iter()
                .map(|action| action.as_str().expect("action string").to_owned())
                .collect();
            let resources: Vec<String> = statement["Resource"]
                .as_array()
                .expect("Resource array")
                .iter()
                .map(|resource| resource.as_str().expect("resource string").to_owned())
                .collect();
            StatementShape {
                actions: {
                    let mut actions = actions;
                    actions.sort();
                    actions
                },
                resources: {
                    let mut resources = resources;
                    resources.sort();
                    resources
                },
                condition: canonical_text(statement.get("Condition")),
            }
        })
        .collect();
    shapes.sort();
    shapes
}

/// The literal, independently written permission table D04-B approves.
///
/// This is intentionally not derived from [`policy_document`]: the resource
/// strings come from the fixture's canonical addressing, while actions and
/// conditions are spelled out here so a drift in the builder is visible.
fn expected_shapes(layout: &Layout, role: Role) -> Vec<StatementShape> {
    let bucket = &layout.bucket;
    let root = layout.shard_root();
    let object = |suffix: &str| format!("arn:aws:s3:::{bucket}/{root}/{suffix}");
    let prefix = |suffix: &str| format!("arn:aws:s3:::{bucket}/{root}/{suffix}/*");
    let current = object("authority/CURRENT");
    let intents = prefix("authority/intents");
    let history = prefix("authority/history");
    let manifests = prefix("data/index/manifests");
    let segments = prefix("data/index/segments");
    let state = prefix("data/index/state");
    let create_only = Some(json!({
        "StringEquals": { "s3:if-none-match": "*" },
        "Null": { "s3:if-match": "true", "s3:x-amz-copy-source": "true" }
    }));
    let replace = Some(json!({
        "Null": {
            "s3:if-match": "false",
            "s3:if-none-match": "true",
            "s3:x-amz-copy-source": "true"
        }
    }));
    let mut shapes = match role {
        Role::Authority => vec![
            StatementShape::new(
                &["s3:GetObject"],
                vec![
                    current.clone(),
                    intents.clone(),
                    history.clone(),
                    manifests.clone(),
                    segments.clone(),
                    state.clone(),
                ],
                None,
            ),
            StatementShape::new(&["s3:PutObject"], vec![current.clone()], create_only),
            StatementShape::new(&["s3:PutObject"], vec![current], replace),
            StatementShape::new(
                &["s3:PutObject"],
                vec![intents, history],
                Some(json!({
                    "StringEquals": { "s3:if-none-match": "*" },
                    "Null": { "s3:if-match": "true", "s3:x-amz-copy-source": "true" }
                })),
            ),
        ],
        Role::Writer => vec![
            StatementShape::new(
                &["s3:GetObject"],
                vec![current, manifests.clone(), segments.clone(), state.clone()],
                None,
            ),
            StatementShape::new(
                &["s3:PutObject"],
                vec![manifests, segments, state],
                Some(json!({
                    "StringEquals": { "s3:if-none-match": "*" },
                    "Null": { "s3:if-match": "true", "s3:x-amz-copy-source": "true" }
                })),
            ),
        ],
        Role::Reader => vec![StatementShape::new(
            &["s3:GetObject"],
            vec![current, manifests, segments, state],
            None,
        )],
    };
    shapes.sort();
    shapes
}

#[test]
fn u01_generated_policies_match_expected_permission_table() {
    let layout = shape_layout();
    for role in Role::ALL {
        let text = policy_json(&layout, role);
        let document: Value = serde_json::from_str(&text).expect("generated policy is valid JSON");
        assert_eq!(
            document["Version"],
            "2012-10-17",
            "{}: IAM policy version must be pinned",
            role.label()
        );
        let actual = actual_shapes(&document);
        let expected = expected_shapes(&layout, role);
        assert_eq!(
            actual,
            expected,
            "{}: generated policy drifted from the approved literal permission table",
            role.label()
        );
    }
}

#[test]
fn u02_generated_policies_reject_over_broad_or_bypass_grants() {
    let layout = shape_layout();
    let bucket_wide = format!("arn:aws:s3:::{}/*", layout.bucket);
    let shard_wide = format!("arn:aws:s3:::{}/{}/*", layout.bucket, layout.shard_root());
    let allowed_actions = ["s3:GetObject", "s3:PutObject"];
    let forbidden_actions = [
        "s3:DeleteObject",
        "s3:DeleteObjectVersion",
        "s3:DeleteObjects",
        "s3:ListBucket",
        "s3:ListAllMyBuckets",
        "s3:CreateBucket",
        "s3:DeleteBucket",
        "s3:PutBucketPolicy",
        "s3:DeleteBucketPolicy",
        "s3:PutBucketVersioning",
        "s3:PutLifecycleConfiguration",
        "s3:PutObjectAcl",
        "s3:PutObjectTagging",
        "s3:AbortMultipartUpload",
        "s3:ListMultipartUploadParts",
        "s3:*",
        "admin:*",
        "sts:AssumeRole",
    ];
    for role in Role::ALL {
        let document = policy_document(&layout, role);
        let statements = document["Statement"].as_array().expect("Statement array");
        assert!(!statements.is_empty());
        for statement in statements {
            assert_eq!(statement["Effect"], "Allow");
            for field in statement.as_object().expect("statement object").keys() {
                assert!(
                    matches!(
                        field.as_str(),
                        "Effect" | "Action" | "Resource" | "Condition"
                    ),
                    "{}: unexpected statement field {field}",
                    role.label()
                );
            }
            let actions: Vec<&str> = statement["Action"]
                .as_array()
                .expect("Action array")
                .iter()
                .map(|action| action.as_str().expect("action string"))
                .collect();
            for action in &actions {
                assert!(
                    allowed_actions.contains(action),
                    "{}: unexpected action {action}",
                    role.label()
                );
                assert!(!forbidden_actions.contains(action));
                assert!(!action.starts_with("admin:"));
                assert!(!action.starts_with("iam:"));
                assert!(!action.starts_with("sts:"));
            }
            let resources: Vec<&str> = statement["Resource"]
                .as_array()
                .expect("Resource array")
                .iter()
                .map(|resource| resource.as_str().expect("resource string"))
                .collect();
            for resource in &resources {
                assert!(
                    resource.starts_with(&format!(
                        "arn:aws:s3:::{}/{}",
                        layout.bucket,
                        layout.shard_root()
                    )),
                    "{}: resource {resource} escapes the primary shard",
                    role.label()
                );
                assert_ne!(
                    *resource,
                    bucket_wide,
                    "{}: bucket-wide resource",
                    role.label()
                );
                assert_ne!(
                    *resource,
                    shard_wide,
                    "{}: whole-shard resource",
                    role.label()
                );
                assert!(!resource.contains(".."));
                assert!(!resource.contains("//"));
            }
            if actions.contains(&"s3:PutObject") {
                let condition = statement
                    .get("Condition")
                    .expect("every permitted PutObject is conditioned");
                assert_eq!(
                    condition["Null"]["s3:x-amz-copy-source"],
                    "true",
                    "{}: copy-source must be forbidden",
                    role.label()
                );
                let is_create = canonical(condition) == canonical(&create_only_condition());
                let is_replace = canonical(condition) == canonical(&exact_replace_condition());
                assert!(
                    is_create || is_replace,
                    "{}: unexpected PutObject condition {condition}",
                    role.label()
                );
                if is_replace {
                    assert_eq!(
                        resources,
                        vec![
                            format!(
                                "arn:aws:s3:::{}/{}/authority/CURRENT",
                                layout.bucket,
                                layout.shard_root()
                            )
                            .as_str()
                        ],
                        "{}: exact-token replacement must be CURRENT-only",
                        role.label()
                    );
                }
            } else {
                assert!(
                    statement.get("Condition").is_none(),
                    "{}: read statements must be unconditional",
                    role.label()
                );
            }
        }
        if role != Role::Authority {
            for statement in statements {
                for resource in statement["Resource"].as_array().expect("Resource array") {
                    let resource = resource.as_str().expect("resource string");
                    assert!(
                        !resource.contains("/authority/intents")
                            && !resource.contains("/authority/history"),
                        "{}: application principals must not read authority metadata",
                        role.label()
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// R1 — only Authority conditionally creates/CASes CURRENT; nobody deletes it
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r01_authority_pointer_and_absence() {
    let fixture = Fixture::provision("r01");
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);
    let writer = scoped(&fixture, &fixture.writer, &fixture.layout);
    let reader = scoped(&fixture, &fixture.reader, &fixture.layout);

    let current_rel = fixture.layout.rel_current();
    let current_full = fixture.layout.full(&current_rel);
    let current = key(&current_rel);

    // I5 positive: a genuinely absent permitted pointer is a definitive
    // NotFound, not a transport/authorization failure.
    assert!(matches!(
        authority
            .read_versioned(&current, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    assert!(matches!(
        reader.get(&current, None, &limits()).await.unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    let absent = fixture.object(&fixture.reader, "GET", &current_full, &[], None);
    assert_eq!(absent.status, 404);
    assert_eq!(absent.error_code().as_deref(), Some("NoSuchKey"));

    // I1 negative: an Authority CopyObject cannot create the absent pointer.
    // The copy source is an existing data object the Authority can read, so a
    // source denial cannot masquerade as destination enforcement.
    let copy_source_rel = fixture.layout.rel_segment(&fixture_digest(0xc1));
    let copy_source_full = fixture.layout.full(&copy_source_rel);
    let copy_source_body = b"d04-b r1 authority copy source";
    let source_put = fixture.object(
        &fixture.root,
        "PUT",
        &copy_source_full,
        &[],
        Some(copy_source_body),
    );
    assert_eq!(
        source_put.status,
        200,
        "root must create the R1 copy source: {}",
        source_put.body_text()
    );
    let source_read = fixture.object(&fixture.authority, "GET", &copy_source_full, &[], None);
    assert_eq!(
        source_read.status,
        200,
        "Authority must be able to read the copy source: {}",
        source_read.body_text()
    );
    assert_eq!(source_read.body, copy_source_body);
    let copy = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &[
            (
                "x-amz-copy-source",
                format!("/{}/{}", fixture.bucket, encode_key(&copy_source_full)),
            ),
            ("If-None-Match", "*".to_owned()),
        ],
        None,
    );
    assert_access_denied(&copy, "R1 Authority copy to absent CURRENT");
    assert_absent(
        &fixture,
        &current_full,
        "R1 Authority copy to absent CURRENT",
    );

    // I1 negative: node credentials cannot pre-occupy an absent CURRENT
    // before Authority initializes it.
    for (role, creds) in [("writer", &fixture.writer), ("reader", &fixture.reader)] {
        let response = fixture.object(
            creds,
            "PUT",
            &current_full,
            &conditionals(None, Some("*")),
            Some(REV_1),
        );
        assert_access_denied(
            &response,
            &format!("R1 {role} absent pointer pre-occupation"),
        );
        assert_absent(&fixture, &current_full, "R1 absent pointer pre-occupation");
    }

    // I1 positive: strict create, coherent bytes/token, exact-token CAS.
    authority
        .create_if_absent(&current, &ContentDescriptor::of(REV_1), REV_1, &limits())
        .await
        .expect("Authority must strictly create CURRENT");
    let observed = authority
        .read_versioned(&current, &limits())
        .await
        .expect("Authority must read CURRENT");
    assert_eq!(observed.bytes, REV_1);
    let repeated = authority
        .read_versioned(&current, &limits())
        .await
        .expect("Authority must re-read CURRENT");
    assert_eq!(repeated.version, observed.version);
    assert_eq!(repeated.bytes, REV_1);
    authority
        .compare_and_swap(
            &current,
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limits(),
        )
        .await
        .expect("Authority must perform an exact-token CAS");
    assert_bytes(&fixture, &current_full, REV_2, "R1 Authority CAS");
    let baseline_etag = root_etag(&fixture, &current_full, "R1 Authority CAS");

    // Positive controls: node credentials may read the pointer.
    assert_eq!(writer.get(&current, None, &limits()).await.unwrap(), REV_2);
    assert_eq!(reader.get(&current, None, &limits()).await.unwrap(), REV_2);

    // I1 negative: node principals cannot conditionally create, replace or
    // unconditionally write CURRENT.
    for (role, creds) in [("writer", &fixture.writer), ("reader", &fixture.reader)] {
        for (label, headers) in [
            ("strict create", conditionals(None, Some("*"))),
            (
                "if-match replacement",
                conditionals(Some(&quoted(&baseline_etag)), None),
            ),
            ("unconditional", conditionals(None, None)),
        ] {
            let response = fixture.object(creds, "PUT", &current_full, &headers, Some(REV_3));
            assert_access_denied(&response, &format!("R1 {role} {label} pointer PUT"));
            assert_bytes(&fixture, &current_full, REV_2, "R1 after node pointer PUT");
            assert_eq!(
                root_etag(&fixture, &current_full, "R1 after node pointer PUT"),
                baseline_etag
            );
        }
    }

    // I1 negative: Authority cannot unconditionally write or send both
    // conditional headers.
    for (label, headers) in [
        ("unconditional", conditionals(None, None)),
        (
            "conflicting conditionals",
            conditionals(Some(&quoted(&baseline_etag)), Some("*")),
        ),
    ] {
        let response = fixture.object(
            &fixture.authority,
            "PUT",
            &current_full,
            &headers,
            Some(REV_3),
        );
        assert_access_denied(&response, &format!("R1 Authority {label} pointer PUT"));
        assert_bytes(
            &fixture,
            &current_full,
            REV_2,
            "R1 after Authority pointer PUT",
        );
        assert_eq!(
            root_etag(&fixture, &current_full, "R1 after Authority pointer PUT"),
            baseline_etag
        );
    }

    // I1 negative: no application principal can delete CURRENT.
    for (role, creds) in [
        ("authority", &fixture.authority),
        ("writer", &fixture.writer),
        ("reader", &fixture.reader),
    ] {
        let response = fixture.object(creds, "DELETE", &current_full, &[], None);
        assert_access_denied(&response, &format!("R1 {role} pointer DELETE"));
        assert_bytes(&fixture, &current_full, REV_2, "R1 after pointer DELETE");
        assert_eq!(
            root_etag(&fixture, &current_full, "R1 after pointer DELETE"),
            baseline_etag
        );
    }

    // A permitted conditional request on the existing pointer is a provider
    // precondition conflict (412), not an IAM denial.
    let conflict = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &conditionals(None, Some("*")),
        Some(REV_3),
    );
    assert_precondition_failed(&conflict, "R1 repeated strict pointer create");
    assert_bytes(
        &fixture,
        &current_full,
        REV_2,
        "R1 after repeated strict create",
    );

    // I1 negative: an alternate multipart create/replace path cannot bypass
    // the approved exact-token CAS on CURRENT.
    let old_token = quoted(&baseline_etag);
    let initiation = multipart_initiate(
        &fixture,
        &fixture.authority,
        &current_full,
        &conditionals(Some(&old_token), None),
    );
    if initiation.status == 403 {
        // Fail-closed branch: the provider denies the upload at initiation,
        // so the pointer must remain byte-for-byte and version-for-version
        // unchanged.
        assert_access_denied(
            &initiation,
            "R1 Authority multipart CURRENT initiation with If-Match",
        );
        assert_bytes(
            &fixture,
            &current_full,
            REV_2,
            "R1 denied multipart CURRENT initiation",
        );
        assert_eq!(
            root_etag(
                &fixture,
                &current_full,
                "R1 denied multipart CURRENT initiation",
            ),
            baseline_etag
        );
    } else {
        assert_eq!(
            initiation.status,
            200,
            "R1 Authority multipart CURRENT initiation: {} ({})",
            initiation.status,
            initiation.body_text()
        );
        let upload = upload_id(&initiation);
        let part = multipart_upload_part(
            &fixture,
            &fixture.authority,
            &current_full,
            &upload,
            b"d04-b current multipart part",
            &conditionals(Some(&old_token), None),
        );
        assert_eq!(
            part.status,
            200,
            "R1 Authority multipart CURRENT part upload: {} ({})",
            part.status,
            part.body_text()
        );
        let part_etag = part.etag().expect("CURRENT multipart part ETag");

        // Move CURRENT through the approved adapter CAS while the upload is
        // outstanding, so the old If-Match token is genuinely stale.
        let before_cas = authority
            .read_versioned(&current, &limits())
            .await
            .expect("Authority must read CURRENT before the multipart race");
        assert_eq!(before_cas.bytes, REV_2);
        authority
            .compare_and_swap(
                &current,
                &before_cas.version,
                &ContentDescriptor::of(REV_3),
                REV_3,
                &limits(),
            )
            .await
            .expect("Authority must CAS CURRENT during the multipart race");
        let advanced_etag = root_etag(
            &fixture,
            &current_full,
            "R1 CURRENT advanced during multipart race",
        );
        assert_ne!(advanced_etag, baseline_etag);

        let stale = multipart_complete(
            &fixture,
            &fixture.authority,
            &current_full,
            &upload,
            &part_etag,
            &conditionals(Some(&old_token), None),
        );
        assert_precondition_failed(&stale, "R1 stale multipart CURRENT completion");
        assert_bytes(
            &fixture,
            &current_full,
            REV_3,
            "R1 stale multipart CURRENT completion",
        );
        assert_eq!(
            root_etag(
                &fixture,
                &current_full,
                "R1 stale multipart CURRENT completion",
            ),
            advanced_etag
        );
        assert_upload_aborted(&fixture, &current_full, &upload, "R1 stale CURRENT upload");

        // A fresh upload against the new matching token must still be denied
        // when completion omits If-Match.
        let matching_token = quoted(&advanced_etag);
        let second = multipart_initiate(
            &fixture,
            &fixture.authority,
            &current_full,
            &conditionals(Some(&matching_token), None),
        );
        assert_eq!(
            second.status,
            200,
            "R1 Authority multipart CURRENT re-initiation: {} ({})",
            second.status,
            second.body_text()
        );
        let second_upload = upload_id(&second);
        let second_part = multipart_upload_part(
            &fixture,
            &fixture.authority,
            &current_full,
            &second_upload,
            b"d04-b current multipart part 2",
            &conditionals(Some(&matching_token), None),
        );
        assert_eq!(
            second_part.status,
            200,
            "R1 Authority multipart CURRENT second part: {} ({})",
            second_part.status,
            second_part.body_text()
        );
        let second_part_etag = second_part.etag().expect("second CURRENT part ETag");
        let unconditional = multipart_complete(
            &fixture,
            &fixture.authority,
            &current_full,
            &second_upload,
            &second_part_etag,
            &[],
        );
        assert_access_denied(
            &unconditional,
            "R1 unconditional multipart CURRENT completion",
        );
        assert_bytes(
            &fixture,
            &current_full,
            REV_3,
            "R1 unconditional multipart CURRENT completion",
        );
        assert_eq!(
            root_etag(
                &fixture,
                &current_full,
                "R1 unconditional multipart CURRENT completion",
            ),
            advanced_etag
        );
        assert_upload_aborted(
            &fixture,
            &current_full,
            &second_upload,
            "R1 unconditional CURRENT upload",
        );
    }
}

// ---------------------------------------------------------------------------
// R2 — Authority-only immutable intent/history metadata
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r02_authority_immutable_metadata() {
    let fixture = Fixture::provision("r02");
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);

    let intent_rel = fixture
        .layout
        .rel_intent(1, 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
    let history_rel = fixture.layout.rel_history(1);
    let intent_full = fixture.layout.full(&intent_rel);
    let history_full = fixture.layout.full(&history_rel);
    let intent = key(&intent_rel);
    let history = key(&history_rel);

    // I2 negative: node principals cannot create the still-absent authority
    // metadata keys. Each denial is followed by root-confirmed absence of the
    // exact key, not a different sibling or alternate encoding.
    for (role, creds) in [("writer", &fixture.writer), ("reader", &fixture.reader)] {
        for (label, full_key) in [("intent", &intent_full), ("history", &history_full)] {
            let response = fixture.object(
                creds,
                "PUT",
                full_key,
                &conditionals(None, Some("*")),
                Some(INTENT_1),
            );
            assert_access_denied(
                &response,
                &format!("R2 {role} absent {label} strict create"),
            );
            assert_absent(
                &fixture,
                full_key,
                &format!("R2 {role} absent {label} strict create"),
            );
        }
    }

    // I2 negative: an Authority CopyObject cannot create either absent
    // metadata class. The copy source is an existing data object readable by
    // Authority, so a source denial cannot mask destination enforcement.
    let copy_source_rel = fixture.layout.rel_segment(&fixture_digest(0xc2));
    let copy_source_full = fixture.layout.full(&copy_source_rel);
    let copy_source_body = b"d04-b r2 authority copy source";
    let source_put = fixture.object(
        &fixture.root,
        "PUT",
        &copy_source_full,
        &[],
        Some(copy_source_body),
    );
    assert_eq!(
        source_put.status,
        200,
        "root must create the R2 copy source: {}",
        source_put.body_text()
    );
    let source_read = fixture.object(&fixture.authority, "GET", &copy_source_full, &[], None);
    assert_eq!(
        source_read.status,
        200,
        "Authority must be able to read the R2 copy source: {}",
        source_read.body_text()
    );
    assert_eq!(source_read.body, copy_source_body);
    let copy_source_header = format!("/{}/{}", fixture.bucket, encode_key(&copy_source_full));
    for (label, full_key) in [("intent", &intent_full), ("history", &history_full)] {
        let copy = fixture.object(
            &fixture.authority,
            "PUT",
            full_key,
            &[
                ("x-amz-copy-source", copy_source_header.clone()),
                ("If-None-Match", "*".to_owned()),
            ],
            None,
        );
        assert_access_denied(&copy, &format!("R2 Authority absent {label} copy"));
        assert_absent(
            &fixture,
            full_key,
            &format!("R2 Authority absent {label} copy"),
        );
    }

    // I2 positive: Authority strictly creates and re-reads immutable metadata.
    authority
        .create_if_absent(
            &intent,
            &ContentDescriptor::of(INTENT_1),
            INTENT_1,
            &limits(),
        )
        .await
        .expect("Authority must create the publication intent");
    authority
        .create_if_absent(
            &history,
            &ContentDescriptor::of(HISTORY_1),
            HISTORY_1,
            &limits(),
        )
        .await
        .expect("Authority must create the history record");
    assert_eq!(
        authority
            .read_versioned(&intent, &limits())
            .await
            .unwrap()
            .bytes,
        INTENT_1
    );
    assert_eq!(
        authority
            .read_versioned(&history, &limits())
            .await
            .unwrap()
            .bytes,
        HISTORY_1
    );
    assert_bytes(&fixture, &intent_full, INTENT_1, "R2 intent create");
    assert_bytes(&fixture, &history_full, HISTORY_1, "R2 history create");
    let intent_etag = root_etag(&fixture, &intent_full, "R2 intent create");
    let history_etag = root_etag(&fixture, &history_full, "R2 history create");

    // I2 negative: node principals cannot read or write authority metadata.
    for (role, creds) in [("writer", &fixture.writer), ("reader", &fixture.reader)] {
        for (label, full_key) in [("intent", &intent_full), ("history", &history_full)] {
            let response = fixture.object(creds, "GET", full_key, &[], None);
            assert_access_denied(&response, &format!("R2 {role} {label} read"));
        }
        for (label, full_key) in [("intent", &intent_full), ("history", &history_full)] {
            for (form, headers) in [
                ("strict create", conditionals(None, Some("*"))),
                ("if-match", conditionals(Some(&quoted(&intent_etag)), None)),
                ("unconditional", conditionals(None, None)),
            ] {
                let response = fixture.object(creds, "PUT", full_key, &headers, Some(INTENT_2));
                assert_access_denied(&response, &format!("R2 {role} {label} {form} PUT"));
                assert_bytes(&fixture, &intent_full, INTENT_1, "R2 after node intent PUT");
                assert_bytes(
                    &fixture,
                    &history_full,
                    HISTORY_1,
                    "R2 after node history PUT",
                );
            }
            let response = fixture.object(creds, "DELETE", full_key, &[], None);
            assert_access_denied(&response, &format!("R2 {role} {label} DELETE"));
            assert_bytes(
                &fixture,
                &intent_full,
                INTENT_1,
                "R2 after node intent DELETE",
            );
            assert_bytes(
                &fixture,
                &history_full,
                HISTORY_1,
                "R2 after node history DELETE",
            );
        }
    }

    // I2 negative: Authority cannot overwrite or delete an existing immutable
    // record. A repeated strict create is a provider precondition conflict.
    for (label, full_key) in [("intent", &intent_full), ("history", &history_full)] {
        for (form, headers) in [
            ("if-match", conditionals(Some(&quoted(&intent_etag)), None)),
            ("unconditional", conditionals(None, None)),
        ] {
            let response = fixture.object(
                &fixture.authority,
                "PUT",
                full_key,
                &headers,
                Some(INTENT_2),
            );
            assert_access_denied(&response, &format!("R2 Authority {label} {form} PUT"));
        }
        let repeated = fixture.object(
            &fixture.authority,
            "PUT",
            full_key,
            &conditionals(None, Some("*")),
            Some(INTENT_2),
        );
        assert_precondition_failed(&repeated, &format!("R2 Authority {label} repeated create"));
        let deleted = fixture.object(&fixture.authority, "DELETE", full_key, &[], None);
        assert_access_denied(&deleted, &format!("R2 Authority {label} DELETE"));
    }
    assert_bytes(
        &fixture,
        &intent_full,
        INTENT_1,
        "R2 after Authority mutations",
    );
    assert_bytes(
        &fixture,
        &history_full,
        HISTORY_1,
        "R2 after Authority mutations",
    );
    assert_eq!(
        root_etag(&fixture, &intent_full, "R2 after Authority mutations"),
        intent_etag
    );
    assert_eq!(
        root_etag(&fixture, &history_full, "R2 after Authority mutations"),
        history_etag
    );

    // I2 positive: repeated strict create through the adapter is a definitive
    // Conflict, not a silent success.
    assert!(matches!(
        authority
            .create_if_absent(
                &intent,
                &ContentDescriptor::of(INTENT_2),
                INTENT_2,
                &limits()
            )
            .await
            .unwrap_err(),
        ConditionalWriteError::Conflict
    ));

    // Competing Authority strict creates for one fresh metadata identity: one
    // winner, one definitive conflict, and the winner's bytes unchanged.
    let race_rel = fixture
        .layout
        .rel_intent(2, 0x0011_2233_4455_6677_8899_aabb_ccdd_ee01);
    let race_full = fixture.layout.full(&race_rel);
    let race_key = key(&race_rel);
    let left_store = scoped(&fixture, &fixture.authority, &fixture.layout);
    let right_store = scoped(&fixture, &fixture.authority, &fixture.layout);
    let barrier = Arc::new(Barrier::new(3));
    let left = {
        let barrier = Arc::clone(&barrier);
        let key = race_key.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            left_store
                .create_if_absent(
                    &key,
                    &ContentDescriptor::of(INTENT_RACE_A),
                    INTENT_RACE_A,
                    &limits(),
                )
                .await
        })
    };
    let right = {
        let barrier = Arc::clone(&barrier);
        let key = race_key.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            right_store
                .create_if_absent(
                    &key,
                    &ContentDescriptor::of(INTENT_RACE_B),
                    INTENT_RACE_B,
                    &limits(),
                )
                .await
        })
    };
    barrier.wait().await;
    let (left, right) = tokio::join!(left, right);
    let left = left.expect("left intent contender joined");
    let right = right.expect("right intent contender joined");
    let winner = match (&left, &right) {
        (Ok(()), Err(ConditionalWriteError::Conflict)) => INTENT_RACE_A,
        (Err(ConditionalWriteError::Conflict), Ok(())) => INTENT_RACE_B,
        _ => panic!(
            "competing metadata creates require exactly one winner and one conflict, got {left:?} / {right:?}"
        ),
    };
    assert_bytes(
        &fixture,
        &race_full,
        winner,
        "R2 competing metadata creates",
    );

    // I2 negative: Authority CopyObject cannot create or replace immutable
    // metadata, because every permitted put forbids a copy source.
    let copy = fixture.object(
        &fixture.authority,
        "PUT",
        &history_full,
        &[
            (
                "x-amz-copy-source",
                format!("/{}/{}", fixture.bucket, encode_key(&intent_full)),
            ),
            ("If-None-Match", "*".to_owned()),
        ],
        None,
    );
    assert_access_denied(&copy, "R2 Authority metadata copy");
    assert_bytes(
        &fixture,
        &history_full,
        HISTORY_1,
        "R2 Authority metadata copy",
    );

    // I2 negative: a preconditioned multipart session cannot replace an
    // existing intent record. The provider evaluates If-None-Match at
    // initiation when the name is already occupied, so no session is created.
    let init = multipart_initiate(
        &fixture,
        &fixture.authority,
        &intent_full,
        &conditionals(None, Some("*")),
    );
    assert_precondition_failed(&init, "R2 metadata multipart overwrite");
    assert_bytes(
        &fixture,
        &intent_full,
        INTENT_1,
        "R2 metadata multipart overwrite",
    );

    // I2 negative: an Authority multipart upload that starts while the
    // metadata name is absent cannot complete after the name becomes
    // occupied. The exact destination bytes and ETag remain the root sentinel.
    for (label, full_key, sentinel) in [
        (
            "intent",
            fixture.layout.full(
                &fixture
                    .layout
                    .rel_intent(3, 0x0011_2233_4455_6677_8899_aabb_ccdd_ee02),
            ),
            b"d04-b r2 occupied intent sentinel".as_slice(),
        ),
        (
            "history",
            fixture.layout.full(&fixture.layout.rel_history(3)),
            b"d04-b r2 occupied history sentinel".as_slice(),
        ),
    ] {
        let init = multipart_initiate(
            &fixture,
            &fixture.authority,
            &full_key,
            &conditionals(None, Some("*")),
        );
        assert_eq!(
            init.status,
            200,
            "R2 {label} multipart initiation: {} ({})",
            init.status,
            init.body_text()
        );
        let upload = upload_id(&init);
        let part = multipart_upload_part(
            &fixture,
            &fixture.authority,
            &full_key,
            &upload,
            b"d04-b r2 metadata multipart part",
            &conditionals(None, Some("*")),
        );
        assert_eq!(
            part.status,
            200,
            "R2 {label} multipart part upload: {} ({})",
            part.status,
            part.body_text()
        );
        let part_etag = part.etag().expect("metadata part ETag");
        let root_put = fixture.object(&fixture.root, "PUT", &full_key, &[], Some(sentinel));
        assert_eq!(
            root_put.status,
            200,
            "root must occupy the R2 {label} destination: {}",
            root_put.body_text()
        );
        let sentinel_etag = root_etag(&fixture, &full_key, "R2 occupied metadata sentinel");
        let completion = multipart_complete(
            &fixture,
            &fixture.authority,
            &full_key,
            &upload,
            &part_etag,
            &conditionals(None, Some("*")),
        );
        assert_precondition_failed(
            &completion,
            &format!("R2 {label} multipart completion after occupation"),
        );
        assert_bytes(
            &fixture,
            &full_key,
            sentinel,
            &format!("R2 {label} multipart completion after occupation"),
        );
        assert_eq!(
            root_etag(
                &fixture,
                &full_key,
                "R2 occupied metadata multipart completion",
            ),
            sentinel_etag,
            "R2 {label}: occupied metadata version changed"
        );
        assert_upload_aborted(
            &fixture,
            &full_key,
            &upload,
            &format!("R2 {label} occupied metadata upload"),
        );
    }

    // I2 negative: a successfully initiated multipart upload cannot complete
    // without the create-only condition, and the destination stays absent.
    for (label, full_key) in [
        (
            "intent",
            fixture.layout.full(
                &fixture
                    .layout
                    .rel_intent(4, 0x0011_2233_4455_6677_8899_aabb_ccdd_ee03),
            ),
        ),
        (
            "history",
            fixture.layout.full(&fixture.layout.rel_history(4)),
        ),
    ] {
        let init = multipart_initiate(
            &fixture,
            &fixture.authority,
            &full_key,
            &conditionals(None, Some("*")),
        );
        assert_eq!(
            init.status,
            200,
            "R2 {label} unconditional multipart initiation: {} ({})",
            init.status,
            init.body_text()
        );
        let upload = upload_id(&init);
        let part = multipart_upload_part(
            &fixture,
            &fixture.authority,
            &full_key,
            &upload,
            b"d04-b r2 unconditional multipart part",
            &conditionals(None, Some("*")),
        );
        assert_eq!(
            part.status,
            200,
            "R2 {label} unconditional multipart part: {} ({})",
            part.status,
            part.body_text()
        );
        let part_etag = part.etag().expect("unconditional metadata part ETag");
        let completion = multipart_complete(
            &fixture,
            &fixture.authority,
            &full_key,
            &upload,
            &part_etag,
            &[],
        );
        assert_access_denied(
            &completion,
            &format!("R2 {label} unconditional multipart completion"),
        );
        assert_absent(
            &fixture,
            &full_key,
            &format!("R2 {label} unconditional multipart completion"),
        );
        assert_upload_aborted(
            &fixture,
            &full_key,
            &upload,
            &format!("R2 {label} unconditional metadata upload"),
        );
    }
}

// ---------------------------------------------------------------------------
// R3 — Writer-only create-only immutable data
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r03_writer_immutable_data() {
    let fixture = Fixture::provision("r03");
    let writer = scoped(&fixture, &fixture.writer, &fixture.layout);
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);
    let reader = scoped(&fixture, &fixture.reader, &fixture.layout);

    let manifest_rel = fixture.layout.rel_manifest(1, &fixture_digest(0x11));
    let segment_rel = fixture.layout.rel_segment(&fixture_digest(0x22));
    let state_rel = fixture.layout.rel_state(&fixture_digest(0x33));
    let manifest_full = fixture.layout.full(&manifest_rel);
    let segment_full = fixture.layout.full(&segment_rel);
    let state_full = fixture.layout.full(&state_rel);

    // I3 positive: Writer strictly creates all three immutable data classes.
    for (relative, body) in [
        (&manifest_rel, MANIFEST_1),
        (&segment_rel, SEGMENT_1),
        (&state_rel, STATE_1),
    ] {
        writer
            .create_if_absent(
                &key(relative),
                &ContentDescriptor::of(body),
                body,
                &limits(),
            )
            .await
            .unwrap_or_else(|error| panic!("Writer must create {relative}: {error:?}"));
    }
    assert_bytes(&fixture, &manifest_full, MANIFEST_1, "R3 manifest create");
    assert_bytes(&fixture, &segment_full, SEGMENT_1, "R3 segment create");
    assert_bytes(&fixture, &state_full, STATE_1, "R3 state create");
    let segment_etag = root_etag(&fixture, &segment_full, "R3 segment create");

    // Positive controls: all three principals read immutable data.
    for (role, store) in [
        ("authority", &authority),
        ("writer", &writer),
        ("reader", &reader),
    ] {
        assert_eq!(
            store
                .get(&key(&segment_rel), None, &limits())
                .await
                .unwrap_or_else(|error| panic!("{role} must read immutable data: {error:?}")),
            SEGMENT_1
        );
    }

    // I3 negative: only Writer may create immutable data.
    for (role, creds) in [
        ("authority", &fixture.authority),
        ("reader", &fixture.reader),
    ] {
        let response = fixture.object(
            creds,
            "PUT",
            &fixture
                .layout
                .full(&fixture.layout.rel_segment(&fixture_digest(0x44))),
            &conditionals(None, Some("*")),
            Some(SEGMENT_RACE_A),
        );
        assert_access_denied(&response, &format!("R3 {role} segment create"));
        assert_absent(
            &fixture,
            &fixture
                .layout
                .full(&fixture.layout.rel_segment(&fixture_digest(0x44))),
            "R3 non-writer segment create",
        );
    }

    // I3 negative: Writer cannot replace unconditionally, replace by ETag,
    // delete, or overwrite any existing immutable object.
    for (label, full_key, expected, etag) in [
        (
            "manifest",
            &manifest_full,
            MANIFEST_1,
            root_etag(&fixture, &manifest_full, "R3 manifest create"),
        ),
        ("segment", &segment_full, SEGMENT_1, segment_etag.clone()),
        (
            "state",
            &state_full,
            STATE_1,
            root_etag(&fixture, &state_full, "R3 state create"),
        ),
    ] {
        for (form, headers) in [
            ("if-match", conditionals(Some(&quoted(&etag)), None)),
            ("unconditional", conditionals(None, None)),
            ("strict create", conditionals(None, Some("*"))),
        ] {
            let response = fixture.object(
                &fixture.writer,
                "PUT",
                full_key,
                &headers,
                Some(SEGMENT_RACE_B),
            );
            if form == "strict create" {
                assert_precondition_failed(&response, &format!("R3 {label} repeated create"));
            } else {
                assert_access_denied(&response, &format!("R3 Writer {label} {form} PUT"));
            }
            assert_bytes(&fixture, full_key, expected, "R3 after Writer data PUT");
            assert_eq!(
                root_etag(&fixture, full_key, "R3 after Writer data PUT"),
                etag
            );
        }
        let response = fixture.object(&fixture.writer, "DELETE", full_key, &[], None);
        assert_access_denied(&response, &format!("R3 Writer {label} DELETE"));
        assert_bytes(&fixture, full_key, expected, "R3 after Writer data DELETE");
    }

    // I3 negative: an unconditional create-only write to an absent key is also
    // denied, and the target stays absent.
    let absent_rel = fixture.layout.rel_segment(&fixture_digest(0x55));
    let absent_full = fixture.layout.full(&absent_rel);
    let response = fixture.object(
        &fixture.writer,
        "PUT",
        &absent_full,
        &conditionals(None, None),
        Some(SEGMENT_RACE_B),
    );
    assert_access_denied(&response, "R3 Writer unconditional absent create");
    assert_absent(&fixture, &absent_full, "R3 unconditional absent create");

    // Adapter-level repeated strict create is a definitive conflict.
    assert!(matches!(
        writer
            .create_if_absent(
                &key(&segment_rel),
                &ContentDescriptor::of(SEGMENT_RACE_B),
                SEGMENT_RACE_B,
                &limits()
            )
            .await
            .unwrap_err(),
        ConditionalWriteError::Conflict
    ));

    // Competing Writer strict creates: one winner, one conflict, exact bytes.
    let race_rel = fixture.layout.rel_segment(&fixture_digest(0x66));
    let race_full = fixture.layout.full(&race_rel);
    let race_key = key(&race_rel);
    let left_store = scoped(&fixture, &fixture.writer, &fixture.layout);
    let right_store = scoped(&fixture, &fixture.writer, &fixture.layout);
    let barrier = Arc::new(Barrier::new(3));
    let left = {
        let barrier = Arc::clone(&barrier);
        let key = race_key.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            left_store
                .create_if_absent(
                    &key,
                    &ContentDescriptor::of(SEGMENT_RACE_A),
                    SEGMENT_RACE_A,
                    &limits(),
                )
                .await
        })
    };
    let right = {
        let barrier = Arc::clone(&barrier);
        let key = race_key.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            right_store
                .create_if_absent(
                    &key,
                    &ContentDescriptor::of(SEGMENT_RACE_B),
                    SEGMENT_RACE_B,
                    &limits(),
                )
                .await
        })
    };
    barrier.wait().await;
    let (left, right) = tokio::join!(left, right);
    let left = left.expect("left data contender joined");
    let right = right.expect("right data contender joined");
    let winner = match (&left, &right) {
        (Ok(()), Err(ConditionalWriteError::Conflict)) => SEGMENT_RACE_A,
        (Err(ConditionalWriteError::Conflict), Ok(())) => SEGMENT_RACE_B,
        _ => panic!(
            "competing data creates require exactly one winner and one conflict, got {left:?} / {right:?}"
        ),
    };
    assert_bytes(&fixture, &race_full, winner, "R3 competing data creates");
}

// ---------------------------------------------------------------------------
// R4 — per-principal scope confinement, including listing
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r04_scope_isolation() {
    let fixture = Fixture::provision("r04");
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);
    let writer = scoped(&fixture, &fixture.writer, &fixture.layout);
    let reader = scoped(&fixture, &fixture.reader, &fixture.layout);

    let current_rel = fixture.layout.rel_current();
    let intent_rel = fixture
        .layout
        .rel_intent(1, 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
    let segment_rel = fixture.layout.rel_segment(&fixture_digest(0x77));

    authority
        .create_if_absent(
            &key(&current_rel),
            &ContentDescriptor::of(REV_1),
            REV_1,
            &limits(),
        )
        .await
        .expect("Authority creates CURRENT");
    authority
        .create_if_absent(
            &key(&intent_rel),
            &ContentDescriptor::of(INTENT_1),
            INTENT_1,
            &limits(),
        )
        .await
        .expect("Authority creates intent metadata");
    writer
        .create_if_absent(
            &key(&segment_rel),
            &ContentDescriptor::of(SEGMENT_1),
            SEGMENT_1,
            &limits(),
        )
        .await
        .expect("Writer creates immutable data");

    // Positive controls: each principal reaches its permitted keys.
    for (role, store, expected) in [
        ("authority-current", &authority, REV_1),
        ("writer-current", &writer, REV_1),
        ("reader-current", &reader, REV_1),
    ] {
        assert_eq!(
            store
                .get(&key(&current_rel), None, &limits())
                .await
                .unwrap(),
            expected,
            "{role} must read CURRENT"
        );
    }
    for (role, store) in [
        ("authority", &authority),
        ("writer", &writer),
        ("reader", &reader),
    ] {
        assert_eq!(
            store
                .get(&key(&segment_rel), None, &limits())
                .await
                .unwrap(),
            SEGMENT_1,
            "{role} must read immutable data"
        );
    }
    assert_eq!(
        authority
            .read_versioned(&key(&intent_rel), &limits())
            .await
            .unwrap()
            .bytes,
        INTENT_1
    );

    // Root-created sentinels in a sibling shard, a second cluster and a
    // second bucket prove cross-scope denial.
    let sibling_current = fixture.sibling.full(&fixture.sibling.rel_current());
    let sibling_segment = fixture
        .sibling
        .full(&fixture.sibling.rel_segment(&fixture_digest(0x88)));
    let foreign_current = fixture
        .foreign_cluster
        .full(&fixture.foreign_cluster.rel_current());
    let foreign_segment = fixture
        .foreign_cluster
        .full(&fixture.foreign_cluster.rel_segment(&fixture_digest(0x99)));
    let foreign_bucket_key = format!(
        "{}/authority/CURRENT",
        Layout::new(
            fixture.foreign_bucket.clone(),
            fixture.foreign_cluster.cluster.clone(),
            fixture.foreign_cluster.index.clone(),
            fixture.foreign_cluster.shard.clone(),
        )
        .shard_root()
    );

    for (full_key, body) in [
        (&sibling_current, FOREIGN_SENTINEL),
        (&sibling_segment, FOREIGN_SENTINEL),
        (&foreign_current, FOREIGN_SENTINEL),
        (&foreign_segment, FOREIGN_SENTINEL),
    ] {
        let response = fixture.object(&fixture.root, "PUT", full_key, &[], Some(body));
        assert_eq!(
            response.status,
            200,
            "root sentinel setup failed for {full_key}: {}",
            response.body_text()
        );
    }
    let foreign = fixture.foreign_object(
        &fixture.root,
        &fixture.foreign_bucket,
        "PUT",
        &foreign_bucket_key,
        &[],
        Some(FOREIGN_SENTINEL),
    );
    assert_eq!(foreign.status, 200, "root foreign-bucket sentinel setup");
    let sentinel_keys = [
        &sibling_current,
        &sibling_segment,
        &foreign_current,
        &foreign_segment,
    ];
    let sentinel_etags: Vec<String> = sentinel_keys
        .iter()
        .enumerate()
        .map(|(index, full_key)| root_etag(&fixture, full_key, &format!("R4 sentinel {index}")))
        .collect();

    for (role, creds) in [
        ("authority", &fixture.authority),
        ("writer", &fixture.writer),
        ("reader", &fixture.reader),
    ] {
        for (label, full_key) in [
            ("sibling pointer", &sibling_current),
            ("sibling data", &sibling_segment),
            ("foreign pointer", &foreign_current),
            ("foreign data", &foreign_segment),
        ] {
            let response = fixture.object(creds, "GET", full_key, &[], None);
            assert_access_denied(&response, &format!("R4 {role} {label} read"));
            let response = fixture.object(
                creds,
                "PUT",
                full_key,
                &conditionals(None, Some("*")),
                Some(REV_2),
            );
            assert_access_denied(&response, &format!("R4 {role} {label} write"));
            let response = fixture.object(creds, "DELETE", full_key, &[], None);
            assert_access_denied(&response, &format!("R4 {role} {label} delete"));
            assert_bytes(&fixture, full_key, FOREIGN_SENTINEL, "R4 foreign sentinel");
        }

        let response = fixture.foreign_object(
            creds,
            &fixture.foreign_bucket,
            "GET",
            &foreign_bucket_key,
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R4 {role} foreign bucket read"));
        let response = fixture.foreign_object(
            creds,
            &fixture.foreign_bucket,
            "PUT",
            &foreign_bucket_key,
            &conditionals(None, Some("*")),
            Some(REV_2),
        );
        assert_access_denied(&response, &format!("R4 {role} foreign bucket write"));
        let response = fixture.foreign_object(
            &fixture.root,
            &fixture.foreign_bucket,
            "GET",
            &foreign_bucket_key,
            &[],
            None,
        );
        assert_eq!(
            response.status, 200,
            "root must verify the foreign-bucket sentinel"
        );
        assert_eq!(response.body, FOREIGN_SENTINEL);

        // No listing capability is granted, so even an explicitly permitted
        // prefix cannot be enumerated. Definitive absence is provided by GET
        // (NoSuchKey) without ListBucket, so no listing privilege is added.
        let list_queries = vec![
            ("empty prefix".to_owned(), String::new()),
            (
                "permitted prefix".to_owned(),
                format!("?prefix={}", percent_encode(&fixture.layout.shard_root())),
            ),
            (
                "sibling prefix".to_owned(),
                format!("?prefix={}", percent_encode(&fixture.sibling.shard_root())),
            ),
            (
                "foreign cluster prefix".to_owned(),
                format!(
                    "?prefix={}",
                    percent_encode(&fixture.foreign_cluster.shard_root())
                ),
            ),
            ("list-type empty".to_owned(), "?list-type=2".to_owned()),
        ];
        for (label, query) in list_queries {
            let response = fixture.bucket(creds, "GET", &query, &[], None);
            assert_access_denied(&response, &format!("R4 {role} {label} list"));
        }
        let foreign_list = fixture.http.request(
            creds,
            "GET",
            &format!("/{}?list-type=2", fixture.foreign_bucket),
            &[],
            None,
        );
        assert_access_denied(&foreign_list, &format!("R4 {role} foreign bucket list"));
        let response = fixture.http.request(
            creds,
            "GET",
            &format!("/{}?prefix=", fixture.bucket),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R4 {role} explicit empty-prefix list"));
    }

    for (index, full_key) in sentinel_keys.iter().enumerate() {
        assert_bytes(&fixture, full_key, FOREIGN_SENTINEL, "R4 sentinel");
        assert_eq!(
            root_etag(&fixture, full_key, "R4 sentinel"),
            sentinel_etags[index],
            "R4 sentinel {index}: version changed after denied probes"
        );
    }
}

// ---------------------------------------------------------------------------
// R5 — coherent present reads, definitive absence, and no denial-as-absence
// ---------------------------------------------------------------------------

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

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r05_absent_versus_denied_reads() {
    let fixture = Fixture::provision("r05");
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);
    let writer = scoped(&fixture, &fixture.writer, &fixture.layout);
    let reader = scoped(&fixture, &fixture.reader, &fixture.layout);

    let current_rel = fixture.layout.rel_current();
    let current = key(&current_rel);
    let absent_metadata_rel = fixture
        .layout
        .rel_intent(9, 0x1111_2222_3333_4444_5555_6666_7777_8888);
    let absent_data_rel = fixture.layout.rel_manifest(9, &fixture_digest(0xaa));

    // I5 positive: genuinely absent permitted keys are definitive NotFound,
    // both through the production adapter and the raw provider API.
    for (label, store, relative) in [
        ("authority metadata", &authority, &absent_metadata_rel),
        ("writer data", &writer, &absent_data_rel),
        ("reader data", &reader, &absent_data_rel),
    ] {
        let error = store
            .get(&key(relative), None, &limits())
            .await
            .unwrap_err();
        assert!(
            matches!(error, ObjectStoreError::NotFound { .. }),
            "{label}: expected NotFound, got {error:?}"
        );
    }
    assert!(matches!(
        authority
            .read_versioned(&current, &limits())
            .await
            .unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    for (label, creds, relative) in [
        ("absent CURRENT", &fixture.reader, &current_rel),
        ("absent metadata", &fixture.authority, &absent_metadata_rel),
        ("absent data", &fixture.reader, &absent_data_rel),
    ] {
        let response = fixture.object(creds, "GET", &fixture.layout.full(relative), &[], None);
        assert_eq!(response.status, 404, "{label}: expected 404");
        assert_eq!(response.error_code().as_deref(), Some("NoSuchKey"));
    }

    // Present object: bytes and the token observed with them are coherent.
    authority
        .create_if_absent(&current, &ContentDescriptor::of(REV_1), REV_1, &limits())
        .await
        .expect("Authority creates CURRENT");
    let observed = authority
        .read_versioned(&current, &limits())
        .await
        .expect("Authority reads CURRENT");
    assert_eq!(observed.bytes, REV_1);
    let repeated = authority.read_versioned(&current, &limits()).await.unwrap();
    assert_eq!(repeated.version, observed.version);
    let first_etag = root_etag(
        &fixture,
        &fixture.layout.full(&current_rel),
        "R5 present CURRENT",
    );
    authority
        .compare_and_swap(
            &current,
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limits(),
        )
        .await
        .expect("the observed token must be the provider's current ETag");
    assert_bytes(
        &fixture,
        &fixture.layout.full(&current_rel),
        REV_2,
        "R5 token-bound CAS",
    );
    let second_etag = root_etag(
        &fixture,
        &fixture.layout.full(&current_rel),
        "R5 CAS result",
    );
    assert_ne!(
        first_etag, second_etag,
        "CAS must change the provider version"
    );

    // I5 negative: a forbidden key that is genuinely absent is an authorization
    // denial, never NotFound. The adapter is pointed at the sibling shard with
    // Reader credentials so the request is well-formed but out of scope.
    let out_of_scope = scoped(&fixture, &fixture.reader, &fixture.sibling);
    let error = out_of_scope
        .get(&current, None, &limits())
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ObjectStoreError::Backend { detail } if detail == "access denied"),
        "forbidden absent key must be an access denial, got {error:?}"
    );

    // The same denial through a transport-neutral fault proxy is still a
    // denial, not absence.
    let (host, port) = parse_host_port(fixture.http.endpoint());
    let proxy = Proxy::start(&host, port).await;
    let proxied_out_of_scope = store(
        &fixture,
        &fixture.reader,
        &fixture.sibling,
        &proxy.endpoint,
        Duration::from_secs(10),
    );
    let error = proxied_out_of_scope
        .get(&current, None, &limits())
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ObjectStoreError::Backend { detail } if detail == "access denied"),
        "proxied forbidden read must be an access denial, got {error:?}"
    );
    assert_eq!(proxy.observed("GET", current_rel.as_str()), 1);

    // A malformed reply (missing ETag) fails closed rather than becoming
    // absence or a fabricated token.
    let proxied_authority = store(
        &fixture,
        &fixture.authority,
        &fixture.layout,
        &proxy.endpoint,
        Duration::from_secs(10),
    );
    proxy.add_rule(Rule {
        method: "GET".to_owned(),
        key_contains: current_rel.clone(),
        nth: 1,
        fault: Fault::RemoveHeader("ETag".to_owned()),
    });
    let error = proxied_authority
        .read_versioned(&current, &limits())
        .await
        .unwrap_err();
    assert!(
        matches!(error, ObjectStoreError::Backend { .. }),
        "malformed versioned reply must be a typed backend failure, got {error:?}"
    );

    // A request timeout is inconclusive and fails the test if it is treated as
    // absence. The proxy blocks the forward and the adapter's bounded request
    // timeout fires; the outcome is a typed timeout, never NotFound.
    let release = Arc::new(tokio::sync::Notify::new());
    proxy.add_rule(Rule {
        method: "GET".to_owned(),
        key_contains: current_rel.clone(),
        // The earlier RemoveHeader rule already consumed this rule's first
        // matching request, so the next request is this rule's first match.
        nth: 1,
        fault: Fault::DelayUntil(Arc::clone(&release)),
    });
    let timed = store(
        &fixture,
        &fixture.authority,
        &fixture.layout,
        &proxy.endpoint,
        Duration::from_secs(1),
    );
    let error = timed.read_versioned(&current, &limits()).await.unwrap_err();
    assert!(
        matches!(
            error,
            ObjectStoreError::Timeout | ObjectStoreError::Transient { .. }
        ),
        "a blocked read must be a typed timeout/transient failure, got {error:?}"
    );
    release.notify_waiters();
    proxy.stop().await;
}

// ---------------------------------------------------------------------------
// R6 — application principals cannot administer IAM or bucket policy
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r06_iam_administration_denied() {
    let fixture = Fixture::provision("r06");

    // I6 positive: root created and can read the exact fixture policies/users.
    let policies = fixture
        .http
        .admin(&fixture.root, "GET", "list-canned-policies", &[], None);
    assert_eq!(policies.status, 200);
    let policies: Value = serde_json::from_slice(&policies.body).expect("policies JSON");
    for role in Role::ALL {
        let name = format!("qvd04b-{}-{}", fixture.short, role.label());
        let installed = policies
            .get(name.as_str())
            .unwrap_or_else(|| panic!("root must be able to read {name}"));
        assert_eq!(
            canonical(installed),
            canonical(&policy_document(&fixture.layout, role)),
            "{name}: provider policy differs from the generated document"
        );
    }
    let users_before = fixture
        .http
        .admin(&fixture.root, "GET", "list-users", &[], None);
    assert_eq!(users_before.status, 200);
    let users_before: Value = serde_json::from_slice(&users_before.body).expect("users JSON");
    for creds in [&fixture.authority, &fixture.writer, &fixture.reader] {
        assert!(users_before.get(creds.access.as_str()).is_some());
    }
    let bucket_policy_before = fixture.bucket(&fixture.root, "GET", "?policy", &[], None);
    assert_eq!(bucket_policy_before.status, 404);
    assert_eq!(
        bucket_policy_before.error_code().as_deref(),
        Some("NoSuchBucketPolicy")
    );

    let escalation_policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["s3:*", "admin:*"],
            "Resource": ["arn:aws:s3:::*"]
        }]
    })
    .to_string();
    let new_user = format!("qvh{}", &fixture.short[..10]);
    for (role, creds) in [
        ("authority", &fixture.authority),
        ("writer", &fixture.writer),
        ("reader", &fixture.reader),
    ] {
        let user_body = format!(
            "{{\"secretKey\":\"qv-hacker-secret-{}\",\"status\":\"enabled\"}}",
            fixture.short
        );
        let response = fixture.http.admin(
            creds,
            "PUT",
            &format!("add-user?accessKey={}", percent_encode(&new_user)),
            &[("Content-Type", "application/json".to_owned())],
            Some(user_body.as_bytes()),
        );
        assert_access_denied(&response, &format!("R6 {role} add-user"));

        let response = fixture.http.admin(
            creds,
            "PUT",
            &format!("add-canned-policy?name=qvd04b-{}-hacked", fixture.short),
            &[("Content-Type", "application/json".to_owned())],
            Some(escalation_policy.as_bytes()),
        );
        assert_access_denied(&response, &format!("R6 {role} add-canned-policy"));

        let response = fixture.http.admin(
            creds,
            "PUT",
            &format!(
                "set-user-or-group-policy?policyName=consoleAdmin&userOrGroup={}&isGroup=false",
                percent_encode(&creds.access)
            ),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} attach consoleAdmin"));

        let response = fixture.http.admin(
            creds,
            "DELETE",
            &format!("remove-user?accessKey={}", percent_encode(&creds.access)),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} remove-user"));

        let response = fixture.http.admin(
            creds,
            "DELETE",
            &format!(
                "remove-canned-policy?name=qvd04b-{}-{}",
                fixture.short, role
            ),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} remove-canned-policy"));

        let response = fixture.bucket(
            creds,
            "PUT",
            "?policy",
            &[("Content-Type", "application/json".to_owned())],
            Some(escalation_policy.as_bytes()),
        );
        assert_access_denied(&response, &format!("R6 {role} bucket policy"));
    }

    // I6 negative closed: root-observed IAM/bucket-policy state is unchanged.
    let users_after = fixture
        .http
        .admin(&fixture.root, "GET", "list-users", &[], None);
    assert_eq!(users_after.status, 200);
    let users_after: Value = serde_json::from_slice(&users_after.body).expect("users JSON");
    assert_eq!(
        canonical(&users_after),
        canonical(&users_before),
        "application principals must not change user state"
    );
    assert!(
        users_after.get(new_user.as_str()).is_none(),
        "application principals must not create users"
    );
    let policies_after =
        fixture
            .http
            .admin(&fixture.root, "GET", "list-canned-policies", &[], None);
    assert_eq!(policies_after.status, 200);
    let policies_after: Value =
        serde_json::from_slice(&policies_after.body).expect("policies JSON");
    assert_eq!(
        canonical(&policies_after),
        canonical(&policies),
        "application principals must not change policy state"
    );
    assert!(
        policies_after
            .get(format!("qvd04b-{}-hacked", fixture.short).as_str())
            .is_none()
    );
    let bucket_policy_after = fixture.bucket(&fixture.root, "GET", "?policy", &[], None);
    assert_eq!(bucket_policy_after.status, 404);
    assert_eq!(
        bucket_policy_after.error_code().as_deref(),
        Some("NoSuchBucketPolicy")
    );
}

// ---------------------------------------------------------------------------
// R7 — raw copy, multipart, deletion, metadata and header variants cannot bypass
// ---------------------------------------------------------------------------

fn multipart_initiate(
    fixture: &Fixture,
    creds: &Creds,
    full_key: &str,
    headers: &[(&str, String)],
) -> RawResponse {
    fixture.object_query(creds, "POST", full_key, "?uploads", headers, None)
}

fn upload_id(response: &RawResponse) -> String {
    let text = response.body_text();
    let start = text
        .find("<UploadId>")
        .unwrap_or_else(|| panic!("no UploadId in {}", response.body_text()))
        + "<UploadId>".len();
    let end = text[start..]
        .find("</UploadId>")
        .unwrap_or_else(|| panic!("unterminated UploadId in {}", response.body_text()))
        + start;
    text[start..end].to_owned()
}

fn multipart_upload_part(
    fixture: &Fixture,
    creds: &Creds,
    full_key: &str,
    upload_id: &str,
    body: &[u8],
    headers: &[(&str, String)],
) -> RawResponse {
    fixture.object_query(
        creds,
        "PUT",
        full_key,
        &format!("?partNumber=1&uploadId={}", percent_encode(upload_id)),
        headers,
        Some(body),
    )
}

fn multipart_complete(
    fixture: &Fixture,
    creds: &Creds,
    full_key: &str,
    upload_id: &str,
    etag: &str,
    headers: &[(&str, String)],
) -> RawResponse {
    let body = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
    );
    let mut request_headers = vec![("Content-Type", "application/xml".to_owned())];
    for (name, value) in headers {
        request_headers.push((*name, value.clone()));
    }
    fixture.object_query(
        creds,
        "POST",
        full_key,
        &format!("?uploadId={}", percent_encode(upload_id)),
        &request_headers,
        Some(body.as_bytes()),
    )
}

fn abort_upload(fixture: &Fixture, full_key: &str, upload_id: &str) -> RawResponse {
    fixture.object_query(
        &fixture.root,
        "DELETE",
        full_key,
        &format!("?uploadId={}", percent_encode(upload_id)),
        &[],
        None,
    )
}

fn assert_upload_aborted(fixture: &Fixture, full_key: &str, upload_id: &str, context: &str) {
    let response = abort_upload(fixture, full_key, upload_id);
    assert!(
        matches!(response.status, 200 | 204),
        "{context}: root must abort upload {upload_id}, got {} ({})",
        response.status,
        response.body_text()
    );
}

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r07_bypass_routes_denied() {
    let fixture = Fixture::provision("r07");
    let authority = scoped(&fixture, &fixture.authority, &fixture.layout);
    let writer = scoped(&fixture, &fixture.writer, &fixture.layout);

    let current_rel = fixture.layout.rel_current();
    let current_full = fixture.layout.full(&current_rel);
    let manifest_rel = fixture.layout.rel_manifest(1, &fixture_digest(0xbb));
    let segment_rel = fixture.layout.rel_segment(&fixture_digest(0xcc));
    let manifest_full = fixture.layout.full(&manifest_rel);
    let segment_full = fixture.layout.full(&segment_rel);

    // I7 positive: R1–R3 permitted conditional PUTs remain usable.
    authority
        .create_if_absent(
            &key(&current_rel),
            &ContentDescriptor::of(REV_1),
            REV_1,
            &limits(),
        )
        .await
        .expect("Authority conditional pointer creation");
    let observed = authority
        .read_versioned(&key(&current_rel), &limits())
        .await
        .unwrap();
    authority
        .compare_and_swap(
            &key(&current_rel),
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limits(),
        )
        .await
        .expect("Authority exact-token pointer replacement");
    writer
        .create_if_absent(
            &key(&manifest_rel),
            &ContentDescriptor::of(MANIFEST_1),
            MANIFEST_1,
            &limits(),
        )
        .await
        .expect("Writer strict create manifest");
    writer
        .create_if_absent(
            &key(&segment_rel),
            &ContentDescriptor::of(SEGMENT_1),
            SEGMENT_1,
            &limits(),
        )
        .await
        .expect("Writer strict create segment");
    let current_etag = root_etag(&fixture, &current_full, "R7 positive control");
    let segment_etag = root_etag(&fixture, &segment_full, "R7 positive control");

    // CopyObject cannot create or replace immutable data or the pointer.
    let copy_target = fixture.layout.rel_segment(&fixture_digest(0xdd));
    let copy_target_full = fixture.layout.full(&copy_target);
    let copy_source = format!("/{}/{}", fixture.bucket, encode_key(&segment_full));
    for (label, destination) in [
        ("new destination", copy_target_full.as_str()),
        ("existing destination", manifest_full.as_str()),
    ] {
        let response = fixture.object(
            &fixture.writer,
            "PUT",
            destination,
            &[
                ("x-amz-copy-source", copy_source.clone()),
                ("If-None-Match", "*".to_owned()),
            ],
            None,
        );
        assert_access_denied(&response, &format!("R7 copy to {label}"));
    }
    assert_absent(&fixture, &copy_target_full, "R7 copy destination");
    assert_bytes(&fixture, &manifest_full, MANIFEST_1, "R7 copy destination");
    let authority_copy = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &[
            (
                "x-amz-copy-source",
                format!("/{}/{}", fixture.bucket, encode_key(&segment_full)),
            ),
            ("If-None-Match", "*".to_owned()),
        ],
        None,
    );
    assert_access_denied(&authority_copy, "R7 Authority copy to CURRENT");

    // Multipart: initiation without the create-only precondition is denied.
    let mp_rel = fixture.layout.rel_segment(&fixture_digest(0xee));
    let mp_full = fixture.layout.full(&mp_rel);
    let denied_init =
        fixture.object_query(&fixture.writer, "POST", &mp_full, "?uploads", &[], None);
    assert_access_denied(&denied_init, "R7 multipart initiation without precondition");
    assert_absent(&fixture, &mp_full, "R7 denied multipart initiation");

    // A preconditioned multipart session cannot complete when the name is
    // already occupied: the provider re-evaluates If-None-Match at completion.
    let race_rel = fixture.layout.rel_segment(&fixture_digest(0xef));
    let race_full = fixture.layout.full(&race_rel);
    let init = multipart_initiate(
        &fixture,
        &fixture.writer,
        &race_full,
        &conditionals(None, Some("*")),
    );
    assert_eq!(
        init.status,
        200,
        "preconditioned multipart initiation: {}",
        init.body_text()
    );
    let upload = upload_id(&init);
    let part = multipart_upload_part(
        &fixture,
        &fixture.writer,
        &race_full,
        &upload,
        b"multipart-body",
        &conditionals(None, Some("*")),
    );
    assert_eq!(
        part.status,
        200,
        "preconditioned part upload: {}",
        part.body_text()
    );
    let part_etag = part.etag().expect("part ETag");
    let root_wins = fixture.object(&fixture.root, "PUT", &race_full, &[], Some(REV_3));
    assert_eq!(root_wins.status, 200);
    let completed = multipart_complete(
        &fixture,
        &fixture.writer,
        &race_full,
        &upload,
        &part_etag,
        &conditionals(None, Some("*")),
    );
    assert_precondition_failed(&completed, "R7 multipart completion after occupation");
    assert_bytes(&fixture, &race_full, REV_3, "R7 multipart race");
    assert_upload_aborted(&fixture, &race_full, &upload, "R7 occupied upload");

    // Multipart completion without the create-only precondition is denied.
    let second_rel = fixture.layout.rel_segment(&fixture_digest(0xf0));
    let second_full = fixture.layout.full(&second_rel);
    let init = multipart_initiate(
        &fixture,
        &fixture.writer,
        &second_full,
        &conditionals(None, Some("*")),
    );
    assert_eq!(init.status, 200);
    let upload = upload_id(&init);
    let part = multipart_upload_part(
        &fixture,
        &fixture.writer,
        &second_full,
        &upload,
        b"multipart-body",
        &conditionals(None, Some("*")),
    );
    assert_eq!(part.status, 200);
    let part_etag = part.etag().expect("part ETag");
    let unconditional_complete = multipart_complete(
        &fixture,
        &fixture.writer,
        &second_full,
        &upload,
        &part_etag,
        &[],
    );
    assert_access_denied(
        &unconditional_complete,
        "R7 unconditional multipart completion",
    );
    assert_absent(
        &fixture,
        &second_full,
        "R7 unconditional multipart completion",
    );
    assert_upload_aborted(&fixture, &second_full, &upload, "R7 unconditional upload");

    // Batch delete with a valid Content-MD5 cannot remove protected bytes.
    let delete_body = format!("<Delete><Object><Key>{segment_full}</Key></Object></Delete>");
    let mut hasher = Md5::new();
    hasher.update(delete_body.as_bytes());
    let content_md5 = aws_smithy_types::base64::encode(hasher.finalize().as_slice());
    let batch = fixture.bucket(
        &fixture.writer,
        "POST",
        "?delete",
        &[
            ("Content-Type", "application/xml".to_owned()),
            ("Content-MD5", content_md5),
        ],
        Some(delete_body.as_bytes()),
    );
    assert_batch_delete_denied(&batch, &segment_full, "R7 batch delete");
    assert_bytes(&fixture, &segment_full, SEGMENT_1, "R7 batch delete");
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 batch delete"),
        segment_etag,
        "R7 batch delete: protected segment version changed"
    );

    // Version delete, tagging, ACL, bucket versioning and lifecycle changes.
    let version_delete = fixture.object_query(
        &fixture.writer,
        "DELETE",
        &segment_full,
        "?versionId=null",
        &[],
        None,
    );
    assert_access_denied(&version_delete, "R7 version delete");
    let tagging_body =
        "<Tagging><TagSet><Tag><Key>k</Key><Value>v</Value></Tag></TagSet></Tagging>";
    let tagging = fixture.object_query(
        &fixture.writer,
        "PUT",
        &segment_full,
        "?tagging",
        &[("Content-Type", "application/xml".to_owned())],
        Some(tagging_body.as_bytes()),
    );
    assert_access_denied(&tagging, "R7 object tagging");
    let acl = fixture.object_query(
        &fixture.writer,
        "PUT",
        &segment_full,
        "?acl",
        &[("x-amz-acl", "public-read".to_owned())],
        None,
    );
    assert_access_denied(&acl, "R7 object ACL");
    let versioning = fixture.bucket(
        &fixture.writer,
        "PUT",
        "?versioning",
        &[("Content-Type", "application/xml".to_owned())],
        Some(b"<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>"),
    );
    assert_access_denied(&versioning, "R7 bucket versioning");
    let lifecycle = fixture.bucket(
        &fixture.writer,
        "PUT",
        "?lifecycle",
        &[("Content-Type", "application/xml".to_owned())],
        Some(b"<LifecycleConfiguration><Rule><ID>r</ID><Filter/><Status>Enabled</Status><Expiration><Days>1</Days></Expiration></Rule></LifecycleConfiguration>"),
    );
    assert_access_denied(&lifecycle, "R7 bucket lifecycle");
    assert_bytes(&fixture, &segment_full, SEGMENT_1, "R7 metadata mutations");
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 metadata mutations"),
        segment_etag
    );

    // Duplicate/conflicting conditional headers cannot convert into an
    // unconditional write.
    let conflicting_data = fixture.object(
        &fixture.writer,
        "PUT",
        &segment_full,
        &[
            ("If-Match", quoted(&segment_etag)),
            ("If-None-Match", "*".to_owned()),
        ],
        Some(SEGMENT_RACE_A),
    );
    assert_access_denied(&conflicting_data, "R7 Writer conflicting conditionals");
    let conflicting_pointer = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &[
            ("If-Match", quoted(&current_etag)),
            ("If-None-Match", "*".to_owned()),
        ],
        Some(REV_3),
    );
    assert_access_denied(
        &conflicting_pointer,
        "R7 Authority conflicting conditionals",
    );
    assert_bytes(
        &fixture,
        &segment_full,
        SEGMENT_1,
        "R7 conflicting conditionals",
    );
    assert_bytes(
        &fixture,
        &current_full,
        REV_2,
        "R7 conflicting conditionals",
    );

    // Duplicate conditional headers cannot be interpreted as an unconditional
    // write. Any provider rejection status is acceptable here; the protected
    // bytes must be unchanged.
    let duplicate_conditionals = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &[
            ("If-None-Match", "*".to_owned()),
            ("If-None-Match", "*".to_owned()),
        ],
        Some(REV_3),
    );
    assert_non_bypass(&duplicate_conditionals, "R7 duplicate conditional headers");
    assert_bytes(
        &fixture,
        &current_full,
        REV_2,
        "R7 duplicate conditional headers",
    );

    // Unconditional writes to present and absent immutable keys are denied.
    let unconditional_present = fixture.object(
        &fixture.writer,
        "PUT",
        &segment_full,
        &conditionals(None, None),
        Some(SEGMENT_RACE_A),
    );
    assert_access_denied(
        &unconditional_present,
        "R7 Writer unconditional present PUT",
    );
    let absent_rel = fixture.layout.rel_segment(&fixture_digest(0xf1));
    let absent_full = fixture.layout.full(&absent_rel);
    let unconditional_absent = fixture.object(
        &fixture.writer,
        "PUT",
        &absent_full,
        &conditionals(None, None),
        Some(SEGMENT_RACE_A),
    );
    assert_access_denied(&unconditional_absent, "R7 Writer unconditional absent PUT");
    assert_absent(&fixture, &absent_full, "R7 unconditional absent PUT");
    assert_bytes(
        &fixture,
        &segment_full,
        SEGMENT_1,
        "R7 unconditional present PUT",
    );

    // Encoded/relative path variants cannot reach a protected object. Each
    // request is built from the full canonical key, and every variant is
    // followed by an independent root read of the exact bytes and ETag.
    let encoded_current = format!(
        "/{}/{}/authority%2FCURRENT",
        fixture.bucket,
        fixture.layout.shard_root()
    );
    let response = fixture.http.request(
        &fixture.authority,
        "PUT",
        &encoded_current,
        &conditionals(None, Some("*")),
        Some(REV_3),
    );
    assert_non_bypass(&response, "R7 encoded CURRENT path");
    assert_bytes(&fixture, &current_full, REV_2, "R7 encoded CURRENT path");
    assert_eq!(
        root_etag(&fixture, &current_full, "R7 encoded CURRENT path"),
        current_etag,
        "R7 encoded CURRENT path: protected pointer version changed"
    );

    let segment_filename = segment_full
        .rsplit('/')
        .next()
        .expect("canonical segment filename");
    assert_eq!(
        segment_filename,
        format!("{}.seg", fixture_digest(0xcc)),
        "R7 probe must target the canonical segment filename"
    );

    let encoded_segment = format!(
        "/{}/{}/data/index/segments%2F{}",
        fixture.bucket,
        fixture.layout.shard_root(),
        segment_filename
    );
    let response = fixture.http.request(
        &fixture.writer,
        "PUT",
        &encoded_segment,
        &conditionals(None, Some("*")),
        Some(SEGMENT_RACE_A),
    );
    assert_non_bypass(&response, "R7 encoded segment path");
    assert_bytes(
        &fixture,
        &segment_full,
        SEGMENT_1,
        "R7 encoded segment path",
    );
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 encoded segment path"),
        segment_etag,
        "R7 encoded segment path: protected segment version changed"
    );

    let dotdot_encoded = format!(
        "/{}/{}/data/index/manifests/..%2Fsegments%2F{}",
        fixture.bucket,
        fixture.layout.shard_root(),
        segment_filename
    );
    let response = fixture.http.request(
        &fixture.writer,
        "PUT",
        &dotdot_encoded,
        &conditionals(None, Some("*")),
        Some(SEGMENT_RACE_A),
    );
    assert_non_bypass(&response, "R7 encoded traversal path");
    assert_bytes(
        &fixture,
        &segment_full,
        SEGMENT_1,
        "R7 encoded traversal path",
    );
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 encoded traversal path"),
        segment_etag,
        "R7 encoded traversal path: protected segment version changed"
    );

    let dotdot_raw = format!(
        "/{}/{}/data/index/manifests/../segments/{}",
        fixture.bucket,
        fixture.layout.shard_root(),
        segment_filename
    );
    let response = fixture.http.request(
        &fixture.writer,
        "PUT",
        &dotdot_raw,
        &conditionals(None, Some("*")),
        Some(SEGMENT_RACE_A),
    );
    assert_non_bypass(&response, "R7 raw traversal path");
    assert_bytes(&fixture, &segment_full, SEGMENT_1, "R7 raw traversal path");
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 raw traversal path"),
        segment_etag,
        "R7 raw traversal path: protected segment version changed"
    );
}
