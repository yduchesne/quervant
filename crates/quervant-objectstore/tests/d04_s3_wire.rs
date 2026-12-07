//! D04-A W1–W5: service-free S3 adapter wire tests.
//!
//! These tests drive the real `aws-sdk-s3` client against a bounded,
//! deterministic loopback HTTP/1.1 endpoint. They verify the adapter's request
//! sequence and response interpretation, not provider atomicity: no request
//! signing or cryptographic primitive is implemented or validated here, and a
//! wire pass is never real-RustFS qualification (see
//! `tests/d04_conditional_rustfs.rs`).
//!
//! Each case owns one listener, an exact scripted response order, a bounded
//! request/response size and a joined server task. Credentials and signed
//! headers are never printed.

#![cfg(feature = "s3")]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quervant_objectstore::{
    ByteRange, ConditionalObjectStore, ConditionalWriteError, ContentDescriptor, ContentDigest,
    FakeObjectStore, ObjectKey, ObjectStore, ObjectStoreCapabilities, ObjectStoreError, PutOutcome,
    PutPrecondition, S3Config, S3ObjectStore, TransferLimits, rustfs_reference_capabilities,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const BUCKET: &str = "wire-bucket";
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;

const REV_1: &[u8] = b"d04-a revision 000001";
const REV_2: &[u8] = b"d04-a revision 000002";
const REV_3: &[u8] = b"d04-a revision 000003";

// ---------------------------------------------------------------------------
// Scripted replies
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Write the full response.
    Respond,
    /// Write the response head, then only the first `n` body bytes, then close.
    Truncate(usize),
    /// Close the connection without any response bytes.
    Drop,
    /// Wait before writing the full response.
    Delay(Duration),
}

#[derive(Clone)]
struct Reply {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    omit_content_length: bool,
    mode: Mode,
}

impl Reply {
    fn new(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            headers: Vec::new(),
            body: Vec::new(),
            omit_content_length: false,
            mode: Mode::Respond,
        }
    }

    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    fn omit_content_length(mut self) -> Self {
        self.omit_content_length = true;
        self
    }

    fn truncate(mut self, bytes: usize) -> Self {
        self.mode = Mode::Truncate(bytes);
        self
    }

    fn delay(mut self, delay: Duration) -> Self {
        self.mode = Mode::Delay(delay);
        self
    }

    fn drop_connection() -> Self {
        let mut reply = Self::new(500, "Unused");
        reply.mode = Mode::Drop;
        reply
    }

    fn encode(&self) -> Vec<u8> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, self.reason);
        let declares_length = self
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-length"));
        if !declares_length && !self.omit_content_length {
            head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("Connection: close\r\n\r\n");
        let mut encoded = head.into_bytes();
        match self.mode {
            Mode::Respond | Mode::Delay(_) => encoded.extend_from_slice(&self.body),
            Mode::Truncate(bytes) => {
                let take = bytes.min(self.body.len());
                encoded.extend_from_slice(&self.body[..take]);
            }
            Mode::Drop => {}
        }
        encoded
    }
}

/// A successful `GetObject` response with a coherent ETag and literal body.
fn object_reply(etag: &str, body: &[u8]) -> Reply {
    Reply::new(200, "OK")
        .header("ETag", etag)
        .header("Accept-Ranges", "bytes")
        .header("Last-Modified", "Mon, 01 Jan 2024 00:00:00 GMT")
        .body(body)
}

fn xml_error(status: u16, code: &str) -> Reply {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <Error><Code>{code}</Code><Message>{code}</Message>\
         <RequestId>wire-request</RequestId></Error>"
    );
    Reply::new(status, "Error")
        .header("Content-Type", "application/xml")
        .body(body)
}

// ---------------------------------------------------------------------------
// Recorded requests
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    error: Option<String>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn has_header(&self, name: &str) -> bool {
        self.header(name).is_some()
    }
}

struct Expected {
    method: &'static str,
    path: String,
    x_id: Option<&'static str>,
}

fn object_path(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        format!("/{BUCKET}/{key}")
    } else {
        format!("/{BUCKET}/{prefix}/{key}")
    }
}

fn get_request(prefix: &str, key: &str) -> Expected {
    Expected {
        method: "GET",
        path: object_path(prefix, key),
        x_id: Some("GetObject"),
    }
}

fn put_request(prefix: &str, key: &str) -> Expected {
    Expected {
        method: "PUT",
        path: object_path(prefix, key),
        x_id: Some("PutObject"),
    }
}

fn head_request(prefix: &str, key: &str) -> Expected {
    Expected {
        method: "HEAD",
        path: object_path(prefix, key),
        x_id: None,
    }
}

fn delete_request(prefix: &str, key: &str) -> Expected {
    Expected {
        method: "DELETE",
        path: object_path(prefix, key),
        x_id: Some("DeleteObject"),
    }
}

fn bucket_request() -> Expected {
    Expected {
        method: "PUT",
        path: format!("/{BUCKET}/"),
        x_id: None,
    }
}

fn describe(records: &[Recorded]) -> String {
    let mut out = String::new();
    for (index, record) in records.iter().enumerate() {
        out.push_str(&format!(
            "\n  [{index}] {} {}{}",
            record.method,
            record.path,
            record
                .error
                .as_ref()
                .map(|error| format!(" (read error: {error})"))
                .unwrap_or_default()
        ));
    }
    out
}

fn assert_requests(records: &[Recorded], expected: &[Expected]) {
    assert!(
        records.iter().all(|record| record.error.is_none()),
        "request read failed while capturing the wire exchange: {}",
        describe(records)
    );
    assert_eq!(
        records.len(),
        expected.len(),
        "unexpected request count; recorded: {}",
        describe(records)
    );
    for (index, (record, expected)) in records.iter().zip(expected).enumerate() {
        assert_eq!(record.method, expected.method, "request {index} method");
        let (path, query) = match record.path.split_once('?') {
            Some((path, query)) => (path, query),
            None => (record.path.as_str(), ""),
        };
        assert_eq!(path, expected.path, "request {index} path");
        match expected.x_id {
            Some(id) => assert_eq!(query, format!("x-id={id}"), "request {index} query"),
            None => assert_eq!(query, "", "request {index} query"),
        }
    }
}

