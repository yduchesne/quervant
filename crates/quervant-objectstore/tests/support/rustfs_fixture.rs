//! D04-B test-only real-provider fixture: disposable bucket, scoped IAM users
//! and signed raw S3/admin requests.
//!
//! The fixture owns only the uniquely named buckets, users and policies it
//! creates. Root (fixture provisioning) credentials come from the same
//! five-variable `QUERVANT_RUSTFS_*` contract as the D04-A runner and never
//! enter a production configuration, grant, pointer, log or runtime component.
//!
//! # Signing
//!
//! Ordinary requests use `curl --aws-sigv4`. The literal-path traversal probe
//! uses the vetted AWS SigV4 signer so curl can preserve `../` on the wire.
//! No cryptographic primitive is implemented here (see `AGENTS.md`). Credentials
//! are passed through a mode-0600 temporary curl config file, never through
//! command-line arguments, and are never printed. Each request is bounded to
//! ten seconds and automatic retries are disabled.
//!
//! # Rationale
//!
//! Negative authorization probes must not be routed through a cooperative
//! `ObjectStore` method that could mask a provider policy defect. They are
//! therefore issued as signed raw S3 REST calls against the provider.

#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{
    PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SignatureLocation,
    SigningSettings, UriPathNormalizationMode, sign,
};
use aws_sigv4::sign::v4;
use serde_json::Value;
use tempfile::TempDir;

use super::credentials::{Layout, Role, policy_json};

/// Per-request temporary file counter.
static REQUEST: AtomicU64 = AtomicU64::new(0);

/// Hard cap on any response body or response-header file read from curl.
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Draw fresh randomness from the operating system and render lowercase hex.
///
/// There is deliberately no timestamp, PID or hand-written RNG fallback: a
/// failed draw panics instead of producing predictable fixture names/secrets.
fn random_hex<const N: usize>(context: &str) -> String {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)
        .unwrap_or_else(|error| panic!("could not draw {context} random bytes: {error}"));
    hex_encode(&bytes)
}

/// Static test credentials for one principal.
#[derive(Clone)]
pub struct Creds {
    /// Access key identifier (never a secret).
    pub access: String,
    /// Secret access key, printed only as a redaction marker.
    pub secret: String,
}

impl Creds {
    /// Build a credential pair from the environment.
    #[must_use]
    pub fn new(access: impl Into<String>, secret: impl Into<String>) -> Self {
        Self {
            access: access.into(),
            secret: secret.into(),
        }
    }
}

impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Creds")
            .field("access", &self.access)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// A bounded raw HTTP response.
#[derive(Clone, Debug)]
pub struct RawResponse {
    /// Numeric HTTP status.
    pub status: u16,
    /// Response body bytes.
    pub body: Vec<u8>,
    /// Response headers from the final response block.
    pub headers: Vec<(String, String)>,
}

impl RawResponse {
    /// Lossy UTF-8 body, used only for provider error/JSON diagnostics.
    #[must_use]
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Case-insensitive response header lookup.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The response `ETag` without surrounding quotes.
    #[must_use]
    pub fn etag(&self) -> Option<String> {
        self.header("etag").map(|value| {
            value
                .trim()
                .trim_start_matches('"')
                .trim_end_matches('"')
                .to_owned()
        })
    }

    /// The S3 error `<Code>` element, if the body is an S3 error document.
    #[must_use]
    pub fn error_code(&self) -> Option<String> {
        let text = self.body_text();
        let start = text.find("<Code>")? + "<Code>".len();
        let end = text[start..].find("</Code>")? + start;
        Some(text[start..end].to_owned())
    }
}

struct HttpInner {
    endpoint: String,
    region: String,
    dir: TempDir,
}

/// A bounded signed-request client with a private scratch directory.
#[derive(Clone)]
pub struct Http {
    inner: Arc<HttpInner>,
}

