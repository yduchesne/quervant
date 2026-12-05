//! The bounded finite transport-diagnostic producer and its demand-facing stream.
//!
//! There is exactly one channel of capacity one, one tracked producer task per
//! admitted probe, and at most one reserved-or-queued application frame at a
//! time. No frame is built before a channel slot has been reserved, so a stalled
//! consumer cannot cause whole-transcript materialization.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::Stream;
use tokio::sync::mpsc;
use tokio::time::{Instant, Sleep};
use tokio_util::sync::CancellationToken;

use super::ServiceStats;
use super::error::{ErrorCode, ServiceError};
use super::types::{ProbeEvent, ProbeSpec, RequestContext, ResultStream};

/// The terminal state shared between a producer and its consumer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProducerOutcome {
    /// The producer has not reached a terminal state yet.
    Running,
    /// The producer emitted a complete `Start`/`Samples`/`End` transcript.
    Completed,
    /// The producer stopped without a successful `End`.
    Failed(ErrorCode),
}

/// A boxed producer task.
pub(crate) type ProducerFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// A freshly opened probe: the demand-facing stream and the producer to track.
pub(crate) struct ProbeHandle {
    pub(crate) stream: ResultStream<ProbeEvent>,
    pub(crate) producer: ProducerFuture,
}

fn read_outcome(shared: &Mutex<ProducerOutcome>) -> ProducerOutcome {
    match shared.lock() {
        Ok(guard) => *guard,
        Err(_) => ProducerOutcome::Failed(ErrorCode::Internal),
    }
}

fn write_outcome(shared: &Mutex<ProducerOutcome>, outcome: ProducerOutcome) -> bool {
    match shared.lock() {
        Ok(mut guard) => {
            *guard = outcome;
            true
        }
        Err(_) => false,
    }
}

/// Opens a bounded probe producer and its consumer stream.
pub(crate) fn open(
    context: RequestContext,
    spec: ProbeSpec,
    negotiated: super::types::NegotiationResult,
    stats: Arc<ServiceStats>,
) -> ProbeHandle {
    let outcome = Arc::new(Mutex::new(ProducerOutcome::Running));
    let (sender, receiver) = mpsc::channel::<ProbeEvent>(1);

    let stream = ProbeStream {
        receiver,
        outcome: Arc::clone(&outcome),
        cancel: context.cancellation_token(),
        deadline: context.deadline(),
        request_id: context.request_id(),
        stats: Arc::clone(&stats),
        deadline_sleep: Box::pin(tokio::time::sleep_until(context.deadline())),
        cancel_wait: None,
        finished: false,
    };

    let producer: ProducerFuture = Box::pin(run_producer(
        context, spec, negotiated, sender, outcome, stats,
    ));

    ProbeHandle {
        stream: Box::pin(stream),
        producer,
    }
}

async fn run_producer(
    context: RequestContext,
    spec: ProbeSpec,
    negotiated: super::types::NegotiationResult,
    mut sender: mpsc::Sender<ProbeEvent>,
    outcome: Arc<Mutex<ProducerOutcome>>,
    stats: Arc<ServiceStats>,
) {
    let mut guard = ProducerGuard::new(outcome, Arc::clone(&stats));
    match produce(&context, &spec, &negotiated, &mut sender, &stats).await {
        Ok(()) => guard.complete(),
        Err(code) => guard.fail(code),
    }
}