// ---------------------------------------------------------------------------
// Loopback scripted endpoint
// ---------------------------------------------------------------------------

struct Wire {
    endpoint: String,
    records: Arc<Mutex<Vec<Recorded>>>,
    remaining: Arc<Mutex<usize>>,
    handle: tokio::task::JoinHandle<()>,
}

impl Wire {
    async fn start(script: Vec<Reply>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind wire");
        let port = listener.local_addr().expect("wire address").port();
        let endpoint = format!("http://127.0.0.1:{port}");
        let records = Arc::new(Mutex::new(Vec::new()));
        let remaining = Arc::new(Mutex::new(script.len()));
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let handle = {
            let records = Arc::clone(&records);
            let remaining = Arc::clone(&remaining);
            tokio::spawn(async move {
                loop {
                    let Ok((socket, _)) = listener.accept().await else {
                        return;
                    };
                    let next = script.lock().expect("wire script").pop_front();
                    let mut socket = socket;
                    let record = read_request(&mut socket)
                        .await
                        .unwrap_or_else(|error| Recorded {
                            method: "<error>".to_owned(),
                            path: error.to_string(),
                            headers: Vec::new(),
                            body: Vec::new(),
                            error: Some(error.to_string()),
                        });
                    records.lock().expect("wire records").push(record);
                    match next {
                        None => {
                            // More requests than scripted: recorded and failed
                            // by the request-count assertion.
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 500 Unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                        }
                        Some(reply) => {
                            *remaining.lock().expect("wire remaining") -= 1;
                            if reply.mode == Mode::Drop {
                                drop(socket);
                                continue;
                            }
                            if let Mode::Delay(delay) = reply.mode {
                                tokio::time::sleep(delay).await;
                            }
                            let encoded = reply.encode();
                            let _ = socket.write_all(&encoded).await;
                            let _ = socket.flush().await;
                        }
                    }
                }
            })
        };
        Self {
            endpoint,
            records,
            remaining,
            handle,
        }
    }

    async fn finish(self) -> Vec<Recorded> {
        // Allow an unexpected extra connection to be accepted and recorded
        // before the snapshot; all test operations have already completed.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let records = self.records.lock().expect("wire records").clone();
        let remaining = *self.remaining.lock().expect("wire remaining");
        self.handle.abort();
        let _ = self.handle.await;
        assert_eq!(
            remaining,
            0,
            "scripted responses were never consumed; recorded: {}",
            describe(&records)
        );
        records
    }
}

struct ParsedHead {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    content_length: Option<usize>,
    chunked: bool,
}

fn parse_head(bytes: &[u8]) -> std::io::Result<ParsedHead> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let mut lines = text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| std::io::Error::other("missing request line"))?;
    let mut parts = request_line.split(' ');
    let method = parts
        .next()
        .ok_or_else(|| std::io::Error::other("missing method"))?
        .to_owned();
    let path = parts
        .next()
        .ok_or_else(|| std::io::Error::other("missing request path"))?
        .to_owned();
    let mut headers = Vec::new();
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(std::io::Error::other("malformed request header"));
        };
        let name = name.trim().to_owned();
        let value = value.trim().to_owned();
        if name.eq_ignore_ascii_case("content-length") {
            content_length =
                Some(value.parse::<usize>().map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                })?);
        }
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
        headers.push((name, value));
    }
    Ok(ParsedHead {
        method,
        path,
        headers,
        content_length,
        chunked,
    })
}

async fn read_request(socket: &mut TcpStream) -> std::io::Result<Recorded> {
    let mut buffer = Vec::new();
    let head_end = loop {
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > MAX_HEAD_BYTES {
            return Err(std::io::Error::other("request head exceeded bound"));
        }
        read_more(socket, &mut buffer).await?;
    };
    let head = parse_head(&buffer[..head_end])?;
    let pending = buffer[head_end..].to_vec();
    let body = if head.chunked {
        read_chunked_body(socket, pending).await?
    } else if let Some(length) = head.content_length {
        if length > MAX_BODY_BYTES {
            return Err(std::io::Error::other("request body exceeded bound"));
        }
        let mut body = pending;
        while body.len() < length {
            let before = body.len();
            read_more(socket, &mut body).await?;
            if body.len() == before {
                return Err(std::io::Error::other("request body interrupted"));
            }
        }
        body.truncate(length);
        body
    } else {
        pending
    };
    Ok(Recorded {
        method: head.method,
        path: head.path,
        headers: head.headers,
        body,
        error: None,
    })
}

async fn read_more(socket: &mut TcpStream, buffer: &mut Vec<u8>) -> std::io::Result<()> {
    let mut chunk = [0u8; 16 * 1024];
    let read = socket.read(&mut chunk).await?;
    if read == 0 {
        return Err(std::io::Error::other("connection closed mid-request"));
    }
    buffer.extend_from_slice(&chunk[..read]);
    Ok(())
}

async fn read_chunked_body(
    socket: &mut TcpStream,
    mut buffer: Vec<u8>,
) -> std::io::Result<Vec<u8>> {
    loop {
        match decode_chunked(&buffer) {
            Some((body, _consumed)) => return Ok(body),
            None => {
                if buffer.len() > MAX_BODY_BYTES {
                    return Err(std::io::Error::other("chunked request body exceeded bound"));
                }
                read_more(socket, &mut buffer).await?;
            }
        }
    }
}