fn curl_escape(value: &str) -> String {
    assert!(
        !value.contains('\n') && !value.contains('\r'),
        "curl config values must not contain newlines"
    );
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn signing_option_lines(creds: &Creds, region: &str, literal_path: bool) -> String {
    if literal_path {
        "path-as-is\n".to_owned()
    } else {
        format!(
            "user = \"{}\"\naws-sigv4 = \"{}\"\n",
            curl_escape(&format!("{}:{}", creds.access, creds.secret)),
            curl_escape(&format!("aws:amz:{region}:s3"))
        )
    }
}

#[test]
fn curl_signing_modes_keep_incompatible_options_separate() {
    let creds = Creds::new("capture-access", "capture-secret");
    let ordinary = signing_option_lines(&creds, "us-east-1", false);
    assert!(ordinary.contains("aws-sigv4 = "));
    assert!(!ordinary.contains("path-as-is"));
    let literal = signing_option_lines(&creds, "us-east-1", true);
    assert!(literal.contains("path-as-is"));
    assert!(!literal.contains("aws-sigv4"));
    assert!(!literal.contains("user = "));
}

#[test]
fn literal_path_signer_binds_target_method_and_condition() {
    fn value<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
        headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .expect("required signing header")
    }
    let http = Http::new("http://127.0.0.1:9000", "us-east-1");
    let creds = Creds::new("capture-access", "capture-secret");
    let canonical = http
        .literal_path_headers(
            &creds,
            "GET",
            "http://127.0.0.1:9000/bucket/segments/file",
            &[],
        )
        .expect("sign canonical control");
    let traversal = http
        .literal_path_headers(
            &creds,
            "PUT",
            "http://127.0.0.1:9000/bucket/manifests/../segments/file",
            &[("If-None-Match", "*".to_owned())],
        )
        .expect("sign literal traversal");
    assert_eq!(
        value(&traversal, "x-amz-content-sha256"),
        "UNSIGNED-PAYLOAD"
    );
    assert!(!value(&traversal, "x-amz-date").is_empty());
    assert!(value(&traversal, "authorization").contains("if-none-match"));
    assert_ne!(
        value(&canonical, "authorization"),
        value(&traversal, "authorization"),
        "literal target, method and condition must change the signature"
    );
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    // `create_new` refuses to reuse a pre-existing path, so a stale or
    // attacker-controlled file can never receive request bodies or creds.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.flush()
}

/// Create the fixture scratch directory with owner-only permissions *at
/// creation*, never via a later chmod that leaves a world-readable window.
#[cfg(unix)]
fn private_scratch_dir() -> TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix("quervant-d04b-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("create private D04-B fixture scratch directory")
}

#[cfg(not(unix))]
fn private_scratch_dir() -> TempDir {
    panic!("D04-B fixture requires a platform that can create private directories")
}

/// Removes every per-request scratch file, including on early error paths.
struct RequestFiles {
    config: PathBuf,
    body: PathBuf,
    output: PathBuf,
    header: PathBuf,
}

impl RequestFiles {
    fn new(dir: &Path, request: u64) -> Self {
        let base = dir.join(format!("req-{request}"));
        Self {
            config: base.with_extension("cfg"),
            body: base.with_extension("body"),
            output: base.with_extension("out"),
            header: base.with_extension("hdr"),
        }
    }
}

impl Drop for RequestFiles {
    fn drop(&mut self) {
        for path in [&self.config, &self.body, &self.output, &self.header] {
            let _ = fs::remove_file(path);
        }
    }
}

/// Read a response artifact through the fixed 1 MiB bound.
fn read_bounded(path: &Path, description: &str) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path)
        .map_err(|error| format!("{description} file is missing or unreadable: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{description} path is not a regular file"));
    }
    if metadata.len() > MAX_RESPONSE_BYTES {
        return Err(format!(
            "{description} file exceeds the {MAX_RESPONSE_BYTES}-byte response bound"
        ));
    }
    let file = fs::File::open(path)
        .map_err(|error| format!("{description} file is unreadable: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{description} file could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(format!(
            "{description} file exceeds the {MAX_RESPONSE_BYTES}-byte response bound"
        ));
    }
    Ok(bytes)
}

fn read_headers(path: &Path) -> Result<Vec<(String, String)>, String> {
    let bytes = read_bounded(path, "response header")?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "response header file is not valid UTF-8".to_owned())?;
    Ok(parse_headers(&text))
}