async fn produce(
    context: &RequestContext,
    spec: &ProbeSpec,
    negotiated: &super::types::NegotiationResult,
    sender: &mut mpsc::Sender<ProbeEvent>,
    stats: &ServiceStats,
) -> Result<(), ErrorCode> {
    context.check_live().map_err(|error| error.code())?;

    // Start: reserve before building.
    {
        let permit = reserve(sender, context).await?;
        context.check_live().map_err(|error| error.code())?;
        permit.send(ProbeEvent::Start {
            negotiated: negotiated.clone(),
            sample_count: spec.sample_count(),
            sample_bytes: spec.sample_bytes(),
            interval_ms: spec.interval_ms(),
        });
    }

    for sequence in 1..=spec.sample_count() {
        if sequence > 1 {
            wait_interval(
                context,
                Duration::from_millis(u64::from(spec.interval_ms())),
            )
            .await?;
        }
        context.check_live().map_err(|error| error.code())?;
        let permit = reserve(sender, context).await?;
        context.check_live().map_err(|error| error.code())?;
        // Build only after the slot is reserved.
        let byte = u8::try_from(sequence % 251).map_err(|_| ErrorCode::Internal)?;
        let data = vec![byte; spec.sample_bytes() as usize];
        permit.send(ProbeEvent::Sample { sequence, data });
        stats.sample_enqueued();
    }

    context.check_live().map_err(|error| error.code())?;
    let terminal_sequence = spec
        .sample_count()
        .checked_add(1)
        .ok_or(ErrorCode::Internal)?;
    {
        let permit = reserve(sender, context).await?;
        context.check_live().map_err(|error| error.code())?;
        permit.send(ProbeEvent::End {
            sequence: terminal_sequence,
            emitted_samples: spec.sample_count(),
            payload_bytes: spec.total_payload(),
        });
    }
    Ok(())
}

async fn reserve<'a>(
    sender: &'a mut mpsc::Sender<ProbeEvent>,
    context: &RequestContext,
) -> Result<mpsc::Permit<'a, ProbeEvent>, ErrorCode> {
    let cancel = context.cancellation_token();
    let deadline = context.deadline();
    tokio::select! {
        biased;
        () = tokio::time::sleep_until(deadline) => Err(ErrorCode::DeadlineExceeded),
        () = cancel.cancelled() => Err(ErrorCode::Cancelled),
        permit = sender.reserve() => permit.map_err(|_| ErrorCode::Cancelled),
    }
}

async fn wait_interval(context: &RequestContext, interval: Duration) -> Result<(), ErrorCode> {
    let cancel = context.cancellation_token();
    let deadline = context.deadline();
    tokio::select! {
        biased;
        () = tokio::time::sleep_until(deadline) => Err(ErrorCode::DeadlineExceeded),
        () = cancel.cancelled() => Err(ErrorCode::Cancelled),
        () = tokio::time::sleep(interval) => Ok(()),
    }
}

/// Records the terminal outcome exactly once and releases the producer counter.
struct ProducerGuard {
    outcome: Arc<Mutex<ProducerOutcome>>,
    stats: Arc<ServiceStats>,
    finished: bool,
}

impl ProducerGuard {
    fn new(outcome: Arc<Mutex<ProducerOutcome>>, stats: Arc<ServiceStats>) -> Self {
        stats.producer_started();
        Self {
            outcome,
            stats,
            finished: false,
        }
    }

    fn complete(&mut self) {
        if write_outcome(&self.outcome, ProducerOutcome::Completed) {
            self.finished = true;
        } else {
            // A poisoned terminal lock can never be reported as success.
            self.finished = false;
        }
    }

    fn fail(&mut self, code: ErrorCode) {
        self.finished = write_outcome(&self.outcome, ProducerOutcome::Failed(code));
    }
}

impl Drop for ProducerGuard {
    fn drop(&mut self) {
        let outcome = if self.finished {
            read_outcome(&self.outcome)
        } else {
            let failed = ProducerOutcome::Failed(ErrorCode::Internal);
            write_outcome(&self.outcome, failed);
            failed
        };
        match outcome {
            ProducerOutcome::Completed => self.stats.producer_completed(),
            ProducerOutcome::Failed(ErrorCode::DeadlineExceeded) => {
                self.stats.producer_deadline_stop()
            }
            ProducerOutcome::Failed(ErrorCode::Cancelled) => self.stats.producer_cancelled_stop(),
            ProducerOutcome::Failed(_) | ProducerOutcome::Running => {
                self.stats.producer_internal_stop();
            }
        }
        self.stats.producer_released();
    }
}