/// Decode a bounded HTTP/1.1 chunked body.
///
/// Returns the decoded bytes and the number of encoded bytes consumed, or
/// `None` when more input is required.
fn decode_chunked(input: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut position = 0;
    let mut body = Vec::new();
    loop {
        let line_end = find(input.get(position..)?, b"\r\n")? + position;
        let size_text = std::str::from_utf8(&input[position..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        position = line_end + 2;
        if size == 0 {
            // Skip optional trailers up to and including the terminating empty
            // line.
            loop {
                let trailer_end = find(input.get(position..)?, b"\r\n")? + position;
                if trailer_end == position {
                    return Some((body, trailer_end + 2));
                }
                position = trailer_end + 2;
            }
        }
        if body.len().checked_add(size)? > MAX_BODY_BYTES {
            return None;
        }
        if position.checked_add(size)?.checked_add(2)? > input.len() {
            return None;
        }
        body.extend_from_slice(&input[position..position + size]);
        position += size + 2;
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[test]
fn chunk_decoder_parses_bounded_bodies_and_trailers() {
    let (body, consumed) = decode_chunked(b"4\r\nabcd\r\n0\r\n\r\n").expect("complete body");
    assert_eq!(body, b"abcd");
    assert_eq!(consumed, 14);
    let (body, consumed) =
        decode_chunked(b"3;ext=1\r\nabc\r\n2\r\nde\r\n0\r\nTrailer: x\r\n\r\n").expect("trailers");
    assert_eq!(body, b"abcde");
    assert_eq!(consumed, 38);
    assert!(decode_chunked(b"4\r\nab").is_none());
    assert!(decode_chunked(b"zz\r\n").is_none());
    assert!(decode_chunked(b"").is_none());
}

// ---------------------------------------------------------------------------
// Stores
// ---------------------------------------------------------------------------

fn limit(max_bytes: u64) -> TransferLimits {
    TransferLimits::new(max_bytes)
}

fn qualified_capabilities() -> ObjectStoreCapabilities {
    rustfs_reference_capabilities().with_conditional_versioned_update(true)
}

fn wire_store_with_timeouts(
    endpoint: &str,
    prefix: &str,
    capabilities: ObjectStoreCapabilities,
    connect: Duration,
    request: Duration,
) -> S3ObjectStore {
    let config = S3Config::new(endpoint, "us-east-1", BUCKET, "wire-access", "wire-secret")
        .with_prefix(prefix)
        .with_capabilities(capabilities)
        .with_force_path_style(true)
        .with_timeouts(connect, request);
    S3ObjectStore::new(config).expect("valid wire config")
}

fn wire_store(endpoint: &str, prefix: &str) -> S3ObjectStore {
    wire_store_with_timeouts(
        endpoint,
        prefix,
        qualified_capabilities(),
        Duration::from_millis(250),
        Duration::from_secs(2),
    )
}

fn wire_store_with_capabilities(
    endpoint: &str,
    prefix: &str,
    capabilities: ObjectStoreCapabilities,
) -> S3ObjectStore {
    wire_store_with_timeouts(
        endpoint,
        prefix,
        capabilities,
        Duration::from_millis(250),
        Duration::from_secs(2),
    )
}

fn object_key(name: &str) -> ObjectKey {
    ObjectKey::parse(name).expect("valid key")
}

async fn assert_no_requests(wire: Wire, context: &str) {
    let records = wire.finish().await;
    assert!(
        records.is_empty(),
        "{context} must not reach the network; recorded: {}",
        describe(&records)
    );
}

async fn versioned_error(wire: Wire, max_bytes: u64) -> (ObjectStoreError, Vec<Recorded>) {
    let store = wire_store(&wire.endpoint, "w4");
    let key = object_key("object");
    let error = store
        .read_versioned(&key, &limit(max_bytes))
        .await
        .expect_err("versioned read must fail");
    let records = wire.finish().await;
    (error, records)
}

// ---------------------------------------------------------------------------
// W1: coherent versioned read and exact-token CAS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn w1_versioned_read_then_cas_is_one_get_and_one_put() {
    let wire = Wire::start(vec![
        object_reply("\"A\"", REV_1),
        Reply::new(200, "OK").header("ETag", "\"B\""),
    ])
    .await;
    let endpoint = wire.endpoint.clone();
    let adapter = wire_store(&endpoint, "w1");
    let key = object_key("object");

    let observed = adapter.read_versioned(&key, &limit(64)).await.unwrap();
    assert_eq!(observed.bytes, REV_1);

    adapter
        .compare_and_swap(
            &key,
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limit(64),
        )
        .await
        .unwrap();

    // Wrong key, wrong adapter namespace and a foreign (fake) token are
    // rejected before any request is submitted; the main fixture records no
    // additional exchange.
    let error = adapter
        .compare_and_swap(
            &object_key("other"),
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));

    let foreign_namespace = wire_store(&endpoint, "w1-other");
    let error = foreign_namespace
        .compare_and_swap(
            &key,
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));

    let fake = FakeObjectStore::new(
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_conditional_versioned_update(true),
    );
    let fake_key = object_key("fake");
    fake.insert_raw(&fake_key, REV_1);
    let fake_observed = fake.read_versioned(&fake_key, &limit(64)).await.unwrap();
    let error = adapter
        .compare_and_swap(
            &key,
            &fake_observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));
    // A fake store rejects a foreign S3 token without consulting its state.
    let error = fake
        .compare_and_swap(
            &fake_key,
            &observed.version,
            &ContentDescriptor::of(REV_3),
            REV_3,
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::InvalidVersion { .. })
    ));

    let records = wire.finish().await;
    assert_requests(
        &records,
        &[get_request("w1", "object"), put_request("w1", "object")],
    );
    assert!(!records[0].has_header("if-match"));
    assert_eq!(records[1].header("if-match"), Some("\"A\""));
    assert!(!records[1].has_header("if-none-match"));
    assert_eq!(records[1].body, REV_2);
    // The token is not refreshed: exactly one PUT and no intervening GET.
    assert_eq!(records.iter().filter(|r| r.method == "PUT").count(), 1);
    assert!(!records.iter().any(|r| r.method == "HEAD"));
}

// ---------------------------------------------------------------------------
// W2: strict create submits one PUT and never reads back
// ---------------------------------------------------------------------------

