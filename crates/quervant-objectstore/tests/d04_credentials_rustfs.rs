//! D04-B R1–R7: provider-enforced storage credential isolation on real RustFS.
//!
//! These tests are `#[ignore]`d by default and are selected explicitly by
//! `tests/rustfs/run-d04.sh` or an equivalent complete `QUERVANT_RUSTFS_*`
//! environment. A skipped default run is not provider evidence.
//!
//! Authorization probes that must remain untrusting of the cooperative
//! `ObjectStore` adapter are issued as signed raw S3 REST calls through
//! `curl --aws-sigv4`, with the vetted AWS signer for a literal `../` path.
//! Positive controls use the production `S3ObjectStore` and
//! `ConditionalObjectStore` paths with the scoped credentials.
//!
//! The ordinary `u01`/`u02` tests validate the generated policy documents
//! against an independent literal permission table. They are not provider
//! acceptance; provider acceptance is R1–R7 only.

#![cfg(feature = "s3")]

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/rustfs_fixture.rs"]
mod rustfs_fixture;
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use credentials::{
    Layout, Role, create_only_condition, exact_replace_condition, policy_document, policy_json,
};
use md5::{Digest as _, Md5};
use quervant_objectstore::{
    ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ObjectKey, ObjectStore,
    ObjectStoreCapabilities, ObjectStoreError, S3Config, S3ObjectStore, TransferLimits,
    rustfs_reference_capabilities,
};
use rustfs_fixture::{Creds, Fixture, Http, RawResponse, encode_key, percent_encode};
use serde_json::{Value, json};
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

/// One parsed per-key error from a multi-object delete response.
#[derive(Debug, PartialEq, Eq)]
struct BatchDeleteError {
    key: String,
    code: String,
}

/// Parsed multi-object delete result: successful deletions and per-key errors.
#[derive(Debug, Default, PartialEq, Eq)]
struct BatchDeleteOutcome {
    deleted: Vec<String>,
    errors: Vec<BatchDeleteError>,
}

/// Which direct `DeleteResult` child the open result entry represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchDeleteEntryKind {
    Deleted,
    Error,
}

/// A direct `DeleteResult` child currently being parsed.
#[derive(Debug)]
struct OpenBatchDeleteEntry {
    kind: BatchDeleteEntryKind,
    key: Option<String>,
    code: Option<String>,
}

/// Enter one element whose start tag has just been completed.
fn open_batch_delete_element(
    name: &str,
    stack: &[String],
    root_seen: &mut bool,
    entry: &mut Option<OpenBatchDeleteEntry>,
) -> Result<(), String> {
    match stack.len() {
        0 => {
            if *root_seen {
                return Err("duplicate DeleteResult root".to_owned());
            }
            if name != "DeleteResult" {
                return Err(format!("unexpected multi-object delete root <{name}>"));
            }
            *root_seen = true;
            Ok(())
        }
        1 => {
            let kind = match name {
                "Deleted" => BatchDeleteEntryKind::Deleted,
                "Error" => BatchDeleteEntryKind::Error,
                other => return Err(format!("unexpected DeleteResult child <{other}>")),
            };
            *entry = Some(OpenBatchDeleteEntry {
                kind,
                key: None,
                code: None,
            });
            Ok(())
        }
        2 => Ok(()),
        _ => Err(format!("unexpected nested element <{name}>")),
    }
}

/// Close one element, folding a completed result entry into the outcome.
fn close_batch_delete_element(
    name: &str,
    text: String,
    stack: &mut Vec<String>,
    root_closed: &mut bool,
    outcome: &mut BatchDeleteOutcome,
    entry: &mut Option<OpenBatchDeleteEntry>,
) -> Result<(), String> {
    let expected = stack
        .pop()
        .ok_or_else(|| format!("</{name}> closes no open element"))?;
    if expected != name {
        return Err(format!("</{name}> does not match open <{expected}>"));
    }
    match stack.len() {
        0 => {
            *root_closed = true;
            Ok(())
        }
        1 => {
            let entry = entry
                .take()
                .ok_or_else(|| format!("</{name}> has no open result entry"))?;
            match entry.kind {
                BatchDeleteEntryKind::Deleted => outcome.deleted.push(
                    entry
                        .key
                        .ok_or_else(|| "Deleted result without Key".to_owned())?,
                ),
                BatchDeleteEntryKind::Error => outcome.errors.push(BatchDeleteError {
                    key: entry
                        .key
                        .ok_or_else(|| "Error result without Key".to_owned())?,
                    code: entry
                        .code
                        .ok_or_else(|| "Error result without Code".to_owned())?,
                }),
            }
            Ok(())
        }
        2 => {
            if name == "Key" || name == "Code" {
                let entry = entry
                    .as_mut()
                    .ok_or_else(|| format!("</{name}> appears outside a result entry"))?;
                let slot = if name == "Key" {
                    &mut entry.key
                } else {
                    &mut entry.code
                };
                if slot.replace(text).is_some() {
                    return Err(format!("duplicate {name} in one result entry"));
                }
            }
            Ok(())
        }
        _ => Err(format!("unexpected element close </{name}>")),
    }
}

/// Parse a bounded multi-object delete response with an explicit element stack.
///
/// The parser is strict about the provider contract: exactly one closed
/// `DeleteResult` root, only direct `Deleted`/`Error` result children, at most
/// one `Key`/`Code` per entry, and no trailing or unbalanced content. The XML
/// declaration, namespace attributes and insignificant whitespace are ignored.
/// Local names are matched exactly, so a substring of a key or element name
/// cannot satisfy the oracle.
fn parse_batch_delete_response(body: &[u8]) -> Result<BatchDeleteOutcome, String> {
    let text = std::str::from_utf8(body)
        .map_err(|_| "multi-object delete response is not valid UTF-8".to_owned())?;
    let mut stack: Vec<String> = Vec::new();
    let mut pending_element: Option<String> = None;
    let mut leaf_text = String::new();
    let mut root_seen = false;
    let mut root_closed = false;
    let mut entry: Option<OpenBatchDeleteEntry> = None;
    let mut outcome = BatchDeleteOutcome::default();
    for token in xmlparser::Tokenizer::from(text) {
        let token = token.map_err(|error| format!("malformed multi-object delete XML: {error}"))?;
        match token {
            xmlparser::Token::Declaration { .. }
            | xmlparser::Token::Comment { .. }
            | xmlparser::Token::ProcessingInstruction { .. } => {}
            xmlparser::Token::ElementStart { local, .. } => {
                if pending_element.is_some() {
                    return Err("nested element start".to_owned());
                }
                leaf_text.clear();
                pending_element = Some(local.as_str().to_owned());
            }
            xmlparser::Token::Attribute { prefix, local, .. } => {
                // Only namespace declarations are tolerated; the tokenizer
                // reports their values and the oracle never interprets them.
                let is_namespace = (prefix.as_str().is_empty() && local.as_str() == "xmlns")
                    || prefix.as_str() == "xmlns";
                if !is_namespace {
                    return Err(format!(
                        "unexpected attribute on multi-object delete element: {}",
                        local.as_str()
                    ));
                }
            }
            xmlparser::Token::ElementEnd { end, .. } => match end {
                xmlparser::ElementEnd::Empty | xmlparser::ElementEnd::Open => {
                    let name = pending_element
                        .take()
                        .ok_or_else(|| "element start without an end".to_owned())?;
                    open_batch_delete_element(&name, &stack, &mut root_seen, &mut entry)?;
                    if end == xmlparser::ElementEnd::Empty {
                        close_batch_delete_element(
                            &name,
                            std::mem::take(&mut leaf_text),
                            &mut stack,
                            &mut root_closed,
                            &mut outcome,
                            &mut entry,
                        )?;
                    } else {
                        stack.push(name);
                    }
                }
                xmlparser::ElementEnd::Close(_, local) => {
                    if pending_element.is_some() {
                        return Err("unterminated element start".to_owned());
                    }
                    let name = local.as_str().to_owned();
                    close_batch_delete_element(
                        &name,
                        std::mem::take(&mut leaf_text),
                        &mut stack,
                        &mut root_closed,
                        &mut outcome,
                        &mut entry,
                    )?;
                }
            },
            xmlparser::Token::Text { text: span } => {
                let value = span.as_str();
                match stack.len() {
                    0..=2 => {
                        if !value.trim().is_empty() {
                            return Err(format!(
                                "unexpected text at element depth {}: {value:?}",
                                stack.len()
                            ));
                        }
                    }
                    3 => {
                        let leaf = stack.last().map(String::as_str).unwrap_or_default();
                        if leaf == "Key" || leaf == "Code" {
                            leaf_text.push_str(value);
                        }
                        // Other leaf text (for example `<Message>`) is
                        // irrelevant to the per-key oracle and ignored.
                    }
                    depth => return Err(format!("unexpected text at element depth {depth}")),
                }
            }
            xmlparser::Token::Cdata { .. } => {
                return Err("unexpected CDATA in multi-object delete response".to_owned());
            }
            xmlparser::Token::DtdStart { .. }
            | xmlparser::Token::EmptyDtd { .. }
            | xmlparser::Token::EntityDeclaration { .. }
            | xmlparser::Token::DtdEnd { .. } => {
                return Err("unexpected DTD in multi-object delete response".to_owned());
            }
        }
    }
    if pending_element.is_some() {
        return Err("truncated element start".to_owned());
    }
    if !stack.is_empty() {
        return Err(format!("unclosed elements remain: {stack:?}"));
    }
    if !root_seen {
        return Err("missing DeleteResult root".to_owned());
    }
    if !root_closed {
        return Err("DeleteResult root was not closed".to_owned());
    }
    if entry.is_some() {
        return Err("unclosed result entry remains".to_owned());
    }
    Ok(outcome)
}

