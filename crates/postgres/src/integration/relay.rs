use std::{convert::Infallible, future::pending, net::SocketAddr, time::Duration};

use datawicket_core::{connection::HostPort, engine::ConnectRequest};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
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
}

/// Stands before a server and, like RDS Proxy, ignores requests to cancel, unless its [`Silent`]
/// says otherwise.
pub struct Relay {
    port: u16,
    line: Line,
    _end: DropGuard,
}

#[derive(Clone)]
struct Line {
    silent: Silent,
    cancel_requests: watch::Sender<usize>,
    cuts: watch::Sender<()>,
}

impl Relay {
    pub async fn before((server, silent): (&Server, Silent)) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let line = Line {
            silent,
            cancel_requests: watch::Sender::new(0),
            cuts: watch::Sender::new(()),
        };
        let end = CancellationToken::new();
        let accepting = line.clone().accept((listener, server.address()));
        tokio::spawn(end.clone().run_until_cancelled_owned(accepting));
        Self {
            port,
            line,
            _end: end.drop_guard(),
        }
    }

    pub async fn console(&self, server: &Server) -> Console {
        let mut request: ConnectRequest = plain(server);
        request.connection.target.hosts = vec![HostPort {
            host: "127.0.0.1".to_owned(),
            port: self.port,
        }];
        Console::connect(request).await.unwrap()
    }

    pub async fn was_asked_to_cancel(&self, times: usize) {
        let mut requests = self.line.cancel_requests.subscribe();
        let asked = requests.wait_for(|requests| *requests == times);
        timeout(Duration::from_secs(30), asked)
            .await
            .unwrap()
            .unwrap();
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
            if !matches!(self.silent, Silent::AtRollback) {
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
        tokio::select! {
            () = asks => {}
            () = answers => {}
        }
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