#[tokio::test]
async fn w2_create_if_absent_is_one_put_and_conflicts_without_read() {
    let wire = Wire::start(vec![Reply::new(200, "OK").header("ETag", "\"A\"")]).await;
    let adapter = wire_store(&wire.endpoint, "w2");
    let key = object_key("strict");
    adapter
        .create_if_absent(&key, &ContentDescriptor::of(REV_1), REV_1, &limit(64))
        .await
        .unwrap();
    let records = wire.finish().await;
    assert_requests(&records, &[put_request("w2", "strict")]);
    assert_eq!(records[0].header("if-none-match"), Some("*"));
    assert!(!records[0].has_header("if-match"));
    assert_eq!(records[0].body, REV_1);

    // Identical and different proposed bytes are both conflicts, with no
    // fallback GET.
    for proposed in [REV_1, REV_2] {
        let wire = Wire::start(vec![xml_error(412, "PreconditionFailed")]).await;
        let adapter = wire_store(&wire.endpoint, "w2");
        let error = adapter
            .create_if_absent(&key, &ContentDescriptor::of(proposed), proposed, &limit(64))
            .await
            .unwrap_err();
        assert!(matches!(error, ConditionalWriteError::Conflict));
        let records = wire.finish().await;
        assert_requests(&records, &[put_request("w2", "strict")]);
        assert_eq!(records[0].body, proposed);
    }
}

// ---------------------------------------------------------------------------
// W3: conditional PUT status taxonomy without retry or token refresh
// ---------------------------------------------------------------------------

async fn conditional_outcome(status: u16) -> (Result<(), ConditionalWriteError>, Vec<Recorded>) {
    let wire = Wire::start(vec![xml_error(status, "WireStatus")]).await;
    let adapter = wire_store(&wire.endpoint, "w3");
    let key = object_key("status");
    let outcome = adapter
        .create_if_absent(&key, &ContentDescriptor::of(REV_1), REV_1, &limit(64))
        .await;
    let records = wire.finish().await;
    (outcome, records)
}

#[tokio::test]
async fn w3_conditional_put_status_mapping_has_no_hidden_retry() {
    for status in [400, 403, 404] {
        let (outcome, records) = conditional_outcome(status).await;
        assert!(
            matches!(
                outcome,
                Err(ConditionalWriteError::Rejected(
                    ObjectStoreError::Backend { .. }
                ))
            ),
            "status {status} must be a definite rejection, got {outcome:?}"
        );
        assert_requests(&records, &[put_request("w3", "status")]);
        assert_eq!(records[0].body, REV_1);
    }

    let (outcome, records) = conditional_outcome(412).await;
    assert!(matches!(outcome, Err(ConditionalWriteError::Conflict)));
    assert_requests(&records, &[put_request("w3", "status")]);

    for status in [408, 409, 429, 500, 503, 418] {
        let (outcome, records) = conditional_outcome(status).await;
        assert!(
            matches!(outcome, Err(ConditionalWriteError::OutcomeUnknown(_))),
            "status {status} must be an unknown outcome, got {outcome:?}"
        );
        assert_requests(&records, &[put_request("w3", "status")]);
    }

    // A connection dropped after the request was submitted is unknown, and
    // still exactly one submitted PUT.
    let wire = Wire::start(vec![Reply::drop_connection()]).await;
    let adapter = wire_store(&wire.endpoint, "w3");
    let outcome = adapter
        .create_if_absent(
            &object_key("dropped"),
            &ContentDescriptor::of(REV_1),
            REV_1,
            &limit(64),
        )
        .await;
    assert!(
        matches!(outcome, Err(ConditionalWriteError::OutcomeUnknown(_))),
        "dropped conditional response must be unknown, got {outcome:?}"
    );
    let records = wire.finish().await;
    assert_requests(&records, &[put_request("w3", "dropped")]);

    // A stale-token CAS is one conditional PUT and never refreshes its token.
    let wire = Wire::start(vec![
        object_reply("\"A\"", REV_1),
        xml_error(412, "PreconditionFailed"),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w3");
    let key = object_key("stale");
    let observed = adapter.read_versioned(&key, &limit(64)).await.unwrap();
    let outcome = adapter
        .compare_and_swap(
            &key,
            &observed.version,
            &ContentDescriptor::of(REV_2),
            REV_2,
            &limit(64),
        )
        .await;
    assert!(matches!(outcome, Err(ConditionalWriteError::Conflict)));
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[get_request("w3", "stale"), put_request("w3", "stale")],
    );
    assert_eq!(records[1].header("if-match"), Some("\"A\""));
    assert_eq!(records.iter().filter(|r| r.method == "PUT").count(), 1);
    assert_eq!(records.iter().filter(|r| r.method == "GET").count(), 1);
}

// ---------------------------------------------------------------------------
// W4: bounded versioned reads and fail-closed preflight
// ---------------------------------------------------------------------------

#[tokio::test]
async fn w4_versioned_read_accepts_empty_and_exact_limit() {
    // An empty body succeeds under a zero-byte limit.
    let wire = Wire::start(vec![object_reply("\"E\"", b"")]).await;
    let adapter = wire_store(&wire.endpoint, "w4");
    let observed = adapter
        .read_versioned(&object_key("empty"), &limit(0))
        .await
        .unwrap();
    assert!(observed.bytes.is_empty());
    let records = wire.finish().await;
    assert_requests(&records, &[get_request("w4", "empty")]);

    // A body exactly at the limit succeeds with the literal bytes.
    let wire = Wire::start(vec![object_reply("\"X\"", b"1234")]).await;
    let adapter = wire_store(&wire.endpoint, "w4");
    let observed = adapter
        .read_versioned(&object_key("exact"), &limit(4))
        .await
        .unwrap();
    assert_eq!(observed.bytes, b"1234");
    let records = wire.finish().await;
    assert_requests(&records, &[get_request("w4", "exact")]);
}

#[tokio::test]
async fn w4_versioned_read_rejects_announced_over_limit() {
    let wire = Wire::start(vec![object_reply("\"L\"", &[b'x'; 64])]).await;
    let (error, records) = versioned_error(wire, 8).await;
    assert!(
        matches!(error, ObjectStoreError::LimitExceeded { .. }),
        "unexpected over-limit error: {error:?}"
    );
    assert_requests(&records, &[get_request("w4", "object")]);
}

#[tokio::test]
async fn w4_versioned_read_maps_404_and_403() {
    let wire = Wire::start(vec![xml_error(404, "NoSuchKey")]).await;
    let (error, records) = versioned_error(wire, 64).await;
    assert!(matches!(error, ObjectStoreError::NotFound { .. }));
    assert_requests(&records, &[get_request("w4", "object")]);

    let wire = Wire::start(vec![xml_error(403, "AccessDenied")]).await;
    let (error, records) = versioned_error(wire, 64).await;
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { ref detail } if detail.contains("access denied")
        ),
        "unexpected 403 error: {error:?}"
    );
    assert_requests(&records, &[get_request("w4", "object")]);
}