/// The demand-facing consumer of one probe transcript.
struct ProbeStream {
    receiver: mpsc::Receiver<ProbeEvent>,
    outcome: Arc<Mutex<ProducerOutcome>>,
    cancel: CancellationToken,
    deadline: Instant,
    request_id: super::types::RequestId,
    stats: Arc<ServiceStats>,
    deadline_sleep: Pin<Box<Sleep>>,
    cancel_wait: Option<Pin<Box<tokio_util::sync::WaitForCancellationFutureOwned>>>,
    finished: bool,
}

impl ProbeStream {
    fn fail(&mut self, code: ErrorCode) -> ServiceError {
        self.finished = true;
        self.cancel.cancel();
        self.receiver.close();
        ServiceError::new(code, Some(self.request_id))
    }
}

impl Stream for ProbeStream {
    type Item = Result<ProbeEvent, ServiceError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.finished {
            return Poll::Ready(None);
        }

        // A producer-reported terminal failure always wins over frames that are
        // still buffered in the channel.
        match read_outcome(&this.outcome) {
            ProducerOutcome::Failed(code) => {
                let error = this.fail(code);
                return Poll::Ready(Some(Err(error)));
            }
            ProducerOutcome::Running | ProducerOutcome::Completed => {}
        }

        if Instant::now() >= this.deadline {
            let error = this.fail(ErrorCode::DeadlineExceeded);
            return Poll::Ready(Some(Err(error)));
        }
        if this.cancel.is_cancelled() {
            let error = this.fail(ErrorCode::Cancelled);
            return Poll::Ready(Some(Err(error)));
        }

        match this.receiver.poll_recv(cx) {
            Poll::Ready(Some(event)) => {
                // Re-check liveness after the await point before reporting success.
                if Instant::now() >= this.deadline {
                    let error = this.fail(ErrorCode::DeadlineExceeded);
                    return Poll::Ready(Some(Err(error)));
                }
                if this.cancel.is_cancelled() {
                    let error = this.fail(ErrorCode::Cancelled);
                    return Poll::Ready(Some(Err(error)));
                }
                if matches!(event, ProbeEvent::Sample { .. }) {
                    this.stats.sample_received();
                }
                Poll::Ready(Some(Ok(event)))
            }
            Poll::Ready(None) => {
                // The channel is closed: the terminal state decides the outcome.
                let outcome = read_outcome(&this.outcome);
                match outcome {
                    ProducerOutcome::Completed => {
                        this.finished = true;
                        Poll::Ready(None)
                    }
                    ProducerOutcome::Failed(code) => {
                        let error = this.fail(code);
                        Poll::Ready(Some(Err(error)))
                    }
                    ProducerOutcome::Running => {
                        let error = this.fail(ErrorCode::Internal);
                        Poll::Ready(Some(Err(error)))
                    }
                }
            }
            Poll::Pending => {
                if this.deadline_sleep.as_mut().poll(cx).is_ready() {
                    let error = this.fail(ErrorCode::DeadlineExceeded);
                    return Poll::Ready(Some(Err(error)));
                }
                let cancel = this.cancel.clone();
                if this.cancel_wait.is_none() {
                    this.cancel_wait = Some(Box::pin(cancel.cancelled_owned()));
                }
                let wait = this.cancel_wait.as_mut().expect("just inserted");
                if wait.as_mut().poll(cx).is_ready() {
                    let error = this.fail(ErrorCode::Cancelled);
                    return Poll::Ready(Some(Err(error)));
                }
                Poll::Pending
            }
        }
    }
}

