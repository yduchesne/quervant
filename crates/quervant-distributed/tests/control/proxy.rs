//! Owned loopback TCP relay for the D03 client-path partition case (R03).
//!
//! The relay forwards opaque TLS bytes to one actual member client port. It
//! never terminates TLS, parses plaintext or weakens authentication. All
//! commands use one absolute deadline and every owned task is joined.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

const UPSTREAM_BUDGET: Duration = Duration::from_secs(3);
const COMMAND_BUDGET: Duration = Duration::from_secs(8);
const MAX_RELAYS: usize = 8;

enum Command {
    Partition { ack: oneshot::Sender<()> },
    Restore { ack: oneshot::Sender<()> },
    Stop { ack: oneshot::Sender<()> },
}

pub struct Proxy {
    port: u16,
    commands: mpsc::Sender<Command>,
    task: Option<JoinHandle<()>>,
}

impl Proxy {
    pub async fn start(upstream_port: u16) -> io::Result<Self> {
        Self::start_inner(upstream_port, MAX_RELAYS, false).await
    }

    #[allow(dead_code)]
    pub async fn start_with_limit(upstream_port: u16, max_relays: usize) -> io::Result<Self> {
        Self::start_inner(upstream_port, max_relays, true).await
    }

    async fn start_inner(
        upstream_port: u16,
        max_relays: usize,
        close_on_half_close: bool,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        assert!(port != 0);
        assert!(max_relays > 0);
        let upstream = SocketAddr::from(([127, 0, 0, 1], upstream_port));
        let (commands, receiver) = mpsc::channel(1);
        let task = tokio::spawn(run(
            listener,
            upstream,
            receiver,
            max_relays,
            close_on_half_close,
        ));
        Ok(Self {
            port,
            commands,
            task: Some(task),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    async fn send_until(
        &self,
        deadline: tokio::time::Instant,
        make: impl FnOnce(oneshot::Sender<()>) -> Command,
    ) -> io::Result<()> {
        let (ack, wait) = oneshot::channel();
        match tokio::time::timeout_at(deadline, self.commands.send(make(ack))).await {
            Ok(Ok(())) => {}
            _ => return Err(io::Error::other("proxy command send failed")),
        }
        match tokio::time::timeout_at(deadline, wait).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(io::Error::other("proxy ack failed")),
        }
    }

    async fn send(&self, make: impl FnOnce(oneshot::Sender<()>) -> Command) -> io::Result<()> {
        let deadline = tokio::time::Instant::now() + COMMAND_BUDGET;
        self.send_until(deadline, make).await
    }

    pub async fn partition(&self) -> io::Result<()> {
        self.send(|ack| Command::Partition { ack }).await
    }

    pub async fn restore(&self) -> io::Result<()> {
        self.send(|ack| Command::Restore { ack }).await
    }

    pub async fn stop(mut self) -> io::Result<()> {
        let deadline = tokio::time::Instant::now() + COMMAND_BUDGET;
        let sent = self.send_until(deadline, |ack| Command::Stop { ack }).await;
        let joined = match self.task.as_mut() {
            Some(task) => tokio::time::timeout_at(deadline, task).await,
            None => return sent,
        };
        match joined {
            Ok(Ok(())) => {
                let _completed = self.task.take();
            }
            _ => {
                if let Some(task) = self.task.as_mut() {
                    task.abort();
                }
                if sent.is_ok() {
                    return Err(io::Error::other("proxy stop join failed"));
                }
            }
        }
        sent
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn run(
    listener: TcpListener,
    upstream: SocketAddr,
    mut commands: mpsc::Receiver<Command>,
    max_relays: usize,
    close_on_half_close: bool,
) {
    let mut enabled = true;
    let mut generation = CancellationToken::new();
    let mut relays: JoinSet<io::Result<()>> = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => {
                if !handle(command, &mut enabled, &mut generation, &mut relays).await {
                    break;
                }
            }
            joined = relays.join_next(), if !relays.is_empty() => {
                if let Some(Err(error)) = joined {
                    eprintln!("D03 proxy relay join failed: {error}");
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((inbound, _)) => {
                        if !enabled {
                            drop(inbound);
                        } else if relays.len() < max_relays {
                            let token = generation.clone();
                            relays.spawn(relay(inbound, upstream, token, close_on_half_close));
                        } else {
                            drop(inbound);
                        }
                    }
                    Err(error) => {
                        eprintln!("D03 proxy accept failed: {error}");
                        break;
                    }
                }
            }
        }
    }
    generation.cancel();
    relays.abort_all();
    while relays.join_next().await.is_some() {}
}

async fn handle(
    command: Option<Command>,
    enabled: &mut bool,
    generation: &mut CancellationToken,
    relays: &mut JoinSet<io::Result<()>>,
) -> bool {
    let deadline = tokio::time::Instant::now() + COMMAND_BUDGET;
    match command {
        None => false,
        Some(Command::Partition { ack }) => {
            *enabled = false;
            generation.cancel();
            if join_all(relays, deadline).await.is_err() {
                return false;
            }
            *generation = CancellationToken::new();
            let _ = ack.send(());
            true
        }
        Some(Command::Restore { ack }) => {
            if *enabled || !relays.is_empty() {
                return false;
            }
            *enabled = true;
            *generation = CancellationToken::new();
            let _ = ack.send(());
            true
        }
        Some(Command::Stop { ack }) => {
            *enabled = false;
            generation.cancel();
            if join_all(relays, deadline).await.is_err() {
                return false;
            }
            let _ = ack.send(());
            false
        }
    }
}

async fn join_all(
    relays: &mut JoinSet<io::Result<()>>,
    deadline: tokio::time::Instant,
) -> io::Result<()> {
    while !relays.is_empty() {
        match tokio::time::timeout_at(deadline, relays.join_next()).await {
            Ok(Some(Ok(Ok(())))) => {}
            Ok(Some(Ok(Err(error)))) => return Err(error),
            Ok(Some(Err(error))) => {
                relays.abort_all();
                return Err(io::Error::other(error));
            }
            Ok(None) => return Ok(()),
            Err(_) => {
                relays.abort_all();
                while relays.join_next().await.is_some() {}
                return Err(io::Error::other("proxy relay join timeout"));
            }
        }
    }
    Ok(())
}

async fn relay(
    mut inbound: TcpStream,
    upstream: SocketAddr,
    token: CancellationToken,
    close_on_half_close: bool,
) -> io::Result<()> {
    let connect = tokio::select! {
        biased;
        _ = token.cancelled() => return Ok(()),
        result = tokio::time::timeout(UPSTREAM_BUDGET, TcpStream::connect(upstream)) => result,
    };
    let Ok(Ok(mut outbound)) = connect else {
        return Ok(());
    };
    if close_on_half_close {
        let (mut inbound_read, mut inbound_write) = inbound.into_split();
        let (mut outbound_read, mut outbound_write) = outbound.into_split();
        let client_to_server = async {
            let _ = tokio::io::copy(&mut inbound_read, &mut outbound_write).await;
        };
        let server_to_client = async {
            let _ = tokio::io::copy(&mut outbound_read, &mut inbound_write).await;
        };
        tokio::select! {
            biased;
            _ = token.cancelled() => {}
            _ = client_to_server => {}
            _ = server_to_client => {}
        }
        return Ok(());
    }
    tokio::select! {
        biased;
        _ = token.cancelled() => {}
        result = tokio::io::copy_bidirectional(&mut inbound, &mut outbound) => {
            result?;
        }
    }
    drop(inbound);
    drop(outbound);
    Ok(())
}