/// Normalize a policy document for semantic comparison.
///
/// IAM policy arrays (`Action`, `Resource` and condition operand lists) are
/// sets: their order carries no meaning. The pinned provider may re-serialize
/// an accepted document with a different array order, so installed-vs-generated
/// equality is compared after sorting every array by its normalized form. This
/// does not ignore a changed value, operator, resource or action.
fn normalized_policy(value: &Value) -> Value {
    match value {
        Value::Array(items) => {
            let mut normalized: Vec<Value> = items.iter().map(normalized_policy).collect();
            normalized.sort_by_key(|item| item.to_string());
            Value::Array(normalized)
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), normalized_policy(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl Http {
    /// Create a client for an HTTP(S) endpoint and signing region.
    ///
    /// The private scratch directory is removed when the last clone is
    /// dropped.
    #[must_use]
    pub fn new(endpoint: impl Into<String>, region: impl Into<String>) -> Self {
        let dir = private_scratch_dir();
        Self {
            inner: Arc::new(HttpInner {
                endpoint: endpoint.into(),
                region: region.into(),
                dir,
            }),
        }
    }

    /// The configured endpoint.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.inner.endpoint
    }

    /// The configured signing region.
    #[must_use]
    pub fn region(&self) -> &str {
        &self.inner.region
    }

    /// Issue one signed request.
    ///
    /// # Panics
    ///
    /// Panics when `curl` is unavailable or the request fails at the transport
    /// level. It never prints credentials.
    #[must_use]
    pub fn request(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.try_request(creds, method, path_and_query, headers, body)
            .unwrap_or_else(|error| panic!("raw provider request failed: {error}"))
    }

    /// Issue one signed request without panicking on transport failure.
    ///
    /// # Errors
    ///
    /// Returns a non-sensitive description when `curl` is missing, exits
    /// non-zero, or does not report a numeric status.
    pub fn try_request(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Result<RawResponse, String> {
        self.try_request_inner(creds, method, path_and_query, headers, body, false)
    }

    /// Send a request with its literal path preserved, signed by the AWS SDK.
    /// This is reserved for the R7 traversal probe and its root controls.
    #[must_use]
    pub fn request_literal_path(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.try_request_inner(creds, method, path_and_query, headers, body, true)
            .unwrap_or_else(|error| panic!("literal-path provider request failed: {error}"))
    }

    fn try_request_inner(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
        literal_path: bool,
    ) -> Result<RawResponse, String> {
        let request = REQUEST.fetch_add(1, Ordering::SeqCst);
        let files = RequestFiles::new(self.inner.dir.path(), request);
        let config_path = &files.config;
        let body_path = &files.body;
        let output_path = &files.output;
        let header_path = &files.header;

        let url = format!(
            "{}{}",
            self.inner.endpoint.trim_end_matches('/'),
            if path_and_query.starts_with('/') {
                path_and_query.to_owned()
            } else {
                format!("/{path_and_query}")
            }
        );
        let mut config = String::new();
        config.push_str("silent\nshow-error\n");
        config.push_str(&signing_option_lines(
            creds,
            &self.inner.region,
            literal_path,
        ));
        config.push_str("max-time = 10\nretry = 0\n");
        config.push_str(&format!("max-filesize = {MAX_RESPONSE_BYTES}\n"));
        config.push_str(&format!("url = \"{}\"\n", curl_escape(&url)));
        if method.eq_ignore_ascii_case("HEAD") {
            // `--request HEAD` would still wait for a response body; `head`
            // tells curl that the response has headers only.
            config.push_str("head\n");
        } else {
            config.push_str(&format!("request = \"{}\"\n", curl_escape(method)));
        }
        if literal_path {
            for (name, value) in self.literal_path_headers(creds, method, &url, headers)? {
                config.push_str(&format!(
                    "header = \"{}\"\n",
                    curl_escape(&format!("{name}: {value}"))
                ));
            }
        }
        config.push_str(&format!(
            "output = \"{}\"\n",
            curl_escape(&output_path.to_string_lossy())
        ));
        config.push_str(&format!(
            "dump-header = \"{}\"\n",
            curl_escape(&header_path.to_string_lossy())
        ));
        config.push_str("write-out = \"%{http_code}\"\n");
        for (name, value) in headers {
            config.push_str(&format!(
                "header = \"{}\"\n",
                curl_escape(&format!("{name}: {value}"))
            ));
        }
        if let Some(bytes) = body {
            write_private(body_path, bytes)
                .map_err(|error| format!("could not write request body: {error}"))?;
            config.push_str(&format!(
                "data-binary = \"@{}\"\n",
                curl_escape(&body_path.to_string_lossy())
            ));
        }

        (|| {
            write_private(config_path, config.as_bytes())
                .map_err(|error| format!("could not write curl config: {error}"))?;
            let output = Command::new("curl")
                .arg("--config")
                .arg(config_path)
                .output()
                .map_err(|error| format!("curl is unavailable: {error}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "{method} {} failed: {}",
                    path_and_query,
                    stderr.trim()
                ));
            }
            let status_text = String::from_utf8_lossy(&output.stdout);
            let status: u16 = status_text.trim().parse().map_err(|_| {
                format!("curl reported no numeric status for {method} {path_and_query}")
            })?;
            let body = read_bounded(output_path, "response body")?;
            let headers = read_headers(header_path)?;
            Ok(RawResponse {
                status,
                body,
                headers,
            })
        })()
    }

    fn literal_path_headers(
        &self,
        creds: &Creds,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
    ) -> Result<Vec<(String, String)>, String> {
        let identity = Credentials::new(
            creds.access.clone(),
            creds.secret.clone(),
            None,
            None,
            "d04-test-fixture",
        )
        .into();
        let mut settings = SigningSettings::default();
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.signature_location = SignatureLocation::Headers;
        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.inner.region)
            .name("s3")
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .map_err(|_| "could not configure literal-path signer".to_owned())?;
        let params = params.into();
        let request = SignableRequest::new(
            method,
            url,
            headers.iter().map(|(name, value)| (*name, value.as_str())),
            SignableBody::UnsignedPayload,
        )
        .map_err(|_| "could not prepare literal-path signing request".to_owned())?;
        let (instructions, _) = sign(request, &params)
            .map_err(|_| "could not sign literal-path request".to_owned())?
            .into_parts();
        if !instructions.params().is_empty() {
            return Err("literal-path signer unexpectedly returned query parameters".to_owned());
        }
        Ok(instructions
            .headers()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect())
    }

    /// Issue one signed provider administration request.
    #[must_use]
    pub fn admin(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.request(
            creds,
            method,
            &format!(
                "/rustfs/admin/v3/{}",
                path_and_query.trim_start_matches('/')
            ),
            headers,
            body,
        )
    }

    /// Issue one signed provider administration request without panicking.
    ///
    /// # Errors
    ///
    /// See [`Http::try_request`].
    pub fn try_admin(
        &self,
        creds: &Creds,
        method: &str,
        path_and_query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Result<RawResponse, String> {
        self.try_request(
            creds,
            method,
            &format!(
                "/rustfs/admin/v3/{}",
                path_and_query.trim_start_matches('/')
            ),
            headers,
            body,
        )
    }
}

fn parse_headers(text: &str) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for line in text.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("HTTP/") {
            // A new response block (for example after `100 Continue`) resets
            // the collected headers so only the final response is reported.
            headers.clear();
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    headers
}

/// The five-variable external-service contract shared with the D04-A runner.
#[derive(Clone, Debug)]
pub struct ProviderEnv {
    /// S3 endpoint, including scheme and port.
    pub endpoint: String,
    /// Signing region.
    pub region: String,
    /// Root fixture credentials (provisioning only).
    pub root: Creds,
}

impl ProviderEnv {
    /// Read and validate the complete `QUERVANT_RUSTFS_*` configuration.
    ///
    /// # Panics
    ///
    /// Panics when any variable is missing or empty, when the endpoint is not
    /// plain HTTP, or when credentials look untrimmed.
    #[must_use]
    pub fn require() -> Self {
        let endpoint = std::env::var("QUERVANT_RUSTFS_ENDPOINT")
            .expect("QUERVANT_RUSTFS_ENDPOINT must be set for real RustFS credential acceptance");
        let region = std::env::var("QUERVANT_RUSTFS_REGION")
            .expect("QUERVANT_RUSTFS_REGION must be set for real RustFS credential acceptance");
        let bucket = std::env::var("QUERVANT_RUSTFS_BUCKET")
            .expect("QUERVANT_RUSTFS_BUCKET must be set for real RustFS credential acceptance");
        let access = std::env::var("QUERVANT_RUSTFS_ACCESS_KEY")
            .expect("QUERVANT_RUSTFS_ACCESS_KEY must be set for real RustFS credential acceptance");
        let secret = std::env::var("QUERVANT_RUSTFS_SECRET_KEY")
            .expect("QUERVANT_RUSTFS_SECRET_KEY must be set for real RustFS credential acceptance");
        assert!(
            !endpoint.trim().is_empty()
                && !region.trim().is_empty()
                && !bucket.trim().is_empty()
                && !access.trim().is_empty()
                && !secret.trim().is_empty(),
            "all five QUERVANT_RUSTFS_* variables must be non-empty"
        );
        assert!(
            endpoint.starts_with("http://"),
            "real RustFS credential acceptance requires an http:// endpoint"
        );
        assert_eq!(access, access.trim(), "access key must not be padded");
        assert_eq!(secret, secret.trim(), "secret key must not be padded");
        Self {
            endpoint,
            region,
            root: Creds::new(access, secret),
        }
    }
}

struct CleanupGuard {
    http: Http,
    root: Creds,
    buckets: Vec<String>,
    users: Vec<String>,
    policies: Vec<String>,
}

impl CleanupGuard {
    fn list_keys(&self, bucket: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..100 {
            let mut query = String::from("?list-type=2&max-keys=1000");
            if let Some(token) = &token {
                query.push_str(&format!("&continuation-token={}", percent_encode(token)));
            }
            let Ok(response) =
                self.http
                    .try_request(&self.root, "GET", &format!("/{bucket}{query}"), &[], None)
            else {
                break;
            };
            if response.status != 200 {
                break;
            }
            let text = response.body_text();
            keys.extend(extract_xml_elements(&text, "Key"));
            match extract_xml_elements(&text, "NextContinuationToken").first() {
                Some(next) if !next.is_empty() => token = Some(next.clone()),
                _ => break,
            }
        }
        keys
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        // Cleanup is best effort: a failure to clean a disposable fixture is
        // reported by the next run's unique names, not by a panic here.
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
        for bucket in &self.buckets {
            for key in self.list_keys(bucket) {
                let _ = self.http.try_request(
                    &self.root,
                    "DELETE",
                    &format!("/{bucket}/{}", encode_key(&key)),
                    &[],
                    None,
                );
            }
            let _ = self
                .http
                .try_request(&self.root, "DELETE", &format!("/{bucket}"), &[], None);
        }
    }
}

/// A disposable real-provider isolation fixture.
pub struct Fixture {
    /// Signed raw request client.
    pub http: Http,
    /// Root credentials, used only for provisioning, verification and cleanup.
    pub root: Creds,
    /// Publication Authority credentials.
    pub authority: Creds,
    /// Writer credentials.
    pub writer: Creds,
    /// Reader credentials.
    pub reader: Creds,
    /// Owned primary bucket.
    pub bucket: String,
    /// Owned foreign bucket used only for cross-bucket denial probes.
    pub foreign_bucket: String,
    /// Primary shard layout.
    pub layout: Layout,
    /// Sibling shard in the same cluster and index.
    pub sibling: Layout,
    /// Shard in a second cluster within the same bucket.
    pub foreign_cluster: Layout,
    /// Unique fixture suffix used in owned resource names.
    pub short: String,
    cleanup: CleanupGuard,
}

impl Fixture {
    /// Create eligible, detached IAM removal targets for the R6 provider oracle.
    /// The cleanup guard owns them as soon as each root creation succeeds.
    pub fn provision_detached_iam_controls(&mut self) -> (String, String) {
        let user = format!("qvt{}", self.short);
        let policy = format!("qvd04b-{}-control", self.short);
        let users = self.http.admin(&self.root, "GET", "list-users", &[], None);
        assert_eq!(
            users.status, 200,
            "root must list users before control creation"
        );
        let users: Value = serde_json::from_slice(&users.body).expect("control users JSON");
        assert!(users.get(&user).is_none(), "control user already exists");
        let policies = self
            .http
            .admin(&self.root, "GET", "list-canned-policies", &[], None);
        assert_eq!(
            policies.status, 200,
            "root must list policies before control creation"
        );
        let policies: Value =
            serde_json::from_slice(&policies.body).expect("control policies JSON");
        assert!(
            policies.get(&policy).is_none(),
            "control policy already exists"
        );

        let document = serde_json::json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": ["s3:GetObject"],
                "Resource": [self.layout.arn_object(&self.layout.rel_current())]
            }]
        });
        let created = self.http.admin(
            &self.root,
            "PUT",
            &format!("add-canned-policy?name={}", percent_encode(&policy)),
            &[("Content-Type", "application/json".to_owned())],
            Some(document.to_string().as_bytes()),
        );
        assert_eq!(
            created.status,
            200,
            "root must create detached control policy: {} ({})",
            created.status,
            created.body_text()
        );
        self.cleanup.policies.push(policy.clone());

        let user_body = serde_json::json!({
            "secretKey": random_hex::<16>("detached control IAM secret"),
            "status": "enabled"
        });
        let created = self.http.admin(
            &self.root,
            "PUT",
            &format!("add-user?accessKey={}", percent_encode(&user)),
            &[("Content-Type", "application/json".to_owned())],
            Some(user_body.to_string().as_bytes()),
        );
        assert_eq!(
            created.status, 200,
            "root must create detached control user: {}",
            created.status
        );
        self.cleanup.users.push(user.clone());

        let users = self.http.admin(&self.root, "GET", "list-users", &[], None);
        assert_eq!(users.status, 200, "root must list created control user");
        let users: Value = serde_json::from_slice(&users.body).expect("created users JSON");
        let record = users.get(&user).expect("detached control user missing");
        assert_eq!(
            record.get("status").and_then(Value::as_str),
            Some("enabled")
        );
        assert!(
            record
                .get("policyName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty(),
            "control user must have no attached policy"
        );
        let policies = self
            .http
            .admin(&self.root, "GET", "list-canned-policies", &[], None);
        assert_eq!(
            policies.status, 200,
            "root must list created control policy"
        );
        let policies: Value =
            serde_json::from_slice(&policies.body).expect("created policies JSON");
        assert_eq!(
            normalized_policy(policies.get(&policy).expect("control policy missing")),
            normalized_policy(&document),
            "installed control policy differs from exact GetObject document"
        );
        (user, policy)
    }

    /// Provision the disposable bucket, IAM users and policies.
    ///
    /// # Panics
    ///
    /// Panics when the external-service contract is incomplete or when root
    /// provisioning/verification fails. Provisioned resources are cleaned up
    /// by the internal guard even if provisioning panics part-way through.
    #[must_use]
    pub fn provision(label: &str) -> Self {
        let env = ProviderEnv::require();
        let http = Http::new(env.endpoint.clone(), env.region.clone());
        let fixture_id = random_hex::<16>("fixture identifier");
        let short = fixture_id[..12].to_owned();
        let bucket = format!("qvd04b-{label}-{short}");
        let foreign_bucket = format!("qvd04b-{label}-f-{short}");
        // Fixed-width lowercase-hex identities are drawn independently so the
        // primary/foreign cluster and index never share derived bytes.
        let cluster = random_hex::<16>("cluster identity");
        let index = random_hex::<8>("index identity");
        let foreign_cluster = random_hex::<16>("foreign cluster identity");

        let mut cleanup = CleanupGuard {
            http: http.clone(),
            root: env.root.clone(),
            buckets: Vec::new(),
            users: Vec::new(),
            policies: Vec::new(),
        };

        let buckets = http.request(&env.root, "GET", "/", &[], None);
        assert_eq!(
            buckets.status,
            200,
            "root must list buckets before fixture creation: {}",
            buckets.body_text()
        );
        let existing_buckets = extract_xml_elements(&buckets.body_text(), "Name");
        for owned in [&bucket, &foreign_bucket] {
            assert!(
                !existing_buckets.iter().any(|name| name == owned),
                "fixture bucket {owned} already exists"
            );
        }

        for owned in [&bucket, &foreign_bucket] {
            let response = http.request(&env.root, "PUT", &format!("/{owned}"), &[], None);
            assert_eq!(
                response.status,
                200,
                "root must create the disposable bucket {owned}: {} {}",
                response.status,
                response.body_text()
            );
            cleanup.buckets.push(owned.clone());
        }

        let layout = Layout::new(bucket.clone(), cluster.clone(), index.clone(), "00000000");
        let sibling = Layout::new(bucket.clone(), cluster, index.clone(), "00000001");
        let foreign_cluster_layout =
            Layout::new(bucket.clone(), foreign_cluster, index, "00000000");

        // Root positive setup: prove the root credential can write and read an
        // authoritative object before any application denial is interpreted.
        let sentinel_key = layout.full("data/index/segments/root-sentinel");
        let sentinel_body = b"d04-b root fixture sentinel";
        let put = http.request(
            &env.root,
            "PUT",
            &format!("/{bucket}/{}", encode_key(&sentinel_key)),
            &[],
            Some(sentinel_body),
        );
        assert_eq!(
            put.status,
            200,
            "root positive setup write failed: {}",
            put.body_text()
        );
        let get = http.request(
            &env.root,
            "GET",
            &format!("/{bucket}/{}", encode_key(&sentinel_key)),
            &[],
            None,
        );
        assert_eq!(get.status, 200, "root positive setup read failed");
        assert_eq!(get.body, sentinel_body, "root positive setup bytes differ");
        let _ = http.request(
            &env.root,
            "DELETE",
            &format!("/{bucket}/{}", encode_key(&sentinel_key)),
            &[],
            None,
        );

        // Independent 128-bit secret draws; never derived from a name, time,
        // PID or counter.
        let authority = Creds::new(
            format!("qva{short}"),
            random_hex::<16>("authority IAM secret"),
        );
        let writer = Creds::new(format!("qvw{short}"), random_hex::<16>("writer IAM secret"));
        let reader = Creds::new(format!("qvr{short}"), random_hex::<16>("reader IAM secret"));

        let policy_names: Vec<String> = Role::ALL
            .iter()
            .map(|role| format!("qvd04b-{short}-{}", role.label()))
            .collect();

        let users = http.admin(&env.root, "GET", "list-users", &[], None);
        assert_eq!(
            users.status, 200,
            "root must list users before fixture creation"
        );
        let users: Value = serde_json::from_slice(&users.body).expect("list-users JSON");
        for creds in [&authority, &writer, &reader] {
            assert!(
                users.get(creds.access.as_str()).is_none(),
                "fixture IAM user {} already exists",
                creds.access
            );
        }
        let policies = http.admin(&env.root, "GET", "list-canned-policies", &[], None);
        assert_eq!(
            policies.status, 200,
            "root must list canned policies before fixture creation"
        );
        let policies: Value =
            serde_json::from_slice(&policies.body).expect("list-canned-policies JSON");
        for policy_name in &policy_names {
            assert!(
                policies.get(policy_name.as_str()).is_none(),
                "fixture policy {policy_name} already exists"
            );
        }

        for (role, policy_name) in Role::ALL.iter().zip(policy_names.iter()) {
            let document = policy_json(&layout, *role);
            let added = http.admin(
                &env.root,
                "PUT",
                &format!("add-canned-policy?name={}", percent_encode(policy_name)),
                &[("Content-Type", "application/json".to_owned())],
                Some(document.as_bytes()),
            );
            assert_eq!(
                added.status,
                200,
                "root must install the {} policy: {} {}",
                role.label(),
                added.status,
                added.body_text()
            );
            cleanup.policies.push(policy_name.clone());
        }

        let roles = [&authority, &writer, &reader];
        for (index, (role, creds)) in Role::ALL.iter().zip(roles.iter()).enumerate() {
            let body = format!(
                "{{\"secretKey\":\"{}\",\"status\":\"enabled\"}}",
                creds.secret
            );
            let added = http.admin(
                &env.root,
                "PUT",
                &format!("add-user?accessKey={}", percent_encode(&creds.access)),
                &[("Content-Type", "application/json".to_owned())],
                Some(body.as_bytes()),
            );
            assert_eq!(
                added.status,
                200,
                "root must create the {} user: {}",
                role.label(),
                added.status
            );
            cleanup.users.push(creds.access.clone());
            let attached = http.admin(
                &env.root,
                "PUT",
                &format!(
                    "set-user-or-group-policy?policyName={}&userOrGroup={}&isGroup=false",
                    percent_encode(&policy_names[index]),
                    percent_encode(&creds.access)
                ),
                &[],
                None,
            );
            assert_eq!(
                attached.status,
                200,
                "root must attach the {} policy: {}",
                role.label(),
                attached.status
            );
        }

        let fixture = Self {
            http,
            root: env.root,
            authority,
            writer,
            reader,
            bucket,
            foreign_bucket,
            layout,
            sibling,
            foreign_cluster: foreign_cluster_layout,
            short,
            cleanup,
        };
        fixture.verify_attachments();
        fixture
    }

    /// Assert root-observed IAM state proves the intended policy attachment.
    ///
    /// This runs before any application denial is interpreted: a misattached
    /// policy would otherwise make a blanket denial look like enforcement.
    fn verify_attachments(&self) {
        let users = self.http.admin(&self.root, "GET", "list-users", &[], None);
        assert_eq!(users.status, 200, "root cannot list users after setup");
        let users: Value = serde_json::from_slice(&users.body).expect("list-users JSON");
        for (role, creds) in Role::ALL
            .iter()
            .zip([&self.authority, &self.writer, &self.reader])
        {
            let record = users
                .get(creds.access.as_str())
                .unwrap_or_else(|| panic!("user for {} is missing", role.label()));
            assert_eq!(
                record.get("status").and_then(Value::as_str),
                Some("enabled"),
                "user for {} must be enabled",
                role.label()
            );
            let attached = record
                .get("policyName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                attached,
                format!("qvd04b-{}-{}", self.short, role.label()),
                "user for {} has an unexpected attached policy",
                role.label()
            );
        }

        let policies = self
            .http
            .admin(&self.root, "GET", "list-canned-policies", &[], None);
        assert_eq!(
            policies.status, 200,
            "root cannot list canned policies after setup"
        );
        let policies: Value =
            serde_json::from_slice(&policies.body).expect("list-canned-policies JSON");
        for role in Role::ALL {
            let name = format!("qvd04b-{}-{}", self.short, role.label());
            let installed = policies
                .get(name.as_str())
                .unwrap_or_else(|| panic!("installed policy for {} is missing", role.label()));
            let expected: Value = serde_json::from_str(&policy_json(&self.layout, role))
                .expect("generated policy JSON");
            assert_eq!(
                normalized_policy(installed),
                normalized_policy(&expected),
                "installed policy for {} differs from the generated document",
                role.label()
            );
        }
    }

    /// Issue a signed raw request for the primary bucket object `key`.
    #[must_use]
    pub fn object(
        &self,
        creds: &Creds,
        method: &str,
        key: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.http.request(
            creds,
            method,
            &format!("/{}/{}", self.bucket, encode_key(key)),
            headers,
            body,
        )
    }

    /// Issue a signed raw request for the primary bucket object `key` with an
    /// appended query string.
    #[must_use]
    pub fn object_query(
        &self,
        creds: &Creds,
        method: &str,
        key: &str,
        query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.http.request(
            creds,
            method,
            &format!("/{}/{}{}", self.bucket, encode_key(key), query),
            headers,
            body,
        )
    }

    /// Issue a signed raw request for a bucket-level query on the primary
    /// bucket (for example `?policy` or `?list-type=2`).
    #[must_use]
    pub fn bucket(
        &self,
        creds: &Creds,
        method: &str,
        query: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.http.request(
            creds,
            method,
            &format!("/{}{}", self.bucket, query),
            headers,
            body,
        )
    }

    /// Issue a signed raw request for an object in an arbitrary (foreign)
    /// bucket.
    #[must_use]
    pub fn foreign_object(
        &self,
        creds: &Creds,
        bucket: &str,
        method: &str,
        key: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.http.request(
            creds,
            method,
            &format!("/{}/{}", bucket, encode_key(key)),
            headers,
            body,
        )
    }

    /// Root `GET` of a full primary-bucket key.
    #[must_use]
    pub fn root_get(&self, key: &str) -> RawResponse {
        self.object(&self.root, "GET", key, &[], None)
    }

    /// Root `HEAD` `ETag` of a full primary-bucket key.
    #[must_use]
    pub fn root_etag(&self, key: &str) -> Option<String> {
        self.object(&self.root, "HEAD", key, &[], None).etag()
    }
}

pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Percent-encode an object key for a path segment while preserving `/`.
pub fn encode_key(key: &str) -> String {
    key.split('/')
        .map(percent_encode)
        .collect::<Vec<_>>()
        .join("/")
}

fn extract_xml_elements(text: &str, element: &str) -> Vec<String> {
    let open = format!("<{element}>");
    let close = format!("</{element}>");
    let mut values = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        values.push(unescape_xml(&after[..end]));
        rest = &after[end + close.len()..];
    }
    values
}

fn unescape_xml(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_read_accepts_exactly_the_limit() {
        let dir = private_scratch_dir();
        let path = dir.path().join("exact.out");
        let bytes = vec![b'x'; MAX_RESPONSE_BYTES as usize];
        write_private(&path, &bytes).expect("write exact-limit response file");
        let read = read_bounded(&path, "response body").expect("exact limit must be accepted");
        assert_eq!(read, bytes);
    }

    #[test]
    fn response_read_rejects_one_byte_over_the_limit() {
        let dir = private_scratch_dir();
        let path = dir.path().join("over.out");
        let bytes = vec![b'x'; MAX_RESPONSE_BYTES as usize + 1];
        write_private(&path, &bytes).expect("write over-limit response file");
        let error = read_bounded(&path, "response body").expect_err("over limit must fail");
        assert!(error.contains("response bound"), "{error}");
    }

    #[test]
    fn response_read_rejects_missing_files() {
        let dir = private_scratch_dir();
        let path = dir.path().join("missing.out");
        let error = read_bounded(&path, "response body").expect_err("missing file must fail");
        assert!(error.contains("missing or unreadable"), "{error}");
    }

    #[test]
    fn response_headers_reject_malformed_utf8() {
        let dir = private_scratch_dir();
        let path = dir.path().join("headers.hdr");
        write_private(&path, &[0xff, 0xfe, b'\r', b'\n']).expect("write malformed header file");
        let error = read_headers(&path).expect_err("malformed UTF-8 headers must fail");
        assert!(error.contains("UTF-8"), "{error}");
    }

    #[test]
    fn policy_normalization_ignores_array_order_but_not_values() {
        let submitted = serde_json::json!({
            "Statement": [{
                "Action": ["s3:GetObject", "s3:PutObject"],
                "Condition": {
                    "StringNotLike": { "s3:if-match": ["*,*", "*\"*\"*\"*"] }
                }
            }]
        });
        let provider_serialized = serde_json::json!({
            "Statement": [{
                "Action": ["s3:PutObject", "s3:GetObject"],
                "Condition": {
                    "StringNotLike": { "s3:if-match": ["*\"*\"*\"*", "*,*"] }
                }
            }]
        });
        assert_eq!(
            normalized_policy(&submitted),
            normalized_policy(&provider_serialized),
            "semantically equal policies must compare equal regardless of array order"
        );
        let changed_operand = serde_json::json!({
            "Statement": [{
                "Action": ["s3:PutObject", "s3:GetObject"],
                "Condition": {
                    "StringNotLike": { "s3:if-match": ["*\"*\"*\"*"] }
                }
            }]
        });
        assert_ne!(
            normalized_policy(&submitted),
            normalized_policy(&changed_operand),
            "a changed condition operand must not compare equal"
        );
    }

    #[cfg(unix)]
    #[test]
    fn scratch_directory_and_request_files_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = private_scratch_dir();
        assert_eq!(
            fs::metadata(dir.path())
                .expect("scratch metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "scratch directory must be private from creation"
        );
        let path = dir.path().join("request.cfg");
        write_private(&path, b"secret-bearing config").expect("write private request config");
        assert_eq!(
            fs::metadata(&path)
                .expect("request metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "request files must be owner-only"
        );
        assert!(
            write_private(&path, b"replacement").is_err(),
            "create_new must refuse to reuse an existing request file"
        );
    }
}