impl Drop for ProbeStream {
    fn drop(&mut self) {
        // Dropping a reader is an intentional cancellation, not a success.
        self.cancel.cancel();
        self.receiver.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::StreamExt;
    use tokio::sync::Semaphore;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::service::admission::{RpcLimits, WorkPermits};
    use crate::service::types::{
        Method, Negotiated, PROTOCOL_V1, Principal, RequestId, ServiceRole,
    };

    fn stats() -> Arc<ServiceStats> {
        Arc::new(ServiceStats::new())
    }

    fn transcript() -> crate::service::types::NegotiationResult {
        crate::service::types::NegotiationResult::new(
            RequestId::new(&[5u8; 16]).expect("id"),
            PROTOCOL_V1,
            vec![1, 2],
            vec![2],
            ServiceRole::SearchNode,
            RpcLimits::default().transport_limits(),
        )
    }

    fn context_with(
        deadline: Instant,
        cancel: CancellationToken,
        stats: &Arc<ServiceStats>,
    ) -> RequestContext {
        let global = Arc::new(Semaphore::new(16));
        let principal = Arc::new(Semaphore::new(4));
        let permits =
            WorkPermits::try_acquire(&global, &principal, Arc::clone(stats)).expect("permits");
        RequestContext::new(
            Principal::new("probe-tester".to_owned(), ServiceRole::Coordinator),
            RequestId::new(&[5u8; 16]).expect("id"),
            Method::ProbeTransport,
            Negotiated::new(PROTOCOL_V1, vec![2]),
            deadline,
            cancel,
            permits,
        )
    }

    async fn collect(mut stream: ResultStream<ProbeEvent>) -> (Vec<ProbeEvent>, Option<ErrorCode>) {
        let mut events = Vec::new();
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => events.push(event),
                Err(error) => return (events, Some(error.code())),
            }
        }
        (events, None)
    }

    #[tokio::test(start_paused = true)]
    async fn u18_interval_spacing_and_immediate_first_sample() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(5),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(3, 4, 10, 12),
            transcript(),
            Arc::clone(&stats),
        );
        let producer_stats = Arc::clone(&stats);
        let producer = tokio::spawn(async move {
            handle.producer.await;
            producer_stats
        });

        let mut stream = handle.stream;
        let start = stream.next().await.expect("item").expect("start");
        assert!(matches!(start, ProbeEvent::Start { .. }));

        // Sample 1 is immediate.
        let first = stream.next().await.expect("item").expect("sample 1");
        match first {
            ProbeEvent::Sample { sequence, data } => {
                assert_eq!(sequence, 1);
                assert_eq!(data, vec![1u8; 4]);
            }
            other => panic!("unexpected {other:?}"),
        }

        // Nine milliseconds later sample 2 must not be available.
        tokio::time::advance(Duration::from_millis(9)).await;
        tokio::task::yield_now().await;
        assert_eq!(stats.snapshot().samples_enqueued(), 1);
        assert_eq!(stats.snapshot().samples_received(), 1);

        tokio::time::advance(Duration::from_millis(1)).await;
        let second = stream.next().await.expect("item").expect("sample 2");
        match second {
            ProbeEvent::Sample { sequence, data } => {
                assert_eq!(sequence, 2);
                assert_eq!(data, vec![2u8; 4]);
            }
            other => panic!("unexpected {other:?}"),
        }

        let (events, error) = collect(stream).await;
        assert_eq!(error, None);
        assert_eq!(events.len(), 2, "sample 3 then end");
        assert!(matches!(events[0], ProbeEvent::Sample { sequence: 3, .. }));
        match events[1] {
            ProbeEvent::End {
                sequence,
                emitted_samples,
                payload_bytes,
            } => {
                assert_eq!(sequence, 4);
                assert_eq!(emitted_samples, 3);
                assert_eq!(payload_bytes, 12);
            }
            ref other => panic!("unexpected {other:?}"),
        }

        let producer_stats = producer.await.expect("producer task");
        let snapshot = producer_stats.snapshot();
        assert_eq!(snapshot.active_producers(), 0);
        assert_eq!(snapshot.completed_producers(), 1);
        assert_eq!(snapshot.samples_enqueued(), 3);
        assert_eq!(snapshot.samples_received(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn u19_blocked_reserve_expires_at_deadline_and_releases() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_millis(50),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(4, 8, 1_000, 32),
            transcript(),
            Arc::clone(&stats),
        );
        let producer_stats = Arc::clone(&stats);
        let producer = tokio::spawn(async move {
            handle.producer.await;
            producer_stats
        });
        let mut stream = handle.stream;
        // Read Start, then stop reading so the channel stays full.
        let _ = stream.next().await.expect("item").expect("start");
        tokio::task::yield_now().await;
        assert_eq!(stats.snapshot().active_producers(), 1);

        tokio::time::advance(Duration::from_millis(50)).await;
        let next = stream.next().await.expect("terminal item");
        assert_eq!(
            next.err().map(|e| e.code()),
            Some(ErrorCode::DeadlineExceeded)
        );
        assert!(stream.next().await.is_none(), "terminal then EOF");

        let snapshot = producer.await.expect("producer").snapshot();
        assert_eq!(snapshot.active_producers(), 0);
        assert_eq!(snapshot.deadline_stops(), 1);
        assert_eq!(snapshot.active_work(), 0, "permits released");
    }

    #[tokio::test(start_paused = true)]
    async fn u19_dropping_reader_cancels_producer_and_releases() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(30),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(64, 8, 1_000, 512),
            transcript(),
            Arc::clone(&stats),
        );
        let producer_stats = Arc::clone(&stats);
        let producer = tokio::spawn(async move {
            handle.producer.await;
            producer_stats
        });
        let mut stream = handle.stream;
        let _ = stream.next().await.expect("item").expect("start");
        tokio::task::yield_now().await;
        assert_eq!(stats.snapshot().active_producers(), 1);
        drop(stream);

        let snapshot = producer.await.expect("producer").snapshot();
        assert_eq!(snapshot.active_producers(), 0);
        assert_eq!(snapshot.cancelled_stops(), 1);
        assert_eq!(snapshot.active_work(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn u20_queue_holds_at_most_one_reserved_frame() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(30),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(64, 16, 0, 1_024),
            transcript(),
            Arc::clone(&stats),
        );
        let producer_stats = Arc::clone(&stats);
        let producer = tokio::spawn(async move {
            handle.producer.await;
            producer_stats
        });
        let mut stream = handle.stream;
        let _ = stream.next().await.expect("item").expect("start");
        // Without further reads the producer may enqueue at most one sample.
        for _ in 0..10 {
            tokio::time::advance(Duration::from_millis(10)).await;
            tokio::task::yield_now().await;
            assert!(
                stats.snapshot().samples_enqueued() <= 1,
                "queue depth one, produced {}",
                stats.snapshot().samples_enqueued()
            );
        }
        drop(stream);
        let _ = producer.await.expect("producer");
    }

    #[tokio::test(start_paused = true)]
    async fn u21_maximum_shape_and_maximum_payload() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(30),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(128, 8_192, 0, 1_048_576),
            transcript(),
            Arc::clone(&stats),
        );
        let producer_stats = Arc::clone(&stats);
        let producer = tokio::spawn(async move {
            handle.producer.await;
            producer_stats
        });
        let mut stream = handle.stream;
        let mut samples = 0u32;
        let mut total = 0u64;
        let mut end = None;
        while let Some(item) = stream.next().await {
            match item.expect("event") {
                ProbeEvent::Start {
                    sample_count,
                    sample_bytes,
                    interval_ms,
                    ..
                } => {
                    assert_eq!((sample_count, sample_bytes, interval_ms), (128, 8_192, 0));
                }
                ProbeEvent::Sample { sequence, data } => {
                    samples += 1;
                    assert_eq!(sequence, samples);
                    assert_eq!(data.len(), 8_192);
                    let expected = u8::try_from(sequence % 251).expect("byte");
                    assert!(data.iter().all(|byte| *byte == expected));
                    total += data.len() as u64;
                }
                ProbeEvent::End {
                    sequence,
                    emitted_samples,
                    payload_bytes,
                } => {
                    end = Some((sequence, emitted_samples, payload_bytes));
                }
            }
        }
        assert_eq!(samples, 128);
        assert_eq!(total, 1_048_576);
        assert_eq!(end, Some((129, 128, 1_048_576)));
        let snapshot = producer.await.expect("producer").snapshot();
        assert_eq!(snapshot.completed_producers(), 1);
        assert_eq!(snapshot.samples_enqueued(), 128);
    }

    #[tokio::test(start_paused = true)]
    async fn u23_unexpected_channel_close_reports_internal() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(5),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(3, 1, 0, 3),
            transcript(),
            Arc::clone(&stats),
        );
        let mut stream = handle.stream;
        // Drop the producer without ever running it: the channel closes while the
        // shared outcome is still `Running`.
        drop(handle.producer);
        let first = stream.next().await.expect("terminal item");
        assert_eq!(first.err().map(|e| e.code()), Some(ErrorCode::Internal));
        assert!(stream.next().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn u23_producer_drop_guard_marks_internal_failure() {
        let stats = stats();
        {
            let _guard = ProducerGuard::new(
                Arc::new(Mutex::new(ProducerOutcome::Running)),
                Arc::clone(&stats),
            );
            // Guard dropped mid-flight.
        }
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.internal_stops(), 1);
        assert_eq!(snapshot.active_producers(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn u23_normal_completion_is_reported_once() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(5),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(1, 1, 0, 1),
            transcript(),
            Arc::clone(&stats),
        );
        let producer = tokio::spawn(handle.producer);
        let (events, error) = collect(handle.stream).await;
        producer.await.expect("producer task");
        assert_eq!(error, None);
        assert_eq!(events.len(), 3, "start, sample, end");
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.completed_producers(), 1);
        assert_eq!(snapshot.internal_stops(), 0);
        assert_eq!(snapshot.deadline_stops(), 0);
        assert_eq!(snapshot.cancelled_stops(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn u16_producer_never_emits_end_after_deadline() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_millis(5),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(64, 2, 1_000, 128),
            transcript(),
            Arc::clone(&stats),
        );
        let (events, error) = collect(handle.stream).await;
        handle.producer.await;
        assert_eq!(error, Some(ErrorCode::DeadlineExceeded));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ProbeEvent::End { .. })),
            "no End may be enqueued after a deadline stop"
        );
        assert_eq!(stats.snapshot().deadline_stops(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn u22_zero_interval_is_accepted_and_no_catch_up_burst() {
        let stats = stats();
        let now = Instant::now();
        let context = context_with(
            now + Duration::from_secs(25),
            CancellationToken::new(),
            &stats,
        );
        let handle = open(
            context,
            ProbeSpec::new(8, 1, 0, 8),
            transcript(),
            Arc::clone(&stats),
        );
        let producer = tokio::spawn(handle.producer);
        let (events, error) = collect(handle.stream).await;
        producer.await.expect("producer task");
        assert_eq!(error, None);
        assert_eq!(events.len(), 10, "start, 8 samples, end");
        assert_eq!(stats.snapshot().samples_enqueued(), 8);
    }

    #[test]
    fn producer_outcome_helpers_are_sound() {
        let shared = Mutex::new(ProducerOutcome::Running);
        assert_eq!(read_outcome(&shared), ProducerOutcome::Running);
        assert!(write_outcome(&shared, ProducerOutcome::Completed));
        assert_eq!(read_outcome(&shared), ProducerOutcome::Completed);
        assert!(RpcLimits::default().validate().is_ok());
    }
}
