use std::{convert::Infallible, future::pending, net::SocketAddr, time::Duration};

use datawicket_core::{connection::HostPort, engine::ConnectRequest};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{
    console::{Console, plain},
    server::Server,
};

/// The place of the protocol version in a first message that asks to cancel.
const CANCEL_REQUEST: u32 = 80_877_102;
const ROLLBACK: &[u8] = b"ROLLBACK";
const BUFFER_BYTES: usize = 64 * 1024;

/// When a connection goes silent, although it stays open.
#[derive(Clone, Copy)]
pub enum Silent {
    Never,
    /// Once the server has sent this much.
    AfterBytes(usize),
    /// The server never hears that it should roll back. It does hear requests to cancel.
    AtRollback,
    /// The server hangs up and the client does not hear of it before [`Relay::pass_on_hang_ups`].
    /// Once the client has nothing more to send, this hangs up at once, like AWS's tunnel program.
    AtHangUp,
}

/// Stands before a server and, like RDS Proxy, ignores requests to cancel, unless its [`Silent`]
/// says otherwise.
pub struct Relay {
    port: u16,
    line: Line,
    listening: JoinHandle<Option<Infallible>>,
    end: DropGuard,
}

#[derive(PartialEq)]
enum HangUps {
    NoneYet,
    Held,
    PassedOn,
}

#[derive(Clone)]
struct Line {
    silent: Silent,
    cancel_requests: watch::Sender<usize>,
    hang_ups: watch::Sender<HangUps>,
    cuts: watch::Sender<()>,
}

impl Relay {
    pub async fn before((server, silent): (&Server, Silent)) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let line = Line {
            silent,
            cancel_requests: watch::Sender::new(0),
            hang_ups: watch::Sender::new(HangUps::NoneYet),
            cuts: watch::Sender::new(()),
        };
        let end = CancellationToken::new();
        let accepting = line.clone().accept((listener, server.address()));
        let listening = tokio::spawn(end.clone().run_until_cancelled_owned(accepting));
        Self {
            port,
            line,
            listening,
            end: end.drop_guard(),
        }
    }

    pub async fn console(&self, server: &Server) -> Console {
        Console::connect(self.request(server)).await.unwrap()
    }

    pub fn request(&self, server: &Server) -> ConnectRequest {
        let mut request = plain(server);
        request.connection.target.hosts = vec![HostPort {
            host: "127.0.0.1".to_owned(),
            port: self.port,
        }];
        request
    }

    pub async fn was_asked_to_cancel(&self, times: usize) {
        let mut requests = self.line.cancel_requests.subscribe();
        let asked = requests.wait_for(|requests| *requests == times);
        timeout(Duration::from_secs(30), asked)
            .await
            .unwrap()
            .unwrap();
    }

    pub async fn holds_a_hang_up(&self) {
        let mut hang_ups = self.line.hang_ups.subscribe();
        let held = hang_ups.wait_for(|hang_ups| *hang_ups == HangUps::Held);
        timeout(Duration::from_secs(30), held)
            .await
            .unwrap()
            .unwrap();
    }

    pub fn pass_on_hang_ups(&self) {
        self.line.hang_ups.send_replace(HangUps::PassedOn);
    }

    /// Refuses new connections. Those that got through stay.
    pub async fn stop_listening(self) {
        drop(self.end);
        self.listening.await.unwrap();
    }

    /// Hangs up on everyone. New connections still get through.
    pub fn cut(&self) {
        self.line.cuts.send_replace(());
    }
}

impl Line {
    async fn accept(self, (listener, server): (TcpListener, SocketAddr)) -> Infallible {
        loop {
            let (client, _) = listener.accept().await.unwrap();
            let line = self.clone();
            let mut cuts = self.cuts.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    _ = cuts.changed() => {}
                    () = line.carry((client, server)) => {}
                }
            });
        }
    }

    async fn carry(self, (mut client, server): (TcpStream, SocketAddr)) {
        let length = client.read_u32().await.unwrap();
        let kind = client.read_u32().await.unwrap();
        if kind == CANCEL_REQUEST {
            self.cancel_requests.send_modify(|requests| *requests += 1);
            if !matches!(self.silent, Silent::AtRollback | Silent::AtHangUp) {
                return;
            }
        }
        let mut server = TcpStream::connect(server).await.unwrap();
        server.write_u32(length).await.unwrap();
        server.write_u32(kind).await.unwrap();
        let (from_client, to_client) = client.split();
        let (from_server, to_server) = server.split();
        let mut asked = vec![];
        let asks = forward((from_client, to_server), |bytes| {
            asked.extend_from_slice(bytes);
            let rolls_back = asked
                .windows(ROLLBACK.len())
                .any(|word| word.eq_ignore_ascii_case(ROLLBACK));
            // The word can start in one read and end in the next.
            asked.drain(..asked.len().saturating_sub(ROLLBACK.len() - 1));
            matches!(self.silent, Silent::AtRollback) && rolls_back
        });
        let mut sent = 0;
        let answers = forward((from_server, to_client), |bytes| {
            sent += bytes.len();
            matches!(self.silent, Silent::AfterBytes(most) if sent > most)
        });
        let answers = async {
            answers.await;
            if matches!(self.silent, Silent::AtHangUp) {
                self.hold_hang_up().await;
            }
        };
        tokio::select! {
            () = asks => {}
            () = answers => {}
        }
    }

    async fn hold_hang_up(&self) {
        self.hang_ups.send_replace(HangUps::Held);
        let mut hang_ups = self.hang_ups.subscribe();
        let passed_on = hang_ups.wait_for(|hang_ups| *hang_ups == HangUps::PassedOn);
        passed_on.await.unwrap();
    }
}

/// Until one of the two hangs up.
async fn forward(
    (mut from, mut to): (impl AsyncRead + Unpin, impl AsyncWrite + Unpin),
    mut goes_silent: impl FnMut(&[u8]) -> bool,
) {
    let mut buffer = vec![0; BUFFER_BYTES];
    while let Ok(length @ 1..) = from.read(&mut buffer).await {
        let bytes = &buffer[..length];
        if goes_silent(bytes) {
            pending::<()>().await;
        }
        if to.write_all(bytes).await.is_err() {
            return;
        }
    }
}