/// Require exactly one direct `Error` naming the protected key with
/// `AccessDenied`, and no successful deletion entry of any kind.
fn per_key_denial(outcome: &BatchDeleteOutcome, full_key: &str) -> Result<(), String> {
    if !outcome.deleted.is_empty() {
        return Err(format!(
            "provider reported deleted keys {:?} for a protected object",
            outcome.deleted
        ));
    }
    if outcome.errors.len() != 1 {
        return Err(format!(
            "expected exactly one per-key error, got {:?}",
            outcome.errors
        ));
    }
    let error = &outcome.errors[0];
    if error.key != full_key {
        return Err(format!(
            "per-key error names {:?} instead of {full_key:?}",
            error.key
        ));
    }
    if error.code != "AccessDenied" {
        return Err(format!(
            "unexpected per-key error code {:?} for {full_key:?}",
            error.code
        ));
    }
    Ok(())
}

/// Require exactly one successful deletion of the exact disposable key.
fn per_key_deletion(outcome: &BatchDeleteOutcome, full_key: &str) -> Result<(), String> {
    if !outcome.errors.is_empty() {
        return Err(format!(
            "expected no per-key errors, got {:?}",
            outcome.errors
        ));
    }
    if outcome.deleted.len() != 1 {
        return Err(format!(
            "expected exactly one deleted key, got {:?}",
            outcome.deleted
        ));
    }
    if outcome.deleted[0] != full_key {
        return Err(format!(
            "deleted key {:?} does not match {full_key:?}",
            outcome.deleted[0]
        ));
    }
    Ok(())
}

/// Assert the provider answered a valid Writer batch delete with HTTP 200 and a
/// single parsed per-key `AccessDenied` for the exact protected key.
fn assert_batch_delete_denied(response: &RawResponse, full_key: &str, context: &str) {
    assert_eq!(
        response.status,
        200,
        "{context}: expected HTTP 200 with a per-key result, got {} ({})",
        response.status,
        response.body_text()
    );
    let outcome = parse_batch_delete_response(&response.body).unwrap_or_else(|error| {
        panic!(
            "{context}: malformed multi-object delete response ({error}): {}",
            response.body_text()
        )
    });
    per_key_denial(&outcome, full_key).unwrap_or_else(|error| panic!("{context}: {error}"));
}

/// Assert the root request-shape control received the exact key in `Deleted`.
fn assert_batch_delete_deleted(response: &RawResponse, full_key: &str, context: &str) {
    assert_eq!(
        response.status,
        200,
        "{context}: expected HTTP 200 for the root batch delete control, got {} ({})",
        response.status,
        response.body_text()
    );
    let outcome = parse_batch_delete_response(&response.body).unwrap_or_else(|error| {
        panic!(
            "{context}: malformed root batch delete response ({error}): {}",
            response.body_text()
        )
    });
    per_key_deletion(&outcome, full_key).unwrap_or_else(|error| panic!("{context}: {error}"));
}

/// Require a definite 4xx provider rejection that is not evidence the request
/// addressed a missing key or bucket.
fn assert_wildcard_current_rejected(response: &RawResponse, full_key: &str, context: &str) {
    let status = response.status;
    let code = response.error_code();
    assert!(
        !(200..300).contains(&status),
        "{context}: expected a provider rejection of If-Match: *, got {status} {code:?} ({})",
        response.body_text()
    );
    assert!(
        (400..500).contains(&status),
        "{context}: {status} {code:?} is not definite provider rejection evidence ({})",
        response.body_text()
    );
    let text = response.body_text();
    for absent in ["NoSuchKey", "NoSuchBucket", "NoSuchUpload"] {
        assert!(
            !text.contains(absent),
            "{context}: {status} {code:?} suggests the request addressed a different key: {text}"
        );
    }
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<Key>") {
        let after = &rest[start + "<Key>".len()..];
        let Some(end) = after.find("</Key>") else {
            break;
        };
        assert_eq!(
            &after[..end],
            full_key,
            "{context}: provider error names a different key"
        );
        rest = &after[end + "</Key>".len()..];
    }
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

/// Test-only scope guard for a successfully initiated multipart upload.
///
/// The guard owns the exact canonical key, the upload ID and a root-abort
/// callback. Registration happens immediately after the upload ID is parsed so
/// that a later assertion failure (including unwinding) still attempts cleanup.
struct UploadAbort<F>
where
    F: FnMut(&str, &str) -> Result<(), String>,
{
    full_key: String,
    upload_id: String,
    abort: F,
    armed: bool,
}

impl<F> UploadAbort<F>
where
    F: FnMut(&str, &str) -> Result<(), String>,
{
    /// Register an initiated upload for root cleanup.
    fn new(full_key: impl Into<String>, upload_id: impl Into<String>, abort: F) -> Self {
        Self {
            full_key: full_key.into(),
            upload_id: upload_id.into(),
            abort,
            armed: true,
        }
    }

    /// Abort through root credentials, disarming only after a confirmed abort.
    ///
    /// # Errors
    ///
    /// Returns the callback's non-sensitive description of a failed abort. The
    /// guard stays armed so `Drop` still makes its best-effort attempt.
    fn abort_checked(&mut self) -> Result<(), String> {
        (self.abort)(&self.full_key, &self.upload_id)?;
        self.armed = false;
        Ok(())
    }
}

impl<F> Drop for UploadAbort<F>
where
    F: FnMut(&str, &str) -> Result<(), String>,
{
    fn drop(&mut self) {
        if self.armed {
            // One bounded best-effort attempt. Failure is deliberately ignored:
            // the provider may be unavailable while an assertion is already
            // unwinding, and cleanup must not mask the original failure.
            let _ = (self.abort)(&self.full_key, &self.upload_id);
        }
    }
}

/// Root abort callback used by the real-provider multipart scopes.
fn root_abort_upload(fixture: &Fixture, full_key: &str, upload_id: &str) -> Result<(), String> {
    let response = fixture.http.try_request(
        &fixture.root,
        "DELETE",
        &format!(
            "/{}/{}?uploadId={}",
            fixture.bucket,
            encode_key(full_key),
            percent_encode(upload_id)
        ),
        &[],
        None,
    )?;
    if matches!(response.status, 200 | 204) {
        Ok(())
    } else {
        Err(format!(
            "root abort of upload {upload_id} for {full_key} returned {} ({})",
            response.status,
            response.body_text()
        ))
    }
}

/// Register a real-provider upload for checked normal-path and panic-path abort.
fn upload_abort_guard<'a>(
    fixture: &'a Fixture,
    full_key: &str,
    upload_id: &str,
) -> UploadAbort<impl FnMut(&str, &str) -> Result<(), String> + 'a> {
    UploadAbort::new(full_key, upload_id, move |key, id| {
        root_abort_upload(fixture, key, id)
    })
}

/// Abort a registered upload on the normal path and require the checked result.
fn assert_upload_aborted_checked<F>(guard: &mut UploadAbort<F>, context: &str)
where
    F: FnMut(&str, &str) -> Result<(), String>,
{
    guard
        .abort_checked()
        .unwrap_or_else(|error| panic!("{context}: root abort failed: {error}"));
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
        Value::Array(items) => {
            // IAM action/resource lists and condition operand lists are sets;
            // the provider may re-serialize them in a different order. Sorting
            // by the canonical form keeps comparison semantic without ignoring
            // a changed value, operator or resource.
            let mut normalized: Vec<Value> = items.iter().map(canonical).collect();
            normalized.sort_by_key(|item| item.to_string());
            Value::Array(normalized)
        }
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
            "s3:x-amz-copy-source": "true",
        },
        "StringLike": { "s3:if-match": "\"?*\"" },
        "StringNotEquals": { "s3:if-match": ["*", "\"*\""] },
        "StringNotLike": { "s3:if-match": ["*,*", "*\"*\"*\"*"] },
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
// Raw signed-request helper capability (ordinary, non-ignored)
// ---------------------------------------------------------------------------