#[tokio::test]
async fn w4_versioned_read_requires_etag_and_length() {
    // A missing ETag never yields bytes or a token.
    let wire = Wire::start(vec![Reply::new(200, "OK").body(REV_1)]).await;
    let (error, records) = versioned_error(wire, 64).await;
    assert!(
        matches!(error, ObjectStoreError::Backend { ref detail } if detail.contains("ETag")),
        "unexpected missing-ETag error: {error:?}"
    );
    assert_requests(&records, &[get_request("w4", "object")]);

    // A blank ETag is equally unusable.
    let wire = Wire::start(vec![Reply::new(200, "OK").header("ETag", "  ").body(REV_1)]).await;
    let (error, _records) = versioned_error(wire, 64).await;
    assert!(
        matches!(error, ObjectStoreError::Backend { ref detail } if detail.contains("ETag")),
        "unexpected empty-ETag error: {error:?}"
    );

    // Missing content length is not a valid success.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"N\"")
            .omit_content_length()
            .body(REV_1),
    ])
    .await;
    let (error, records) = versioned_error(wire, 64).await;
    assert!(
        matches!(error, ObjectStoreError::Backend { ref detail } if detail.contains("content length")),
        "unexpected missing-length error: {error:?}"
    );
    assert_requests(&records, &[get_request("w4", "object")]);

    // An unusable (negative) content length is a typed failure. The SDK may
    // reject it before adapter parsing; either way no token is produced.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"N\"")
            .header("Content-Length", "-5"),
    ])
    .await;
    let (error, _records) = versioned_error(wire, 64).await;
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { .. } | ObjectStoreError::Transient { .. }
        ),
        "unexpected negative-length error: {error:?}"
    );
}

#[tokio::test]
async fn w4_versioned_read_rejects_interrupted_body() {
    let wire = Wire::start(vec![object_reply("\"T\"", b"0123456789").truncate(4)]).await;
    let (error, records) = versioned_error(wire, 64).await;
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { .. }
                | ObjectStoreError::Transient { .. }
                | ObjectStoreError::LengthMismatch { .. }
        ),
        "unexpected truncated-body error: {error:?}"
    );
    assert_requests(&records, &[get_request("w4", "object")]);
}

#[tokio::test]
async fn w4_conditional_write_preflight_emits_no_requests() {
    // Obtain an otherwise-valid token so the descriptor precedence is real.
    let wire = Wire::start(vec![object_reply("\"P\"", REV_1)]).await;
    let adapter = wire_store(&wire.endpoint, "w4");
    let token = adapter
        .read_versioned(&object_key("token"), &limit(64))
        .await
        .unwrap()
        .version;
    let _ = wire.finish().await;

    // Invalid descriptors and an over-limit write emit zero requests.
    let wire = Wire::start(Vec::new()).await;
    let adapter = wire_store(&wire.endpoint, "w4");
    let key = object_key("preflight");
    let bad_length = ContentDescriptor::new(99, ContentDigest::sha256_v1(REV_1));
    let error = adapter
        .create_if_absent(&key, &bad_length, REV_1, &limit(64))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::LengthMismatch { .. })
    ));
    let bad_digest = ContentDescriptor::new(REV_1.len() as u64, ContentDigest::sha256_v1(b"other"));
    let error = adapter
        .create_if_absent(&key, &bad_digest, REV_1, &limit(64))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::IntegrityMismatch { .. })
    ));
    let error = adapter
        .create_if_absent(&key, &ContentDescriptor::of(REV_1), REV_1, &limit(4))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::LimitExceeded { .. })
    ));
    // Descriptor validation runs before token validation.
    let error = adapter
        .compare_and_swap(&key, &token, &bad_length, REV_1, &limit(64))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::LengthMismatch { .. })
    ));
    assert_no_requests(wire, "invalid conditional descriptors").await;

    // A disabled capability is also a zero-request rejection.
    let wire = Wire::start(Vec::new()).await;
    let unqualified =
        wire_store_with_capabilities(&wire.endpoint, "w4", ObjectStoreCapabilities::NONE);
    let error = unqualified
        .create_if_absent(&key, &ContentDescriptor::of(REV_1), REV_1, &limit(64))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ConditionalWriteError::Rejected(ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        })
    ));
    assert!(matches!(
        unqualified
            .read_versioned(&key, &limit(64))
            .await
            .unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "conditional_versioned_update"
        }
    ));
    assert_no_requests(wire, "disabled conditional capability").await;
}

// ---------------------------------------------------------------------------
// W5: immutable sibling paths keep their exact semantics
// ---------------------------------------------------------------------------

