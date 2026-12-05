//! Bounded accepted-connection stream.
//!
//! A connection permit is acquired *before* the listener accept is polled, so an
//! idle TCP peer consumes a counted slot from the moment the kernel hands it
//! over. The permit is held for the whole transport lifetime, including the TLS
//! handshake, and released on every drop path.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::Stream;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::sync::CancellationToken;
use tonic::transport::server::{Connected, TcpConnectInfo};

use crate::service::ServiceStats;

/// A counted accepted connection.
pub(crate) struct BoundedIo {
    tcp: TcpStream,
    _permit: OwnedSemaphorePermit,
    _active: ActiveConnection,
}

impl AsyncRead for BoundedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for BoundedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }
}

impl Connected for BoundedIo {
    // The exact `TcpConnectInfo` identity is required: Tonic's TLS layer wraps it
    // in `TlsConnectInfo<TcpConnectInfo>`, which is what `Request::peer_certs`
    // looks up. A different connect-info type would silently hide peer certs.
    type ConnectInfo = TcpConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        Connected::connect_info(&self.tcp)
    }
}

/// Decrements the live accepted-connection counter on every drop path.
struct ActiveConnection {
    stats: Arc<ServiceStats>,
}

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.stats.connection_released();
    }
}

enum State {
    Running {
        listener: TcpListener,
        permits: Arc<tokio::sync::Semaphore>,
        shutdown: CancellationToken,
        stats: Arc<ServiceStats>,
    },
    Done,
}

/// A `Stream` of accepted, counted connections.
pub(crate) struct BoundedIncoming {
    stream: Pin<Box<dyn Stream<Item = Result<BoundedIo, io::Error>> + Send>>,
}

impl BoundedIncoming {
    pub(crate) fn new(
        listener: TcpListener,
        max_connections: u32,
        shutdown: CancellationToken,
        stats: Arc<ServiceStats>,
    ) -> Self {
        let state = State::Running {
            listener,
            permits: Arc::new(tokio::sync::Semaphore::new(max_connections as usize)),
            shutdown,
            stats,
        };
        Self {
            stream: Box::pin(futures::stream::unfold(state, |state| async move {
                let State::Running {
                    listener,
                    permits,
                    shutdown,
                    stats,
                } = state
                else {
                    return None;
                };

                // A permit is reserved before the accept is polled, so the count
                // bounds handshakes and idle peers, not just completed requests.
                let permit = tokio::select! {
                    biased;
                    () = shutdown.cancelled() => return None,
                    permit = Arc::clone(&permits).acquire_owned() => match permit {
                        Ok(permit) => permit,
                        Err(_) => return None,
                    },
                };

                let accepted = tokio::select! {
                    biased;
                    () = shutdown.cancelled() => return None,
                    accepted = listener.accept() => accepted,
                };

                match accepted {
                    Ok((tcp, _addr)) => {
                        // The Tonic builder's `tcp_nodelay` option is ignored for a
                        // custom incoming, so it is applied here.
                        let _ = tcp.set_nodelay(true);
                        stats.connection_accepted();
                        let io = BoundedIo {
                            tcp,
                            _permit: permit,
                            _active: ActiveConnection {
                                stats: Arc::clone(&stats),
                            },
                        };
                        Some((
                            Ok(io),
                            State::Running {
                                listener,
                                permits,
                                shutdown,
                                stats,
                            },
                        ))
                    }
                    Err(error) => {
                        // Surface the error once and terminate: no busy retry loop.
                        drop(permit);
                        Some((Err(error), State::Done))
                    }
                }
            })),
        }
    }
}

impl Stream for BoundedIncoming {
    type Item = Result<BoundedIo, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.stream.as_mut().poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use std::time::Duration;

    fn stats() -> Arc<ServiceStats> {
        Arc::new(ServiceStats::new())
    }

    #[tokio::test]
    async fn u24_delegates_read_write_and_exposes_tcp_connect_info() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let stats = stats();
        let mut incoming =
            BoundedIncoming::new(listener, 4, CancellationToken::new(), Arc::clone(&stats));

        let accept =
            tokio::spawn(async move { incoming.next().await.expect("item").expect("accepted") });

        let mut client = TcpStream::connect(addr).await.expect("connect");
        let mut io = accept.await.expect("accept task");
        assert_eq!(stats.snapshot().active_connections(), 1);
        assert!(io.connect_info().local_addr.is_some());
        assert!(io.connect_info().remote_addr.is_some());

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        client.write_all(b"ping").await.expect("write");
        let mut buf = [0u8; 4];
        io.read_exact(&mut buf).await.expect("read");
        assert_eq!(&buf, b"ping");
        io.write_all(b"pong").await.expect("write");
        io.flush().await.expect("flush");
        let mut back = [0u8; 4];
        client.read_exact(&mut back).await.expect("read");
        assert_eq!(&back, b"pong");

        drop(io);
        // The counter is decremented on drop, even before the socket fully closes.
        assert_eq!(stats.snapshot().active_connections(), 0);
        assert_eq!(stats.snapshot().peak_accepted_connections(), 1);
    }

    #[tokio::test]
    async fn u24_permit_bounds_pending_accepts_and_shutdown_ends_the_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let stats = stats();
        let shutdown = CancellationToken::new();
        let mut incoming = BoundedIncoming::new(listener, 1, shutdown.clone(), Arc::clone(&stats));

        use tokio::io::AsyncWriteExt;
        let mut client = TcpStream::connect(addr).await.expect("connect");
        client.write_all(b"x").await.expect("write");
        let first = incoming.next().await.expect("item").expect("accepted");
        assert_eq!(stats.snapshot().active_connections(), 1);

        // With the only permit held, a second pending accept must not complete.
        let second_client = TcpStream::connect(addr).await.expect("connect");
        let mut second_client = second_client;
        second_client.write_all(b"y").await.expect("write");
        let pending = tokio::time::timeout(Duration::from_millis(50), incoming.next()).await;
        assert!(
            pending.is_err(),
            "second accept must be gated by the permit"
        );
        assert_eq!(stats.snapshot().active_connections(), 1);

        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(2), incoming.next())
            .await
            .expect("permit released")
            .expect("item")
            .expect("accepted");
        assert_eq!(stats.snapshot().active_connections(), 1);
        drop(second);

        shutdown.cancel();
        let end = tokio::time::timeout(Duration::from_secs(2), incoming.next()).await;
        assert!(matches!(end, Ok(None)), "shutdown terminates the incoming");
        assert_eq!(stats.snapshot().active_connections(), 0);
    }
}
