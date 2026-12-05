//! Test-only `tracing` collector for the D01 child server process.
//!
//! This is an **oracle**, never production logging: it exists so a parent test can
//! prove that the real production events were emitted, with the expected fixed
//! fields, and that they leak nothing. It is installed only in the separate child
//! OS process (`d01_child_server`), never by the library and never by the parent
//! harness. No dependency is added: the collector uses the already-pinned
//! `tracing`/`tracing-core` APIs.

use std::fmt;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

/// Exact compiled module target of the production tracing boundary.
pub const TARGET: &str = "quervant_distributed::rpc::server";

/// Maximum number of recorded events.
pub const MAX_EVENTS: usize = 256;
/// Maximum bytes per recorded event line.
pub const MAX_EVENT_BYTES: usize = 2 * 1024;
/// Maximum total bytes retained.
pub const MAX_TOTAL_BYTES: usize = 128 * 1024;
/// Prefix for a captured line.
pub const LINE_PREFIX: &str = "D01_TRACE ";
/// Emitted once when a bound is exceeded.
pub const OVERFLOW_MARKER: &str = "D01_TRACE_OVERFLOW";

/// Collector state, shared by every worker thread in the child runtime.
pub struct TraceCapture {
    events: AtomicU64,
    bytes: AtomicU64,
    next_span: AtomicU64,
    overflowed: AtomicBool,
    out: Mutex<()>,
}

impl TraceCapture {
    /// Creates an empty collector.
    #[must_use]
    pub fn new() -> Self {
        Self {
            events: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            next_span: AtomicU64::new(1),
            overflowed: AtomicBool::new(false),
            out: Mutex::new(()),
        }
    }

    fn overflow(&self) {
        if !self.overflowed.swap(true, Ordering::SeqCst) {
            let _guard = self
                .out
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{OVERFLOW_MARKER}");
            let _ = stderr.flush();
        }
    }
}

impl Default for TraceCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TraceCapture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TraceCapture")
            .field("events", &self.events.load(Ordering::Relaxed))
            .field("overflowed", &self.overflowed.load(Ordering::Relaxed))
            .finish()
    }
}

struct FieldVisitor {
    fields: Vec<(String, String)>,
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.fields
            .push((field.name().to_owned(), format!("{value:?}")));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields
            .push((field.name().to_owned(), format!("{value:?}")));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields
            .push((field.name().to_owned(), value.to_string()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields
            .push((field.name().to_owned(), value.to_string()));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.fields
            .push((field.name().to_owned(), value.to_string()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields
            .push((field.name().to_owned(), value.to_string()));
    }
}

impl Subscriber for TraceCapture {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == TARGET && *metadata.level() <= Level::DEBUG
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if metadata.target() == TARGET && *metadata.level() <= Level::DEBUG {
            // Always consult `enabled` so a callsite cannot be cached as
            // permanently disabled.
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        if !self.enabled(event.metadata()) {
            return;
        }
        let count = self.events.fetch_add(1, Ordering::SeqCst);
        if count as usize >= MAX_EVENTS {
            self.overflow();
            return;
        }

        let mut visitor = FieldVisitor { fields: Vec::new() };
        event.record(&mut visitor);

        let mut line = String::with_capacity(128);
        line.push_str(LINE_PREFIX);
        line.push_str("target=");
        line.push_str(event.metadata().target());
        for (name, value) in &visitor.fields {
            line.push(' ');
            line.push_str(name);
            line.push('=');
            if !value.starts_with('"') && value.contains(' ') {
                // Formatted arguments (notably the event message) arrive
                // unquoted; quote them so the line stays unambiguous.
                line.push('"');
                line.push_str(value);
                line.push('"');
            } else {
                line.push_str(value);
            }
        }

        if line.len() > MAX_EVENT_BYTES {
            self.overflow();
            return;
        }
        let total = self.bytes.fetch_add(line.len() as u64, Ordering::SeqCst) as usize + line.len();
        if total > MAX_TOTAL_BYTES {
            self.overflow();
            return;
        }

        let _guard = self
            .out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "{line}");
        let _ = stderr.flush();
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}
