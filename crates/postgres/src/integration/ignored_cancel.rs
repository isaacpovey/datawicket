//! RDS Proxy ignores requests to cancel.

use std::time::Duration;

use datawicket_core::{
    connection::HostPort,
    engine::{ConnectRequest, EngineError, Limits, RunRequest, Stop},
    value::Value,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{
    console::{Console, Outcome, plain},
    on_each_version,
    server::Server,
};

on_each_version!(says_what_asked_for_the_stop, a_lost_connection_is_only_that);

const A_MOMENT: Duration = Duration::from_millis(300);
const SLEEP: &str = "select pg_sleep(60)";
/// The place of the protocol version in a first message that asks to cancel.
const CANCEL_REQUEST: u32 = 80_877_102;

struct Proxy {
    port: u16,
    connections: CancellationToken,
    _end: DropGuard,
}

impl Proxy {
    async fn before(server: &Server) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = CancellationToken::new();
        let (alive, address) = (connections.clone(), server.address());
        tokio::spawn(connections.clone().run_until_cancelled_owned(async move {
            loop {
                let (client, _) = listener.accept().await.unwrap();
                let server = TcpStream::connect(address).await.unwrap();
                tokio::spawn(
                    alive
                        .clone()
                        .run_until_cancelled_owned(pass_on(client, server)),
                );
            }
        }));
        Self {
            port,
            _end: connections.clone().drop_guard(),
            connections,
        }
    }

    async fn console(&self, server: &Server) -> Console {
        let mut request: ConnectRequest = plain(server);
        request.connection.target.hosts = vec![HostPort {
            host: "127.0.0.1".to_owned(),
            port: self.port,
        }];
        Console::connect(request).await.unwrap()
    }
}

async fn pass_on(mut client: TcpStream, mut server: TcpStream) {
    let length = client.read_u32().await.unwrap();
    let kind = client.read_u32().await.unwrap();
    if kind == CANCEL_REQUEST {
        return;
    }
    server.write_u32(length).await.unwrap();
    server.write_u32(kind).await.unwrap();
    // Fails when one of them hangs up.
    copy_bidirectional(&mut client, &mut server).await.ok();
}

async fn says_what_asked_for_the_stop(server: Server) {
    let proxy = Proxy::before(&server).await;
    let console = proxy.console(&server).await;
    let cancelled = console.request(SLEEP);
    let cancel = cancelled.cancel.clone();
    let limited = |read_only| {
        let tab = console.other_tab();
        let request = tab.request(SLEEP);
        let limits = Limits {
            time: A_MOMENT,
            ..request.limits
        };
        let request = RunRequest {
            limits,
            read_only,
            ..request
        };
        async move { tab.run_request(request).await.result }
    };
    let cancel_soon = async {
        tokio::time::sleep(A_MOMENT).await;
        cancel.cancel();
    };
    let (outcome, writable, read_only, ()) = tokio::join!(
        console.run_request(cancelled),
        limited(false),
        limited(true),
        cancel_soon
    );
    let too_long = Err(EngineError::StopUnconfirmed(Stop::TimedOut(A_MOMENT)));
    assert_eq!(
        outcome.result,
        Err(EngineError::StopUnconfirmed(Stop::Cancelled))
    );
    assert_eq!(writable, too_long);
    assert_eq!(read_only, too_long);
    assert_eq!(console.value("select 1").await, Value::Int32(1));
}

async fn a_lost_connection_is_only_that(server: Server) {
    let proxy = Proxy::before(&server).await;
    let console = proxy.console(&server).await;
    let start = async |tab: Console| {
        let request = tab.request(SLEEP);
        let cancel = request.cancel.clone();
        (tab.session.run(request).await.unwrap(), cancel)
    };
    let (running, _) = start(console.clone()).await;
    let (stopping, cancel) = start(console.other_tab()).await;
    tokio::time::sleep(A_MOMENT).await;
    cancel.cancel();
    tokio::time::sleep(A_MOMENT).await;
    proxy.connections.cancel();
    for handle in [running, stopping] {
        assert_eq!(Outcome::of(handle).await.result, Err(EngineError::Lost));
    }
}