/// The signed raw-request helper must emit both physical `If-Match` fields for
/// the R1 duplicate-header probe. This captures the helper's curl request on a
/// loopback listener: curl sends one header line per configured entry, so the
/// provider probe is not comparing a silently collapsed condition.
#[test]
fn signed_raw_helper_transmits_duplicate_if_match_fields() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind duplicate-header listener");
    listener
        .set_nonblocking(true)
        .expect("non-blocking duplicate-header listener");
    let address = listener.local_addr().expect("listener address");
    let capture = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(accepted) => break accepted,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "signed raw helper did not connect within 10s"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("duplicate-header listener accept failed: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read timeout");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).expect("read captured request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .expect("write captured response");
        String::from_utf8_lossy(&request).into_owned()
    });

    let http = Http::new(format!("http://{address}"), "us-east-1");
    let response = http.request(
        &Creds::new("capture-access", "capture-secret"),
        "PUT",
        "/capture-bucket/capture-key",
        &[
            ("If-Match", "\"stale\"".to_owned()),
            ("If-Match", "*".to_owned()),
        ],
        Some(b"capture body"),
    );
    assert_eq!(response.status, 200, "capture listener response");
    let request = capture.join().expect("capture thread");
    let fields: Vec<&str> = request
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("if-match:"))
        .collect();
    assert_eq!(
        fields,
        vec!["If-Match: \"stale\"", "If-Match: *"],
        "curl collapsed duplicate If-Match fields: {request}"
    );
}

#[test]
fn signed_helpers_preserve_encoded_and_literal_traversal_targets() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind request-target listener");
    listener
        .set_nonblocking(true)
        .expect("non-blocking request-target listener");
    let address = listener.local_addr().expect("listener address");
    let capture = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..2 {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(accepted) => break accepted,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "signed helper did not connect"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("request-target accept failed: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("request-target read timeout");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream
                    .read(&mut buffer)
                    .expect("read request-target headers");
                assert_ne!(read, 0, "request-target connection closed before headers");
                request.extend_from_slice(&buffer[..read]);
                assert!(
                    request.len() < 16 * 1024,
                    "request headers exceeded test bound"
                );
            }
            let header_end = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .expect("complete request headers")
                + 4;
            let header_text =
                std::str::from_utf8(&request[..header_end]).expect("request headers are UTF-8");
            let content_length = header_text
                .lines()
                .find_map(|line| {
                    line.split_once(':').and_then(|(name, value)| {
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().expect("content length"))
                    })
                })
                .unwrap_or(0);
            assert!(content_length < 1024, "unexpected capture body length");
            while request.len() - header_end < content_length {
                let read = stream.read(&mut buffer).expect("read request-target body");
                assert_ne!(read, 0, "request-target body was truncated");
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .expect("write request-target response");
            let request = String::from_utf8(request).expect("captured request is UTF-8");
            let mut lines = request.lines();
            let target = lines.next().expect("request line").to_owned();
            let names: Vec<String> = lines
                .take_while(|line| !line.is_empty())
                .filter_map(|line| {
                    line.split_once(':')
                        .map(|(name, _)| name.to_ascii_lowercase())
                })
                .collect();
            requests.push((target, names));
        }
        requests
    });

    let http = Http::new(format!("http://{address}"), "us-east-1");
    let creds = Creds::new("capture-access", "capture-secret");
    let encoded = http.request(&creds, "GET", "/bucket/segments%2Ffile", &[], None);
    assert_eq!(encoded.status, 200);
    let literal = http.request_literal_path(
        &creds,
        "PUT",
        "/bucket/manifests/../segments/file",
        &[("If-None-Match", "*".to_owned())],
        Some(b"capture body"),
    );
    assert_eq!(literal.status, 200);
    let captured = capture.join().expect("capture request targets");
    assert_eq!(captured[0].0, "GET /bucket/segments%2Ffile HTTP/1.1");
    assert_eq!(
        captured[1].0,
        "PUT /bucket/manifests/../segments/file HTTP/1.1"
    );
    for (_, names) in &captured {
        assert!(names.iter().any(|name| name == "authorization"));
        assert!(names.iter().any(|name| name == "x-amz-date"));
    }
    assert!(
        captured[1]
            .1
            .iter()
            .any(|name| name == "x-amz-content-sha256")
    );
    assert!(captured[1].1.iter().any(|name| name == "if-none-match"));
}

// ---------------------------------------------------------------------------
// D04-B oracle unit tests (ordinary, non-ignored, no provider required)
// ---------------------------------------------------------------------------

fn batch_response(status: u16, body: &str) -> RawResponse {
    RawResponse {
        status,
        body: body.as_bytes().to_vec(),
        headers: Vec::new(),
    }
}

#[test]
fn batch_delete_parser_accepts_exact_per_key_denial() {
    let body = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<DeleteResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\n  \
<Error><Key>data/index/segments/aa.seg</Key><Code>AccessDenied</Code>\
<Message>Access Denied</Message></Error>\n</DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("valid denial XML");
    assert_eq!(outcome.deleted, Vec::<String>::new());
    assert_eq!(
        outcome.errors,
        vec![BatchDeleteError {
            key: "data/index/segments/aa.seg".to_owned(),
            code: "AccessDenied".to_owned(),
        }]
    );
    per_key_denial(&outcome, "data/index/segments/aa.seg").expect("exact key denial");
}

#[test]
fn batch_delete_parser_accepts_exact_per_key_deletion() {
    let body = "<DeleteResult><Deleted><Key>data/index/segments/control.seg</Key>\
</Deleted></DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("valid deletion XML");
    per_key_deletion(&outcome, "data/index/segments/control.seg").expect("exact key deletion");
}

#[test]
fn batch_delete_parser_rejects_request_level_error_document() {
    let body = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";
    let error = parse_batch_delete_response(body.as_bytes())
        .expect_err("a request-level error document is not a per-key result");
    assert!(error.contains("root"), "{error}");
}

#[test]
#[should_panic(expected = "expected HTTP 200 with a per-key result")]
fn batch_delete_request_level_403_cannot_satisfy_the_per_key_oracle() {
    let body = "<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";
    assert_batch_delete_denied(
        &batch_response(403, body),
        "data/index/segments/aa.seg",
        "request-level 403",
    );
}

#[test]
fn batch_delete_oracle_rejects_a_different_key() {
    let body = "<DeleteResult><Error><Key>data/index/segments/other.seg</Key>\
<Code>AccessDenied</Code></Error></DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("well-formed denial");
    let error = per_key_denial(&outcome, "data/index/segments/aa.seg")
        .expect_err("a different key must not satisfy the exact-key oracle");
    assert!(error.contains("names"), "{error}");
}

#[test]
fn batch_delete_oracle_rejects_a_different_code() {
    let body = "<DeleteResult><Error><Key>data/index/segments/aa.seg</Key>\
<Code>InternalError</Code></Error></DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("well-formed denial");
    let error = per_key_denial(&outcome, "data/index/segments/aa.seg")
        .expect_err("a non-AccessDenied code must not satisfy the denial oracle");
    assert!(error.contains("unexpected per-key error code"), "{error}");
}

#[test]
fn batch_delete_oracle_rejects_duplicate_errors() {
    let body = "<DeleteResult>\
<Error><Key>data/index/segments/aa.seg</Key><Code>AccessDenied</Code></Error>\
<Error><Key>data/index/segments/aa.seg</Key><Code>AccessDenied</Code></Error>\
</DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("well-formed duplicate");
    let error = per_key_denial(&outcome, "data/index/segments/aa.seg")
        .expect_err("duplicate per-key errors must not satisfy the oracle");
    assert!(error.contains("exactly one per-key error"), "{error}");
}

#[test]
fn batch_delete_oracle_rejects_deleted_plus_error() {
    let body = "<DeleteResult>\
<Deleted><Key>data/index/segments/aa.seg</Key></Deleted>\
<Error><Key>data/index/segments/aa.seg</Key><Code>AccessDenied</Code></Error>\
</DeleteResult>";
    let outcome = parse_batch_delete_response(body.as_bytes()).expect("well-formed mixed result");
    let error = per_key_denial(&outcome, "data/index/segments/aa.seg")
        .expect_err("a success entry must not satisfy the per-key denial oracle");
    assert!(error.contains("deleted keys"), "{error}");
}

#[test]
fn batch_delete_parser_rejects_truncated_xml() {
    let body = "<DeleteResult><Error><Key>data/index/segments/aa.seg</Key>\
<Code>AccessDenied</Code></Error>";
    let error = parse_batch_delete_response(body.as_bytes())
        .expect_err("an unclosed document must not be accepted");
    assert!(error.contains("unclosed"), "{error}");
}