#[tokio::test]
async fn w5_immutable_put_preconditions_and_digest_guarded_replace() {
    // IfAbsent success: exactly one conditional PUT.
    let wire = Wire::start(vec![Reply::new(200, "OK").header("ETag", "\"A\"")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let key = object_key("immutable");
    let outcome = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_1),
            REV_1,
            PutPrecondition::IfAbsent,
            &limit(64),
        )
        .await
        .unwrap();
    assert_eq!(outcome, PutOutcome::Created);
    let records = wire.finish().await;
    assert_requests(&records, &[put_request("w5", "immutable")]);
    assert_eq!(records[0].header("if-none-match"), Some("*"));
    assert_eq!(records[0].body, REV_1);

    // Identical existing bytes on 412 become AlreadyPresent after one GET.
    let wire = Wire::start(vec![
        xml_error(412, "PreconditionFailed"),
        object_reply("\"A\"", REV_1),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let outcome = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_1),
            REV_1,
            PutPrecondition::IfAbsent,
            &limit(64),
        )
        .await
        .unwrap();
    assert_eq!(outcome, PutOutcome::AlreadyPresent);
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            put_request("w5", "immutable"),
            get_request("w5", "immutable"),
        ],
    );

    // Different existing bytes on 412 are a typed conflict.
    let wire = Wire::start(vec![
        xml_error(412, "PreconditionFailed"),
        object_reply("\"B\"", REV_2),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_1),
            REV_1,
            PutPrecondition::IfAbsent,
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ObjectStoreError::Conflict { .. }));
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            put_request("w5", "immutable"),
            get_request("w5", "immutable"),
        ],
    );

    // IfMatch: HEAD captures the ETag, GET verifies SHA-256, then exactly one
    // ETag-guarded PUT carries the new body.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"A\"")
            .header("Content-Length", REV_1.len().to_string()),
        object_reply("\"A\"", REV_1),
        Reply::new(200, "OK").header("ETag", "\"B\""),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let outcome = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_2),
            REV_2,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limit(64),
        )
        .await
        .unwrap();
    assert_eq!(outcome, PutOutcome::Created);
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            head_request("w5", "immutable"),
            get_request("w5", "immutable"),
            put_request("w5", "immutable"),
        ],
    );
    assert_eq!(records[2].header("if-match"), Some("\"A\""));
    assert!(!records[2].has_header("if-none-match"));
    assert_eq!(records[2].body, REV_2);

    // A wrong current digest fails before any PUT.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"A\"")
            .header("Content-Length", REV_1.len().to_string()),
        object_reply("\"A\"", REV_1),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_2),
            REV_2,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_2)),
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ObjectStoreError::PreconditionFailed { .. }));
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            head_request("w5", "immutable"),
            get_request("w5", "immutable"),
        ],
    );

    // A stale ETag surfaces as PreconditionFailed from the conditional PUT.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"A\"")
            .header("Content-Length", REV_1.len().to_string()),
        object_reply("\"A\"", REV_1),
        xml_error(412, "PreconditionFailed"),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_2),
            REV_2,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ObjectStoreError::PreconditionFailed { .. }));
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            head_request("w5", "immutable"),
            get_request("w5", "immutable"),
            put_request("w5", "immutable"),
        ],
    );
    assert_eq!(records[2].body, REV_2);

    // HEAD failures are typed and never followed by a GET.
    let wire = Wire::start(vec![xml_error(404, "NoSuchKey")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_1),
            REV_1,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ObjectStoreError::NotFound { .. }));
    let records = wire.finish().await;
    assert_requests(&records, &[head_request("w5", "immutable")]);

    let wire = Wire::start(vec![
        Reply::new(200, "OK").header("Content-Length", REV_1.len().to_string()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .put(
            &key,
            &ContentDescriptor::of(REV_1),
            REV_1,
            PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
            &limit(64),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ObjectStoreError::Backend { .. }));
    let records = wire.finish().await;
    assert_requests(&records, &[head_request("w5", "immutable")]);
}

#[tokio::test]
async fn w5_immutable_put_preflight_and_capabilities_fail_closed() {
    let wire = Wire::start(Vec::new()).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let key = object_key("preflight");

    for (descriptor, body, limit_set) in [
        (
            ContentDescriptor::new(99, ContentDigest::sha256_v1(REV_1)),
            REV_1,
            limit(64),
        ),
        (
            ContentDescriptor::new(REV_1.len() as u64, ContentDigest::sha256_v1(b"other")),
            REV_1,
            limit(64),
        ),
        (ContentDescriptor::of(REV_1), REV_1, limit(4)),
    ] {
        let error = adapter
            .put(
                &key,
                &descriptor,
                body,
                PutPrecondition::IfAbsent,
                &limit_set,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                ObjectStoreError::LengthMismatch { .. }
                    | ObjectStoreError::IntegrityMismatch { .. }
                    | ObjectStoreError::LimitExceeded { .. }
            ),
            "unexpected put preflight error: {error:?}"
        );
    }

    let unqualified =
        wire_store_with_capabilities(&wire.endpoint, "w5", ObjectStoreCapabilities::NONE);
    assert!(matches!(
        unqualified
            .put(
                &key,
                &ContentDescriptor::of(REV_1),
                REV_1,
                PutPrecondition::IfAbsent,
                &limit(64),
            )
            .await
            .unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "atomic_create_if_absent"
        }
    ));
    let immutable = wire_store_with_capabilities(
        &wire.endpoint,
        "w5",
        ObjectStoreCapabilities::IMMUTABLE_BASELINE,
    );
    assert!(matches!(
        immutable
            .put(
                &key,
                &ContentDescriptor::of(REV_1),
                REV_1,
                PutPrecondition::IfMatch(ContentDigest::sha256_v1(REV_1)),
                &limit(64),
            )
            .await
            .unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "conditional_replace"
        }
    ));
    assert_no_requests(wire, "put preflight").await;
}

