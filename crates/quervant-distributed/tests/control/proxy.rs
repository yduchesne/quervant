//! Owned loopback TCP relay for the D03 client-path partition case (R03).
//!
//! The relay forwards opaque TLS bytes to one actual member client port. It
//! never terminates TLS, parses plaintext or weakens authentication.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

const UPSTREAM_BUDGET: Duration = Duration::from_secs(3);
const ACK_BUDGET: Duration = Duration::from_secs(8);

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
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        assert!(port != 0);
        let upstream = SocketAddr::from(([127, 0, 0, 1], upstream_port));
        let (commands, receiver) = mpsc::channel(1);
        let task = tokio::spawn(run(listener, upstream, receiver));
        Ok(Self {
            port,
            commands,
            task: Some(task),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    async fn send(&self, make: impl FnOnce(oneshot::Sender<()>) -> Command) -> io::Result<()> {
        let (ack, wait) = oneshot::channel();
        self.commands
            .send(make(ack))
            .await
            .map_err(|_| io::Error::other("proxy command channel closed"))?;
        tokio::time::timeout(ACK_BUDGET, wait)
            .await
            .map_err(|_| io::Error::other("proxy ack timeout"))?
            .map_err(|_| io::Error::other("proxy ack dropped"))
    }

    pub async fn partition(&self) -> io::Result<()> {
        self.send(|ack| Command::Partition { ack }).await
    }

    pub async fn restore(&self) -> io::Result<()> {
        self.send(|ack| Command::Restore { ack }).await
    }

    pub async fn stop(mut self) -> io::Result<()> {
        self.send(|ack| Command::Stop { ack }).await?;
        if let Some(task) = self.task.take() {
            tokio::time::timeout(ACK_BUDGET, task)
                .await
                .map_err(|_| io::Error::other("proxy join timeout"))?
                .map_err(|_| io::Error::other("proxy join error"))?;
        }
        Ok(())
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn run(listener: TcpListener, upstream: SocketAddr, mut commands: mpsc::Receiver<Command>) {
    let mut enabled = true;
    let mut generation = CancellationToken::new();
    let mut relays: JoinSet<()> = JoinSet::new();
    loop {
        if !relays.is_empty() {
            tokio::select! {
                biased;
                command = commands.recv() => {
                    if !handle(command, &mut enabled, &mut generation, &mut relays, true).await {
                        break;
                    }
                }
                _ = relays.join_next() => {}
            }
            continue;
        }
        tokio::select! {
            biased;
            command = commands.recv() => {
                if !handle(command, &mut enabled, &mut generation, &mut relays, false).await {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((inbound, _)) = accepted else { continue };
                if !enabled {
                    drop(inbound);
                    continue;
                }
                if relays.len() >= 8 {
                    drop(inbound);
                    continue;
                }
                let token = generation.clone();
                relays.spawn(relay(inbound, upstream, token));
            }
        }
    }
    generation.cancel();
    while relays.join_next().await.is_some() {}
    let _ = listener;
}

async fn handle(
    command: Option<Command>,
    enabled: &mut bool,
    generation: &mut CancellationToken,
    relays: &mut JoinSet<()>,
    awaiting: bool,
) -> bool {
    match command {
        None => false,
        Some(Command::Partition { ack }) => {
            *enabled = false;
            generation.cancel();
            if awaiting {
                while relays.join_next().await.is_some() {}
            }
            *generation = CancellationToken::new();
            let _ = ack.send(());
            true
        }
        Some(Command::Restore { ack }) => {
            *enabled = true;
            *generation = CancellationToken::new();
            let _ = ack.send(());
            true
        }
        Some(Command::Stop { ack }) => {
            *enabled = false;
            generation.cancel();
            while relays.join_next().await.is_some() {}
            let _ = ack.send(());
            false
        }
    }
}

async fn relay(mut inbound: TcpStream, upstream: SocketAddr, token: CancellationToken) {
    let connect = tokio::time::timeout(UPSTREAM_BUDGET, TcpStream::connect(upstream)).await;
    let Ok(Ok(mut outbound)) = connect else {
        return;
    };
    let copied = tokio::select! {
        biased;
        _ = token.cancelled() => None,
        result = tokio::io::copy_bidirectional(&mut inbound, &mut outbound) => Some(result),
    };
    if copied.is_some() {
        let _ = inbound.shutdown().await;
        let _ = outbound.shutdown().await;
    }
}