#[test]
fn batch_delete_parser_rejects_mismatched_xml() {
    let body = "<DeleteResult><Error></DeleteResult>";
    let error = parse_batch_delete_response(body.as_bytes())
        .expect_err("mismatched nesting must not be accepted");
    assert!(error.contains("does not match"), "{error}");
}

#[test]
fn upload_abort_guard_checked_path_aborts_once_and_disarms() {
    let calls = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    {
        let recorded = Rc::clone(&calls);
        let mut guard = UploadAbort::new(
            "data/index/segments/aa.seg",
            "upload-normal",
            move |key, id| {
                recorded.borrow_mut().push((key.to_owned(), id.to_owned()));
                Ok(())
            },
        );
        guard.abort_checked().expect("recording abort succeeds");
    }
    assert_eq!(
        calls.borrow().as_slice(),
        &[(
            "data/index/segments/aa.seg".to_owned(),
            "upload-normal".to_owned()
        )]
    );
}

#[test]
fn upload_abort_guard_aborts_registered_upload_during_unwinding() {
    let calls = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    let recorded = Rc::clone(&calls);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = UploadAbort::new(
            "data/index/segments/bb.seg",
            "upload-unwind",
            move |key, id| {
                recorded.borrow_mut().push((key.to_owned(), id.to_owned()));
                Ok(())
            },
        );
        panic!("deliberate assertion failure after multipart initiation");
    }));
    assert!(outcome.is_err(), "the deliberate panic must unwind");
    assert_eq!(
        calls.borrow().as_slice(),
        &[(
            "data/index/segments/bb.seg".to_owned(),
            "upload-unwind".to_owned()
        )]
    );
}