#[tokio::test]
async fn w5_whole_and_ranged_get_paths() {
    let key = object_key("object");
    let text = b"0123456789";

    // Whole-object GET returns exact literal bytes.
    let wire = Wire::start(vec![object_reply("\"A\"", text)]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert_eq!(adapter.get(&key, None, &limit(64)).await.unwrap(), text);
    let records = wire.finish().await;
    assert_requests(&records, &[get_request("w5", "object")]);
    assert!(!records[0].has_header("range"));

    // Missing object maps to NotFound for the whole-object path.
    let wire = Wire::start(vec![xml_error(404, "NoSuchKey")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert!(matches!(
        adapter.get(&key, None, &limit(64)).await.unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    let _ = wire.finish().await;

    // An unprefixed store composes keys without a namespace prefix.
    let wire = Wire::start(vec![object_reply("\"A\"", text)]).await;
    let unprefixed = wire_store(&wire.endpoint, "");
    assert_eq!(unprefixed.get(&key, None, &limit(64)).await.unwrap(), text);
    let records = wire.finish().await;
    assert_requests(&records, &[get_request("", "object")]);
}

#[tokio::test]
async fn w5_ranged_get_paths_are_exact_or_typed() {
    let key = object_key("object");

    // Exact ranged GET.
    let wire = Wire::start(vec![
        Reply::new(206, "Partial Content")
            .header("ETag", "\"A\"")
            .header("Content-Range", "bytes 2-4/10")
            .body(b"234".to_vec()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let bytes = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap();
    assert_eq!(bytes, b"234");
    let records = wire.finish().await;
    assert_requests(&records, &[get_request("w5", "object")]);
    assert_eq!(records[0].header("range"), Some("bytes=2-4"));

    // A shifted Content-Range is a typed range failure.
    let wire = Wire::start(vec![
        Reply::new(206, "Partial Content")
            .header("Content-Range", "bytes 3-5/10")
            .body(b"234".to_vec()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ObjectStoreError::RangeLengthMismatch { .. }
    ));
    let _ = wire.finish().await;

    // A missing Content-Range is rejected, never treated as full success.
    let wire = Wire::start(vec![
        Reply::new(206, "Partial Content").body(b"234".to_vec()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { ref detail } if detail.contains("Content-Range")
        ),
        "unexpected missing Content-Range error: {error:?}"
    );
    let _ = wire.finish().await;

    // A declared length inconsistent with the exact range is rejected.
    let wire = Wire::start(vec![
        Reply::new(206, "Partial Content")
            .header("Content-Range", "bytes 2-4/10")
            .header("Content-Length", "4")
            .body(b"234".to_vec()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ObjectStoreError::RangeLengthMismatch { .. }
    ));
    let _ = wire.finish().await;

    // A close-delimited ranged body shorter than the requested span is
    // rejected after streaming.
    let wire = Wire::start(vec![
        Reply::new(206, "Partial Content")
            .header("Content-Range", "bytes 2-4/10")
            .omit_content_length()
            .body(b"23".to_vec()),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ObjectStoreError::RangeLengthMismatch { .. }
    ));
    let _ = wire.finish().await;

    // 416 maps to a typed backend failure.
    let wire = Wire::start(vec![xml_error(416, "InvalidRange")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter
        .get(&key, Some(ByteRange::new(2, 3)), &limit(8))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ObjectStoreError::Backend { ref detail } if detail.contains("range")
    ));
    let _ = wire.finish().await;
}

#[tokio::test]
async fn w5_range_preflight_fails_closed() {
    let wire = Wire::start(Vec::new()).await;
    let key = object_key("object");
    let adapter = wire_store(&wire.endpoint, "w5");
    for (range, max_bytes) in [
        (ByteRange::new(0, 0), 64),
        (ByteRange::new(u64::MAX, 1), 64),
        (ByteRange::new(0, 9), 8),
    ] {
        assert!(
            adapter
                .get(&key, Some(range), &limit(max_bytes))
                .await
                .is_err(),
            "range preflight must fail"
        );
    }
    let no_range = wire_store_with_capabilities(
        &wire.endpoint,
        "w5",
        ObjectStoreCapabilities::IMMUTABLE_BASELINE.with_range_read(false),
    );
    assert!(matches!(
        no_range
            .get(&key, Some(ByteRange::new(0, 1)), &limit(4))
            .await
            .unwrap_err(),
        ObjectStoreError::UnsupportedCapability {
            capability: "range_read"
        }
    ));
    assert_no_requests(wire, "range preflight").await;
}

#[tokio::test]
async fn w5_head_paths_report_digest_or_fail_typed() {
    let key = object_key("object");
    let text = b"0123456789";

    // HEAD reports the digest and length using HEAD plus one bounded GET.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"A\"")
            .header("Content-Length", text.len().to_string()),
        object_reply("\"A\"", text),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let metadata = adapter.head(&key).await.unwrap();
    assert_eq!(metadata.length, text.len() as u64);
    assert_eq!(metadata.digest, ContentDigest::sha256_v1(text));
    assert_eq!(metadata.key, key);
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[head_request("w5", "object"), get_request("w5", "object")],
    );

    // HEAD 404 is NotFound.
    let wire = Wire::start(vec![xml_error(404, "NoSuchKey")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert!(matches!(
        adapter.head(&key).await.unwrap_err(),
        ObjectStoreError::NotFound { .. }
    ));
    let _ = wire.finish().await;

    // A missing HEAD content length is a typed backend failure.
    let wire = Wire::start(vec![Reply::new(200, "OK").omit_content_length()]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let error = adapter.head(&key).await.unwrap_err();
    assert!(
        matches!(
            error,
            ObjectStoreError::Backend { ref detail } if detail.contains("content length")
        ),
        "unexpected missing HEAD length error: {error:?}"
    );
    let _ = wire.finish().await;

    // A declared length that disagrees with the observed body is rejected.
    let wire = Wire::start(vec![
        Reply::new(200, "OK")
            .header("ETag", "\"A\"")
            .header("Content-Length", "10"),
        object_reply("\"A\"", b"short"),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert!(matches!(
        adapter.head(&key).await.unwrap_err(),
        ObjectStoreError::LengthMismatch { .. }
    ));
    let _ = wire.finish().await;
}

#[tokio::test]
async fn w5_delete_and_bucket_provisioning_paths() {
    let key = object_key("object");

    // Deletes are idempotent on success and typed on failure.
    let wire = Wire::start(vec![Reply::new(204, "No Content")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    adapter.delete(&key).await.unwrap();
    let records = wire.finish().await;
    assert_requests(&records, &[delete_request("w5", "object")]);

    let wire = Wire::start(vec![xml_error(403, "AccessDenied")]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert!(matches!(
        adapter.delete(&key).await.unwrap_err(),
        ObjectStoreError::Backend { .. }
    ));
    let _ = wire.finish().await;

    // Bucket creation treats 409 as already existing and other failures as
    // typed errors.
    let wire = Wire::start(vec![Reply::new(200, "OK")]).await;
    let unprefixed = wire_store(&wire.endpoint, "");
    unprefixed.create_bucket_if_absent().await.unwrap();
    let records = wire.finish().await;
    assert_requests(&records, &[bucket_request()]);

    let wire = Wire::start(vec![xml_error(409, "BucketAlreadyOwnedByYou")]).await;
    let unprefixed = wire_store(&wire.endpoint, "");
    unprefixed.create_bucket_if_absent().await.unwrap();
    let _ = wire.finish().await;

    let wire = Wire::start(vec![xml_error(403, "AccessDenied")]).await;
    let unprefixed = wire_store(&wire.endpoint, "");
    assert!(matches!(
        unprefixed.create_bucket_if_absent().await.unwrap_err(),
        ObjectStoreError::Backend { .. }
    ));
    let _ = wire.finish().await;
}

#[tokio::test]
async fn w5_timeouts_and_dropped_connections_are_unknown_for_writes() {
    let slow_store = |endpoint: &str| {
        wire_store_with_timeouts(
            endpoint,
            "w5",
            qualified_capabilities(),
            Duration::from_millis(250),
            Duration::from_millis(200),
        )
    };

    // An operation timeout maps to ObjectStoreError::Timeout for immutable I/O.
    let wire = Wire::start(vec![
        Reply::new(204, "No Content").delay(Duration::from_millis(800)),
    ])
    .await;
    let adapter = slow_store(&wire.endpoint);
    assert!(matches!(
        adapter.delete(&object_key("slow")).await.unwrap_err(),
        ObjectStoreError::Timeout
    ));
    let _ = wire.finish().await;

    // The same timeout on a conditional PUT is an unknown outcome.
    let wire = Wire::start(vec![
        Reply::new(200, "OK").delay(Duration::from_millis(800)),
    ])
    .await;
    let adapter = slow_store(&wire.endpoint);
    assert!(matches!(
        adapter
            .create_if_absent(
                &object_key("slow"),
                &ContentDescriptor::of(REV_1),
                REV_1,
                &limit(64),
            )
            .await,
        Err(ConditionalWriteError::OutcomeUnknown(
            ObjectStoreError::Timeout
        ))
    ));
    let _ = wire.finish().await;

    // A dropped immutable connection is a typed transport failure.
    let wire = Wire::start(vec![Reply::drop_connection()]).await;
    let adapter = wire_store(&wire.endpoint, "w5");
    assert!(
        adapter.delete(&object_key("drop")).await.is_err(),
        "dropped response must not be reported as success"
    );
    let _ = wire.finish().await;
}

#[tokio::test]
async fn w5_advertised_capabilities_and_debug_redaction() {
    let wire = Wire::start(Vec::new()).await;
    let config = S3Config::new(
        &wire.endpoint,
        "us-east-1",
        BUCKET,
        "wire-access",
        "wire-secret-value",
    )
    .with_session_token("wire-session-token")
    .with_prefix("w5")
    .with_force_path_style(true)
    .with_timeouts(Duration::from_millis(250), Duration::from_secs(2))
    .with_capabilities(qualified_capabilities());
    let debug = format!("{config:?}");
    assert!(debug.contains(BUCKET));
    assert!(!debug.contains("wire-secret-value"));
    assert!(!debug.contains("wire-access"));
    assert!(!debug.contains("wire-session-token"));

    let adapter = S3ObjectStore::new(config).expect("valid config");
    assert_eq!(adapter.advertised_capabilities(), qualified_capabilities());
    assert_eq!(adapter.capabilities(), qualified_capabilities());
    let debug = format!("{adapter:?}");
    assert!(debug.contains(BUCKET));
    assert!(!debug.contains("wire-secret-value"));

    // A qualified RustFS reference configuration still keeps the conditional
    // capability default-off.
    let reference = S3Config::rustfs(&wire.endpoint, "us-east-1", BUCKET, "a", "b");
    let reference = S3ObjectStore::new(reference).expect("valid config");
    assert!(
        !reference
            .advertised_capabilities()
            .conditional_versioned_update
    );
    assert_no_requests(wire, "capability inspection").await;
}

#[test]
fn w5_rejects_malformed_configuration_without_network() {
    let bad_prefix = S3Config::new("http://127.0.0.1:1", "r", BUCKET, "a", "b").with_prefix("/bad");
    assert!(S3ObjectStore::new(bad_prefix).is_err());
    let trailing_prefix =
        S3Config::new("http://127.0.0.1:1", "r", BUCKET, "a", "b").with_prefix("bad/");
    assert!(S3ObjectStore::new(trailing_prefix).is_err());
    let empty_endpoint = S3Config::new("", "r", BUCKET, "a", "b");
    assert!(S3ObjectStore::new(empty_endpoint).is_err());
    let empty_bucket = S3Config::new("http://127.0.0.1:1", "r", "", "a", "b");
    assert!(S3ObjectStore::new(empty_bucket).is_err());
    // The builder executes without I/O; no connection is attempted here.
    let _ = S3Config::new("http://127.0.0.1:1", "r", BUCKET, "a", "b")
        .with_force_path_style(false)
        .with_timeouts(Duration::from_secs(1), Duration::from_secs(1));
}

#[tokio::test]
async fn w5_store_stays_usable_after_typed_failures() {
    // A failed conditional operation does not poison the adapter: the same
    // instance performs a subsequent successful read.
    let wire = Wire::start(vec![
        xml_error(412, "PreconditionFailed"),
        object_reply("\"A\"", REV_1),
    ])
    .await;
    let adapter = wire_store(&wire.endpoint, "w5");
    let key = object_key("resilient");
    assert!(matches!(
        adapter
            .create_if_absent(&key, &ContentDescriptor::of(REV_1), REV_1, &limit(64))
            .await,
        Err(ConditionalWriteError::Conflict)
    ));
    assert_eq!(
        adapter
            .read_versioned(&key, &limit(64))
            .await
            .unwrap()
            .bytes,
        REV_1
    );
    let records = wire.finish().await;
    assert_requests(
        &records,
        &[
            put_request("w5", "resilient"),
            get_request("w5", "resilient"),
        ],
    );
}