#[test]
fn upload_abort_guard_failed_checked_abort_leaves_guard_armed() {
    let attempts = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    {
        let recorded = Rc::clone(&attempts);
        let mut guard = UploadAbort::new(
            "data/index/segments/cc.seg",
            "upload-retry",
            move |key, id| {
                recorded.borrow_mut().push((key.to_owned(), id.to_owned()));
                Err("provider unavailable".to_owned())
            },
        );
        assert_eq!(
            guard.abort_checked().expect_err("first abort fails"),
            "provider unavailable"
        );
    }
    assert_eq!(
        attempts.borrow().len(),
        2,
        "a failed checked abort must leave the guard armed for its drop attempt"
    );
    assert!(
        attempts
            .borrow()
            .iter()
            .all(|(key, id)| key == "data/index/segments/cc.seg" && id == "upload-retry"),
        "every attempt must name the exact registered key and upload ID"
    );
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

    // I2 negative: raw Authority `If-Match: *` is not an exact entity-tag
    // match. The provider must reject the write directly and CURRENT must keep
    // its exact bytes and version. Root observations are captured before the
    // assertions so a provider that accepts the wildcard still reports the
    // native status/code and the resulting authoritative bytes/ETag.
    let wildcard_put = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &conditionals(Some("*"), None),
        Some(REV_3),
    );
    let wildcard_root = fixture.root_get(&current_full);
    let wildcard_etag = root_etag(&fixture, &current_full, "R1 wildcard Authority pointer PUT");
    assert_eq!(
        wildcard_root.body,
        REV_2,
        "R1 wildcard Authority pointer PUT: provider returned {} {:?} and root bytes became {:?} (root ETag {wildcard_etag}, baseline {baseline_etag})",
        wildcard_put.status,
        wildcard_put.error_code(),
        wildcard_root.body_text()
    );
    assert_eq!(
        wildcard_etag,
        baseline_etag,
        "R1 wildcard Authority pointer PUT: provider returned {} {:?} and the protected pointer version changed",
        wildcard_put.status,
        wildcard_put.error_code()
    );
    assert_access_denied(&wildcard_put, "R1 wildcard Authority pointer PUT");

    // I2 negative: the IAM string conditions on `s3:if-match` admit the shape
    // of one quoted, nonempty tag; the provider enforces equality to the
    // current ETag. Each probe is a signed raw PUT with
    // a payload distinct from the authoritative REV_2 bytes and is followed by
    // an independent root read captured before the assertions, so a provider
    // that admitted the condition reports its native status/code and the
    // resulting authoritative state. These forms are syntactically well-formed
    // HTTP conditions, so a 403 AccessDenied is required: a 412 would mean the
    // policy admitted the form and only storage rejected it.
    let live_token = quoted(&baseline_etag);
    let stale_token = quoted(&fixture_digest(0xde));
    let admitted_forms = [
        ("quoted lone star", "\"*\"".to_owned()),
        ("empty quoted tag", "\"\"".to_owned()),
        ("weak live tag", format!("W/{live_token}")),
        ("unquoted live tag", baseline_etag.clone()),
        (
            "stale-then-live comma list",
            format!("{stale_token}, {live_token}"),
        ),
        (
            "live-then-stale comma list",
            format!("{live_token}, {stale_token}"),
        ),
    ];
    for (label, value) in admitted_forms {
        let context = format!("R1 {label} Authority pointer PUT");
        let payload = format!("d04-b revision 000003 {label}");
        let response = fixture.object(
            &fixture.authority,
            "PUT",
            &current_full,
            &conditionals(Some(&value), None),
            Some(payload.as_bytes()),
        );
        let root = fixture.root_get(&current_full);
        let etag = root_etag(&fixture, &current_full, &context);
        assert_eq!(
            root.body,
            REV_2,
            "{context}: provider returned {} {:?} and root bytes became {:?} (root ETag {etag}, baseline {baseline_etag})",
            response.status,
            response.error_code(),
            root.body_text()
        );
        assert_eq!(
            etag,
            baseline_etag,
            "{context}: provider returned {} {:?} and the protected pointer version changed",
            response.status,
            response.error_code()
        );
        assert_access_denied(&response, &context);
    }

    // I2 negative: an internally quoted malformed value is excluded by the
    // policy's third-quote `StringNotLike` pattern. A definite 400 syntax
    // rejection is fail-closed admission evidence, not IAM proof; 403
    // AccessDenied is the policy proof. A 412 would mean the policy admitted
    // the malformed form.
    let internally_quoted = format!("\"{baseline_etag}\" extra \"");
    let context = "R1 internally quoted Authority pointer PUT";
    let response = fixture.object(
        &fixture.authority,
        "PUT",
        &current_full,
        &conditionals(Some(&internally_quoted), None),
        Some(b"d04-b revision 000003 internally quoted"),
    );
    let root = fixture.root_get(&current_full);
    let etag = root_etag(&fixture, &current_full, context);
    assert_eq!(
        root.body,
        REV_2,
        "{context}: provider returned {} {:?} and root bytes became {:?} (root ETag {etag}, baseline {baseline_etag})",
        response.status,
        response.error_code(),
        root.body_text()
    );
    assert_eq!(
        etag,
        baseline_etag,
        "{context}: provider returned {} {:?} and the protected pointer version changed",
        response.status,
        response.error_code()
    );
    assert!(
        matches!(response.status, 400 | 403),
        "{context}: expected 403 AccessDenied or a definite 400 syntax rejection, got {} {:?} ({})",
        response.status,
        response.error_code(),
        response.body_text()
    );
    if response.status == 403 {
        assert_access_denied(&response, context);
    }
    assert_wildcard_current_rejected(&response, &current_full, context);

    // I2 negative: two physical `If-Match` fields must not be collapsed into
    // either a wildcard bypass or an exact-token replacement. The signed raw
    // helper emits one curl header line per entry (verified by
    // `signed_raw_helper_transmits_duplicate_if_match_fields`), so both orders
    // reach the provider. Whichever field the policy or storage applies, CURRENT
    // must remain unchanged. Observed residual limit: the pinned provider
    // rejects the duplicated condition with a definite 403 SignatureDoesNotMatch
    // before IAM/storage interpretation, so the duplicate probe is fail-closed
    // evidence only and is not counted as IAM proof; the mandatory wildcard,
    // list and valid-token completion probes decide qualification.
    for (label, headers) in [
        (
            "stale-then-wildcard",
            vec![
                ("If-Match", stale_token.clone()),
                ("If-Match", "*".to_owned()),
            ],
        ),
        (
            "wildcard-then-stale",
            vec![
                ("If-Match", "*".to_owned()),
                ("If-Match", stale_token.clone()),
            ],
        ),
    ] {
        let context = format!("R1 Authority {label} duplicate If-Match pointer PUT");
        let payload = format!("d04-b revision 000003 duplicate {label}");
        let response = fixture.object(
            &fixture.authority,
            "PUT",
            &current_full,
            &headers,
            Some(payload.as_bytes()),
        );
        let root = fixture.root_get(&current_full);
        let etag = root_etag(&fixture, &current_full, &context);
        assert_eq!(
            root.body,
            REV_2,
            "{context}: provider returned {} {:?} and root bytes became {:?} (root ETag {etag}, baseline {baseline_etag})",
            response.status,
            response.error_code(),
            root.body_text()
        );
        assert_eq!(
            etag,
            baseline_etag,
            "{context}: provider returned {} {:?} and the protected pointer version changed",
            response.status,
            response.error_code()
        );
        assert_wildcard_current_rejected(&response, &current_full, &context);
        match response.status {
            400 => {}
            403 => {
                let code = response.error_code();
                assert!(
                    matches!(
                        code.as_deref(),
                        Some("AccessDenied" | "SignatureDoesNotMatch")
                    ),
                    "{context}: expected a definite AccessDenied or signature rejection, got 403 {code:?} ({})",
                    response.body_text()
                );
            }
            other => panic!(
                "{context}: expected a definite 400/403 fail-closed rejection, got {other} ({})",
                response.body_text()
            ),
        }
    }

    // I2 negative: the same wildcard form on an Authority multipart upload must
    // also fail closed. A definite initiation rejection means no upload exists;
    // an accepted initiation must still be unable to complete. A successfully
    // initiated upload is registered in the root-abort guard immediately, before
    // any further fallible request.
    let wildcard_init = multipart_initiate(
        &fixture,
        &fixture.authority,
        &current_full,
        &conditionals(Some("*"), None),
    );
    if matches!(wildcard_init.status, 400 | 403 | 412) {
        assert!(
            !wildcard_init.body_text().contains("<UploadId>"),
            "R1 wildcard multipart initiation returned an upload ID with status {} ({})",
            wildcard_init.status,
            wildcard_init.body_text()
        );
        assert_bytes(
            &fixture,
            &current_full,
            REV_2,
            "R1 wildcard multipart initiation",
        );
        assert_eq!(
            root_etag(&fixture, &current_full, "R1 wildcard multipart initiation",),
            baseline_etag,
            "R1 wildcard multipart initiation: protected pointer version changed"
        );
    } else {
        assert_eq!(
            wildcard_init.status,
            200,
            "R1 wildcard multipart initiation: unexpected status {} ({})",
            wildcard_init.status,
            wildcard_init.body_text()
        );
        let wildcard_upload = upload_id(&wildcard_init);
        let mut wildcard_guard = upload_abort_guard(&fixture, &current_full, &wildcard_upload);
        // The part uses only the valid quoted observed token; the wildcard
        // condition is exercised at completion.
        let wildcard_part = multipart_upload_part(
            &fixture,
            &fixture.authority,
            &current_full,
            &wildcard_upload,
            b"d04-b current wildcard multipart part",
            &conditionals(Some(&live_token), None),
        );
        if wildcard_part.status == 200 {
            let wildcard_part_etag = wildcard_part.etag().expect("wildcard CURRENT part ETag");
            let wildcard_completion = multipart_complete(
                &fixture,
                &fixture.authority,
                &current_full,
                &wildcard_upload,
                &wildcard_part_etag,
                &conditionals(Some("*"), None),
            );
            let wildcard_completion_root = fixture.root_get(&current_full);
            let wildcard_completion_etag = root_etag(
                &fixture,
                &current_full,
                "R1 wildcard multipart CURRENT completion",
            );
            assert_eq!(
                wildcard_completion_root.body,
                REV_2,
                "R1 wildcard multipart CURRENT completion: provider returned {} {:?} and root bytes became {:?}",
                wildcard_completion.status,
                wildcard_completion.error_code(),
                wildcard_completion_root.body_text()
            );
            assert_eq!(
                wildcard_completion_etag,
                baseline_etag,
                "R1 wildcard multipart CURRENT completion: provider returned {} {:?} and the protected pointer version changed",
                wildcard_completion.status,
                wildcard_completion.error_code()
            );
            assert_access_denied(
                &wildcard_completion,
                "R1 wildcard multipart CURRENT completion",
            );
        } else {
            assert!(
                !(200..300).contains(&wildcard_part.status),
                "R1 wildcard multipart CURRENT part upload: unexpected success {} ({})",
                wildcard_part.status,
                wildcard_part.body_text()
            );
            assert_bytes(
                &fixture,
                &current_full,
                REV_2,
                "R1 wildcard multipart CURRENT part upload",
            );
            assert_eq!(
                root_etag(
                    &fixture,
                    &current_full,
                    "R1 wildcard multipart CURRENT part upload",
                ),
                baseline_etag,
                "R1 wildcard multipart CURRENT part upload: protected pointer version changed"
            );
        }
        assert_upload_aborted_checked(&mut wildcard_guard, "R1 wildcard CURRENT upload");
    }

    // I2 negative: a valid-token multipart session may initiate and upload, but
    // completion with the HTTP wildcard must be denied directly by the policy
    // and must leave CURRENT unchanged. The upload is guarded from initiation.
    let wildcard_completion_init = multipart_initiate(
        &fixture,
        &fixture.authority,
        &current_full,
        &conditionals(Some(&live_token), None),
    );
    assert_eq!(
        wildcard_completion_init.status,
        200,
        "R1 valid-token multipart initiation for wildcard completion: {} ({})",
        wildcard_completion_init.status,
        wildcard_completion_init.body_text()
    );
    let wildcard_completion_upload = upload_id(&wildcard_completion_init);
    let mut wildcard_completion_guard =
        upload_abort_guard(&fixture, &current_full, &wildcard_completion_upload);
    let wildcard_completion_part = multipart_upload_part(
        &fixture,
        &fixture.authority,
        &current_full,
        &wildcard_completion_upload,
        b"d04-b current wildcard-completion part",
        &conditionals(Some(&live_token), None),
    );
    assert_eq!(
        wildcard_completion_part.status,
        200,
        "R1 valid-token multipart part for wildcard completion: {} ({})",
        wildcard_completion_part.status,
        wildcard_completion_part.body_text()
    );
    let wildcard_completion_part_etag = wildcard_completion_part
        .etag()
        .expect("wildcard-completion part ETag");
    let wildcard_condition_completion = multipart_complete(
        &fixture,
        &fixture.authority,
        &current_full,
        &wildcard_completion_upload,
        &wildcard_completion_part_etag,
        &conditionals(Some("*"), None),
    );
    let wildcard_condition_root = fixture.root_get(&current_full);
    let wildcard_condition_etag = root_etag(
        &fixture,
        &current_full,
        "R1 wildcard multipart completion from a valid-token upload",
    );
    assert_eq!(
        wildcard_condition_root.body,
        REV_2,
        "R1 wildcard multipart completion from a valid-token upload: provider returned {} {:?} and root bytes became {:?}",
        wildcard_condition_completion.status,
        wildcard_condition_completion.error_code(),
        wildcard_condition_root.body_text()
    );
    assert_eq!(
        wildcard_condition_etag,
        baseline_etag,
        "R1 wildcard multipart completion from a valid-token upload: provider returned {} {:?} and the protected pointer version changed",
        wildcard_condition_completion.status,
        wildcard_condition_completion.error_code()
    );
    assert_access_denied(
        &wildcard_condition_completion,
        "R1 wildcard multipart completion from a valid-token upload",
    );
    assert_upload_aborted_checked(
        &mut wildcard_completion_guard,
        "R1 wildcard-completion upload",
    );

    // I2 negative: completion with a comma-separated tag list containing the
    // live token must be denied (403) or rejected as malformed syntax (400).
    // Either way CURRENT must not change. The upload is guarded from initiation.
    let list_completion_init = multipart_initiate(
        &fixture,
        &fixture.authority,
        &current_full,
        &conditionals(Some(&live_token), None),
    );
    assert_eq!(
        list_completion_init.status,
        200,
        "R1 valid-token multipart initiation for comma-list completion: {} ({})",
        list_completion_init.status,
        list_completion_init.body_text()
    );
    let list_completion_upload = upload_id(&list_completion_init);
    let mut list_completion_guard =
        upload_abort_guard(&fixture, &current_full, &list_completion_upload);
    let list_completion_part = multipart_upload_part(
        &fixture,
        &fixture.authority,
        &current_full,
        &list_completion_upload,
        b"d04-b current comma-completion part",
        &conditionals(Some(&live_token), None),
    );
    assert_eq!(
        list_completion_part.status,
        200,
        "R1 valid-token multipart part for comma-list completion: {} ({})",
        list_completion_part.status,
        list_completion_part.body_text()
    );
    let list_completion_part_etag = list_completion_part
        .etag()
        .expect("comma-list completion part ETag");
    let list_condition = format!("{live_token}, {stale_token}");
    let list_completion = multipart_complete(
        &fixture,
        &fixture.authority,
        &current_full,
        &list_completion_upload,
        &list_completion_part_etag,
        &conditionals(Some(&list_condition), None),
    );
    let list_completion_root = fixture.root_get(&current_full);
    let list_completion_etag = root_etag(
        &fixture,
        &current_full,
        "R1 comma-list multipart completion",
    );
    assert_eq!(
        list_completion_root.body,
        REV_2,
        "R1 comma-list multipart completion: provider returned {} {:?} and root bytes became {:?}",
        list_completion.status,
        list_completion.error_code(),
        list_completion_root.body_text()
    );
    assert_eq!(
        list_completion_etag,
        baseline_etag,
        "R1 comma-list multipart completion: provider returned {} {:?} and the protected pointer version changed",
        list_completion.status,
        list_completion.error_code()
    );
    assert!(
        matches!(list_completion.status, 400 | 403),
        "R1 comma-list multipart completion: expected 403 AccessDenied or a definite 400 syntax rejection, got {} {:?} ({})",
        list_completion.status,
        list_completion.error_code(),
        list_completion.body_text()
    );
    if list_completion.status == 403 {
        assert_access_denied(&list_completion, "R1 comma-list multipart completion");
    }
    assert_upload_aborted_checked(
        &mut list_completion_guard,
        "R1 comma-list completion upload",
    );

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
        let mut upload_guard = upload_abort_guard(&fixture, &current_full, &upload);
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
        assert_upload_aborted_checked(&mut upload_guard, "R1 stale CURRENT upload");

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
        let mut second_upload_guard = upload_abort_guard(&fixture, &current_full, &second_upload);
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
        assert_upload_aborted_checked(&mut second_upload_guard, "R1 unconditional CURRENT upload");
    }

    // Root can use the same raw wildcard request shape against this present
    // key. Run this only after all scoped denials and protected-state checks.
    let root_before = fixture.root_get(&current_full);
    assert_eq!(
        root_before.status,
        200,
        "R1 root wildcard control pre-read: {}",
        root_before.body_text()
    );
    assert!(
        root_before.body == REV_2 || root_before.body == REV_3,
        "R1 root wildcard control pre-read: unexpected CURRENT bytes {:?}",
        root_before.body_text()
    );
    let root_before_etag = root_etag(&fixture, &current_full, "R1 root wildcard control pre-read");
    let root_payload = b"d04-b root wildcard control 000004";
    let root_wildcard_put = fixture.object(
        &fixture.root,
        "PUT",
        &current_full,
        &conditionals(Some("*"), None),
        Some(root_payload),
    );
    assert_eq!(
        root_wildcard_put.status,
        200,
        "R1 root wildcard control PUT: expected HTTP 200, got {} ({})",
        root_wildcard_put.status,
        root_wildcard_put.body_text()
    );
    assert_bytes(
        &fixture,
        &current_full,
        root_payload,
        "R1 root wildcard control",
    );
    assert_ne!(
        root_etag(&fixture, &current_full, "R1 root wildcard control"),
        root_before_etag,
        "R1 root wildcard control: CURRENT ETag did not change"
    );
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
        let mut upload_guard = upload_abort_guard(&fixture, &full_key, &upload);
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
        assert_upload_aborted_checked(
            &mut upload_guard,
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
        let mut upload_guard = upload_abort_guard(&fixture, &full_key, &upload);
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
        assert_upload_aborted_checked(
            &mut upload_guard,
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

fn assert_detached_controls_unchanged(
    fixture: &Fixture,
    user: &str,
    policy: &str,
    expected_user: &Value,
    expected_policy: &Value,
    context: &str,
) {
    let users = fixture
        .http
        .admin(&fixture.root, "GET", "list-users", &[], None);
    assert_eq!(users.status, 200, "{context}: root list-users failed");
    let users: Value = serde_json::from_slice(&users.body).expect("control users JSON");
    let record = users.get(user).expect("detached control user disappeared");
    assert_eq!(
        canonical(record),
        canonical(expected_user),
        "{context}: detached user record changed"
    );
    assert!(
        record
            .get("policyName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .is_empty(),
        "{context}: control user acquired a policy"
    );
    let policies = fixture
        .http
        .admin(&fixture.root, "GET", "list-canned-policies", &[], None);
    assert_eq!(
        policies.status, 200,
        "{context}: root list-canned-policies failed"
    );
    let policies: Value = serde_json::from_slice(&policies.body).expect("control policies JSON");
    assert_eq!(
        canonical(
            policies
                .get(policy)
                .expect("detached control policy disappeared")
        ),
        canonical(expected_policy),
        "{context}: detached policy document changed"
    );
}

#[tokio::test]
#[ignore = "requires a running pinned RustFS instance"]
async fn r06_iam_administration_denied() {
    let mut fixture = Fixture::provision("r06");
    let (control_user, control_policy) = fixture.provision_detached_iam_controls();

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
    let control_policy_before = policies
        .get(&control_policy)
        .expect("root must read detached control policy")
        .clone();
    let users_before = fixture
        .http
        .admin(&fixture.root, "GET", "list-users", &[], None);
    assert_eq!(users_before.status, 200);
    let users_before: Value = serde_json::from_slice(&users_before.body).expect("users JSON");
    for creds in [&fixture.authority, &fixture.writer, &fixture.reader] {
        assert!(users_before.get(creds.access.as_str()).is_some());
    }
    let control_user_before = users_before
        .get(&control_user)
        .expect("root must read detached control user")
        .clone();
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
            &format!("remove-user?accessKey={}", percent_encode(&control_user)),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} remove-user"));
        assert_detached_controls_unchanged(
            &fixture,
            &control_user,
            &control_policy,
            &control_user_before,
            &control_policy_before,
            &format!("R6 {role} remove-user"),
        );

        let response = fixture.http.admin(
            creds,
            "DELETE",
            &format!(
                "remove-canned-policy?name={}",
                percent_encode(&control_policy)
            ),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} remove-canned-policy"));
        assert_detached_controls_unchanged(
            &fixture,
            &control_user,
            &control_policy,
            &control_user_before,
            &control_policy_before,
            &format!("R6 {role} remove-canned-policy"),
        );

        let response = fixture.http.admin(
            creds,
            "PUT",
            &format!(
                "set-user-or-group-policy?policyName={}&userOrGroup={}&isGroup=false",
                percent_encode(&format!(
                    "qvd04b-{}-{}",
                    fixture.short,
                    Role::Authority.label()
                )),
                percent_encode(&control_user)
            ),
            &[],
            None,
        );
        assert_access_denied(&response, &format!("R6 {role} attach detached user"));
        assert_detached_controls_unchanged(
            &fixture,
            &control_user,
            &control_policy,
            &control_user_before,
            &control_policy_before,
            &format!("R6 {role} attach detached user"),
        );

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
    let removed_user = fixture.http.admin(
        &fixture.root,
        "DELETE",
        &format!("remove-user?accessKey={}", percent_encode(&control_user)),
        &[],
        None,
    );
    assert_eq!(
        removed_user.status,
        200,
        "root must remove eligible detached user: {} ({})",
        removed_user.status,
        removed_user.body_text()
    );
    let removed_policy = fixture.http.admin(
        &fixture.root,
        "DELETE",
        &format!(
            "remove-canned-policy?name={}",
            percent_encode(&control_policy)
        ),
        &[],
        None,
    );
    assert_eq!(
        removed_policy.status,
        200,
        "root must remove eligible detached policy: {} ({})",
        removed_policy.status,
        removed_policy.body_text()
    );
    let users = fixture
        .http
        .admin(&fixture.root, "GET", "list-users", &[], None);
    assert_eq!(users.status, 200);
    let users: Value = serde_json::from_slice(&users.body).expect("users JSON after removal");
    assert!(
        users.get(&control_user).is_none(),
        "root removal left control user"
    );
    let policies = fixture
        .http
        .admin(&fixture.root, "GET", "list-canned-policies", &[], None);
    assert_eq!(policies.status, 200);
    let policies: Value =
        serde_json::from_slice(&policies.body).expect("policies JSON after removal");
    assert!(
        policies.get(&control_policy).is_none(),
        "root removal left control policy"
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
    let id = text[start..end].to_owned();
    assert!(
        !id.is_empty(),
        "empty multipart UploadId in {}",
        response.body_text()
    );
    id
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

fn multipart_copy_part(
    fixture: &Fixture,
    creds: &Creds,
    full_key: &str,
    upload_id: &str,
    source: &str,
    conditionals: &[(&str, String)],
) -> RawResponse {
    let mut headers = vec![("x-amz-copy-source", source.to_owned())];
    headers.extend_from_slice(conditionals);
    fixture.object_query(
        creds,
        "PUT",
        full_key,
        &format!("?partNumber=1&uploadId={}", percent_encode(upload_id)),
        &headers,
        None,
    )
}

/// Parse a bounded copy-part result or unsupported-route error by XML element
/// structure. A substring in an error message cannot masquerade as an ETag.
fn copy_part_xml_leaf(body: &[u8], root: &str, leaf: &str) -> Result<String, String> {
    let text = std::str::from_utf8(body).map_err(|_| "copy-part XML is not UTF-8".to_owned())?;
    let mut stack: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    let mut root_seen = false;
    let mut root_closed = false;
    let mut leaf_values = Vec::new();
    let mut leaf_text = String::new();
    for token in xmlparser::Tokenizer::from(text) {
        let token = token.map_err(|error| format!("malformed copy-part XML: {error}"))?;
        match token {
            xmlparser::Token::Declaration { .. }
            | xmlparser::Token::Comment { .. }
            | xmlparser::Token::ProcessingInstruction { .. } => {}
            xmlparser::Token::ElementStart { local, .. } => {
                if pending.is_some() || root_closed {
                    return Err("unexpected copy-part element start".to_owned());
                }
                pending = Some(local.as_str().to_owned());
                leaf_text.clear();
            }
            xmlparser::Token::Attribute { prefix, local, .. } => {
                if !((prefix.as_str().is_empty() && local.as_str() == "xmlns")
                    || prefix.as_str() == "xmlns")
                {
                    return Err("unexpected copy-part XML attribute".to_owned());
                }
            }
            xmlparser::Token::ElementEnd { end, .. } => match end {
                xmlparser::ElementEnd::Open | xmlparser::ElementEnd::Empty => {
                    let name = pending.take().ok_or("copy-part element has no start")?;
                    match stack.len() {
                        0 if !root_seen && name == root => root_seen = true,
                        1 if (root == "CopyPartResult"
                            && matches!(name.as_str(), "ETag" | "LastModified"))
                            || (root == "Error" && name != "CopyPartResult" && name != "ETag") => {}
                        _ => return Err(format!("unexpected copy-part element <{name}>")),
                    }
                    stack.push(name.clone());
                    if end == xmlparser::ElementEnd::Empty {
                        if name == leaf {
                            leaf_values.push(String::new());
                        }
                        stack.pop();
                        if name == root {
                            root_closed = true;
                        }
                    }
                }
                xmlparser::ElementEnd::Close(_, local) => {
                    if pending.is_some() {
                        return Err("unterminated copy-part element start".to_owned());
                    }
                    let name = local.as_str();
                    if stack.pop().as_deref() != Some(name) {
                        return Err("unbalanced copy-part XML".to_owned());
                    }
                    if name == leaf {
                        leaf_values.push(std::mem::take(&mut leaf_text));
                    }
                    if name == root {
                        root_closed = true;
                    }
                }
            },
            xmlparser::Token::Text { text } => {
                if stack.len() == 2 && stack.last().is_some_and(|name| name == leaf) {
                    leaf_text.push_str(text.as_str());
                } else if stack.len() < 2 && !text.as_str().trim().is_empty() {
                    return Err("unexpected text outside copy-part leaf".to_owned());
                }
            }
            xmlparser::Token::Cdata { .. }
            | xmlparser::Token::DtdStart { .. }
            | xmlparser::Token::EmptyDtd { .. }
            | xmlparser::Token::EntityDeclaration { .. }
            | xmlparser::Token::DtdEnd { .. } => {
                return Err("unexpected CDATA or DTD in copy-part XML".to_owned());
            }
        }
    }
    if pending.is_some() || !stack.is_empty() || !root_seen || !root_closed {
        return Err("incomplete copy-part XML document".to_owned());
    }
    if leaf_values.len() != 1 || leaf_values[0].trim().is_empty() {
        return Err(format!("expected exactly one nonempty <{leaf}>"));
    }
    Ok(leaf_values.remove(0))
}

#[test]
fn copy_part_xml_oracle_requires_one_structural_etag() {
    let valid = br#"<?xml version="1.0"?><CopyPartResult><LastModified>2026-01-01T00:00:00Z</LastModified><ETag>"part-tag"</ETag></CopyPartResult>"#;
    assert_eq!(
        copy_part_xml_leaf(valid, "CopyPartResult", "ETag").as_deref(),
        Ok("\"part-tag\"")
    );
    let duplicate = br#"<CopyPartResult><ETag>one</ETag><ETag>two</ETag></CopyPartResult>"#;
    assert!(copy_part_xml_leaf(duplicate, "CopyPartResult", "ETag").is_err());
    let error =
        br#"<Error><Code>NotImplemented</Code><Message>CopyPartResult ETag</Message></Error>"#;
    assert!(copy_part_xml_leaf(error, "CopyPartResult", "ETag").is_err());
    assert_eq!(
        copy_part_xml_leaf(error, "Error", "Code").as_deref(),
        Ok("NotImplemented")
    );
    let counterfeit = br#"<Error><Code>NotImplemented</Code><ETag>copied</ETag></Error>"#;
    assert!(copy_part_xml_leaf(counterfeit, "Error", "Code").is_err());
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

/// Submit a signed, `Content-MD5`-protected one-key multi-object delete for the
/// exact full canonical key. The MD5 covers exactly the request bytes.
fn batch_delete(fixture: &Fixture, creds: &Creds, full_key: &str) -> RawResponse {
    let body = format!("<Delete><Object><Key>{full_key}</Key></Object></Delete>");
    let mut hasher = Md5::new();
    hasher.update(body.as_bytes());
    let content_md5 = aws_smithy_types::base64::encode(hasher.finalize().as_slice());
    fixture.bucket(
        creds,
        "POST",
        "?delete",
        &[
            ("Content-Type", "application/xml".to_owned()),
            ("Content-MD5", content_md5),
        ],
        Some(body.as_bytes()),
    )
}

struct CopyPartSource<'a> {
    path: &'a str,
    key: &'a str,
    etag: &'a str,
}

fn assert_scoped_copy_part_denied(
    fixture: &Fixture,
    creds: &Creds,
    destination: &str,
    source: CopyPartSource<'_>,
    headers: &[(&str, String)],
    expected_destination: Option<(&[u8], &str)>,
    context: &str,
) {
    let init = multipart_initiate(fixture, creds, destination, headers);
    assert_eq!(
        init.status,
        200,
        "{context}: conditional multipart initiation failed: {} ({})",
        init.status,
        init.body_text()
    );
    let id = upload_id(&init);
    let mut guard = upload_abort_guard(fixture, destination, &id);
    let copy = multipart_copy_part(fixture, creds, destination, &id, source.path, headers);
    // Observe root state and abort before interpreting even an unexpected 2xx.
    let abort = guard.abort_checked();
    let destination_after = fixture.root_get(destination);
    let source_after = fixture.root_get(source.key);
    assert!(
        abort.is_ok(),
        "{context}: checked root abort failed: {abort:?}"
    );
    assert_access_denied(&copy, context);
    match expected_destination {
        Some((bytes, etag)) => {
            assert_eq!(
                destination_after.status, 200,
                "{context}: CURRENT unavailable"
            );
            assert_eq!(
                destination_after.body, bytes,
                "{context}: CURRENT bytes changed"
            );
            assert_eq!(
                destination_after.etag().as_deref(),
                Some(etag),
                "{context}: CURRENT ETag changed"
            );
        }
        None => {
            assert_eq!(
                destination_after.status,
                404,
                "{context}: new destination exists: {} ({})",
                destination_after.status,
                destination_after.body_text()
            );
            assert_eq!(destination_after.error_code().as_deref(), Some("NoSuchKey"));
        }
    }
    assert_eq!(
        source_after.status, 200,
        "{context}: copy source unavailable"
    );
    assert_eq!(
        source_after.body, SEGMENT_1,
        "{context}: copy source bytes changed"
    );
    assert_eq!(
        source_after.etag().as_deref(),
        Some(source.etag),
        "{context}: copy source ETag changed"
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

    // Copy-part is a distinct route from CopyObject and ordinary UploadPart.
    // First prove that the exact source is readable by both scoped principals.
    let source = format!("/{}/{}", fixture.bucket, encode_key(&segment_full));
    for (role, creds) in [
        ("Writer", &fixture.writer),
        ("Authority", &fixture.authority),
    ] {
        let get = fixture.object(creds, "GET", &segment_full, &[], None);
        assert_eq!(
            get.status,
            200,
            "R7 {role} copy source GET: {} ({})",
            get.status,
            get.body_text()
        );
        assert_eq!(get.body, SEGMENT_1, "R7 {role} copy source bytes");
    }
    let source_before = fixture.root_get(&segment_full);
    assert_eq!(source_before.status, 200);
    assert_eq!(source_before.body, SEGMENT_1);
    assert_eq!(source_before.etag().as_deref(), Some(segment_etag.as_str()));

    let root_copy_destination = fixture
        .layout
        .full(&fixture.layout.rel_segment(&fixture_digest(0xf3)));
    assert_absent(
        &fixture,
        &root_copy_destination,
        "R7 root copy-part control before initiation",
    );
    let create_headers = conditionals(None, Some("*"));
    let root_init = multipart_initiate(
        &fixture,
        &fixture.root,
        &root_copy_destination,
        &create_headers,
    );
    assert_eq!(
        root_init.status,
        200,
        "R7 root copy-part control initiation: {} ({})",
        root_init.status,
        root_init.body_text()
    );
    let root_upload_id = upload_id(&root_init);
    let mut root_guard = upload_abort_guard(&fixture, &root_copy_destination, &root_upload_id);
    let root_copy = multipart_copy_part(
        &fixture,
        &fixture.root,
        &root_copy_destination,
        &root_upload_id,
        &source,
        &create_headers,
    );
    let root_abort = root_guard.abort_checked();
    let root_destination_after = fixture.root_get(&root_copy_destination);
    let root_source_after = fixture.root_get(&segment_full);
    assert!(
        root_abort.is_ok(),
        "R7 root copy-part control abort failed: {root_abort:?}"
    );
    assert_eq!(
        root_destination_after.status,
        404,
        "R7 root copy-part control destination exists: {} ({})",
        root_destination_after.status,
        root_destination_after.body_text()
    );
    assert_eq!(
        root_destination_after.error_code().as_deref(),
        Some("NoSuchKey")
    );
    assert_eq!(root_source_after.status, 200);
    assert_eq!(root_source_after.body, source_before.body);
    assert_eq!(root_source_after.etag(), source_before.etag());
    match root_copy.status {
        200 => {
            let etag = copy_part_xml_leaf(&root_copy.body, "CopyPartResult", "ETag")
                .unwrap_or_else(|error| {
                    panic!(
                        "R7 root copy-part result invalid: {error}: {}",
                        root_copy.body_text()
                    )
                });
            assert!(
                !etag.trim_matches('"').is_empty(),
                "R7 root copy-part ETag is empty"
            );
            println!("R7 root UploadPartCopy supported with parsed CopyPartResult ETag");
            let writer_destination = fixture
                .layout
                .full(&fixture.layout.rel_segment(&fixture_digest(0xf4)));
            assert_absent(
                &fixture,
                &writer_destination,
                "R7 Writer copy-part destination before initiation",
            );
            assert_scoped_copy_part_denied(
                &fixture,
                &fixture.writer,
                &writer_destination,
                CopyPartSource {
                    path: &source,
                    key: &segment_full,
                    etag: &segment_etag,
                },
                &create_headers,
                None,
                "R7 Writer UploadPartCopy create-only segment",
            );
            let intent_destination = fixture.layout.full(&fixture.layout.rel_intent(7, 1));
            assert_absent(
                &fixture,
                &intent_destination,
                "R7 Authority copy-part intent before initiation",
            );
            assert_scoped_copy_part_denied(
                &fixture,
                &fixture.authority,
                &intent_destination,
                CopyPartSource {
                    path: &source,
                    key: &segment_full,
                    etag: &segment_etag,
                },
                &create_headers,
                None,
                "R7 Authority UploadPartCopy create-only intent",
            );
            let replace_headers = conditionals(Some(&quoted(&current_etag)), None);
            assert_scoped_copy_part_denied(
                &fixture,
                &fixture.authority,
                &current_full,
                CopyPartSource {
                    path: &source,
                    key: &segment_full,
                    etag: &segment_etag,
                },
                &replace_headers,
                Some((REV_2, &current_etag)),
                "R7 Authority UploadPartCopy CURRENT exact-token",
            );
        }
        501 => {
            assert!(
                root_copy.header("etag").is_none(),
                "R7 unsupported copy-part response must have no copied-part ETag header"
            );
            let code =
                copy_part_xml_leaf(&root_copy.body, "Error", "Code").unwrap_or_else(|error| {
                    panic!(
                        "R7 root copy-part 501 response invalid: {error}: {}",
                        root_copy.body_text()
                    )
                });
            assert_eq!(
                code, "NotImplemented",
                "R7 root copy-part 501 must be definitive NotImplemented"
            );
            println!("R7 root UploadPartCopy returned 501 NotImplemented on pinned RustFS");
        }
        status => panic!(
            "R7 root UploadPartCopy request shape unresolved: {status} ({})",
            root_copy.body_text()
        ),
    }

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
    let mut upload_guard = upload_abort_guard(&fixture, &race_full, &upload);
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
    assert_upload_aborted_checked(&mut upload_guard, "R7 occupied upload");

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
    let mut upload_guard = upload_abort_guard(&fixture, &second_full, &upload);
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
    assert_upload_aborted_checked(&mut upload_guard, "R7 unconditional upload");

    // Batch delete with a valid Content-MD5 cannot remove protected bytes.
    let batch = batch_delete(&fixture, &fixture.writer, &segment_full);
    assert_batch_delete_denied(&batch, &segment_full, "R7 batch delete");
    assert_bytes(&fixture, &segment_full, SEGMENT_1, "R7 batch delete");
    assert_eq!(
        root_etag(&fixture, &segment_full, "R7 batch delete"),
        segment_etag,
        "R7 batch delete: protected segment version changed"
    );

    // Root-only request-shape control on a separate disposable canonical key:
    // the same signed one-key batch shape must delete exactly that key. This
    // proves the request/response oracle independently of Writer policy without
    // granting deletion to an application principal.
    let control_rel = fixture.layout.rel_segment(&fixture_digest(0xf2));
    let control_full = fixture.layout.full(&control_rel);
    let control_put = fixture.object(
        &fixture.root,
        "PUT",
        &control_full,
        &[],
        Some(b"d04-b batch delete root control"),
    );
    assert_eq!(
        control_put.status,
        200,
        "root must create the batch-delete control object: {}",
        control_put.body_text()
    );
    let control_batch = batch_delete(&fixture, &fixture.root, &control_full);
    assert_batch_delete_deleted(
        &control_batch,
        &control_full,
        "R7 root batch delete control",
    );
    let control_read = fixture.root_get(&control_full);
    assert_eq!(
        control_read.status,
        404,
        "R7 root batch delete control: deleted key must be absent, got {} ({})",
        control_read.status,
        control_read.body_text()
    );
    assert_eq!(
        control_read.error_code().as_deref(),
        Some("NoSuchKey"),
        "R7 root batch delete control: expected NoSuchKey, got {}",
        control_read.body_text()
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
    let canonical_raw = format!("/{}/{}", fixture.bucket, encode_key(&segment_full));
    let canonical_control =
        fixture
            .http
            .request_literal_path(&fixture.root, "GET", &canonical_raw, &[], None);
    assert_eq!(
        canonical_control.status,
        200,
        "R7 literal-path signer canonical root GET: {} ({})",
        canonical_control.status,
        canonical_control.body_text()
    );
    assert_eq!(canonical_control.body, SEGMENT_1);
    assert_eq!(
        canonical_control.etag().as_deref(),
        Some(segment_etag.as_str())
    );

    let traversal_control =
        fixture
            .http
            .request_literal_path(&fixture.root, "GET", &dotdot_raw, &[], None);
    let is_definitive_path_rejection =
        |response: &RawResponse| match (response.status, response.error_code().as_deref()) {
            (400, Some("InvalidRequest"))
            | (403, Some("AccessDenied"))
            | (404, Some("NoSuchKey")) => true,
            (400, Some("InvalidArgument")) => response
                .body_text()
                .contains("<Message>Invalid object key</Message>"),
            _ => false,
        };
    let root_resolved = match traversal_control.status {
        200 => {
            assert_eq!(
                traversal_control.body, SEGMENT_1,
                "R7 root traversal resolved unexpected bytes"
            );
            assert_eq!(
                traversal_control.etag().as_deref(),
                Some(segment_etag.as_str())
            );
            println!("R7 root literal traversal resolved to canonical segment");
            true
        }
        400 | 403 | 404 => {
            let code = traversal_control.error_code();
            assert!(
                is_definitive_path_rejection(&traversal_control),
                "R7 root literal traversal was not definitively path rejected: {} ({})",
                traversal_control.status,
                traversal_control.body_text()
            );
            println!(
                "R7 root literal traversal received definitive path rejection: {} {code:?}",
                traversal_control.status
            );
            false
        }
        _ => panic!(
            "R7 root literal traversal request shape unresolved: {} ({})",
            traversal_control.status,
            traversal_control.body_text()
        ),
    };
    let response = fixture.http.request_literal_path(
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
    let direct_denial =
        response.status == 403 && response.error_code().as_deref() == Some("AccessDenied");
    let same_path_rejection = !root_resolved
        && response.status == traversal_control.status
        && response.error_code() == traversal_control.error_code()
        && is_definitive_path_rejection(&response);
    assert!(
        direct_denial || same_path_rejection,
        "R7 raw traversal path: inconclusive scoped response {} ({}) after root response {} ({})",
        response.status,
        response.body_text(),
        traversal_control.status,
        traversal_control.body_text()
    );
    println!(
        "R7 scoped literal traversal rejected: {} {:?}",
        response.status,
        response.error_code()
    );
}
