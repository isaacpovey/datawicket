use std::{future::Future, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

use super::server::{Client, ECHO_PORT, ENDLESS_PORT, Server, assert_echoes};
use crate::{Tunnel, ssh::MAX_CONNECTIONS};

const SOON: Duration = Duration::from_secs(10);

async fn open_to(server: &Server, port: u16) -> Tunnel {
    Client::new(&server.known_as(&server.first_host_key))
        .open_to(server.route(Some(&server.user_key)), port)
        .await
        .unwrap()
}

async fn eventually<F: Future<Output = bool>>(condition: impl Fn() -> F) {
    let holds = async {
        while !condition().await {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(SOON, holds).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_tunnel_closes_everything() {
    let server = Server::start().await;
    let tunnel = open_to(&server, ECHO_PORT).await;
    let address = tunnel.local_address();
    let mut connection = TcpStream::connect(address).await.unwrap();
    connection.write_all(b"x").await.unwrap();
    timeout(SOON, connection.read_u8()).await.unwrap().unwrap();
    assert!(server.has_sessions(1).await);

    drop(tunnel);

    let closed = timeout(SOON, connection.read_u8()).await.unwrap();
    assert!(closed.is_err());
    eventually(|| async { TcpStream::connect(address).await.is_err() }).await;
    eventually(|| server.has_sessions(0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_a_dropped_link() {
    let server = Server::start().await;
    let tunnel = open_to(&server, ECHO_PORT).await;
    let while_up = timeout(Duration::from_millis(500), tunnel.closed()).await;
    assert!(while_up.is_err());

    assert!(server.run("pkill -f '^sshd-session'").await);

    timeout(SOON, tunnel.closed()).await.unwrap();
    let address = tunnel.local_address();
    eventually(|| async { TcpStream::connect(address).await.is_err() }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_nobody_reads_does_not_hold_up_the_others() {
    let server = Server::start().await;
    let tunnel = open_to(&server, ENDLESS_PORT).await;
    let _unread = TcpStream::connect(tunnel.local_address()).await.unwrap();
    sleep(Duration::from_secs(1)).await;

    let mut other = TcpStream::connect(tunnel.local_address()).await.unwrap();
    let mut received = vec![0; 8 * 1024 * 1024];
    timeout(SOON, other.read_exact(&mut received))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_target_leaves_the_tunnel_open() {
    let server = Server::start().await;
    let tunnel = open_to(&server, 1).await;

    for _ in 0..2 {
        let mut stream = TcpStream::connect(tunnel.local_address()).await.unwrap();
        let closed = timeout(SOON, stream.read_u8()).await.unwrap();
        assert!(closed.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn forwards_many_connections_at_once() {
    let server = Server::start().await;
    let tunnel = open_to(&server, ECHO_PORT).await;

    tokio::join!(
        assert_echoes(&tunnel),
        assert_echoes(&tunnel),
        assert_echoes(&tunnel)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_over_the_limit_waits_for_a_free_place() {
    let server = Server::start().await;
    let tunnel = open_to(&server, ECHO_PORT).await;
    let mut open = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut stream = TcpStream::connect(tunnel.local_address()).await.unwrap();
        stream.write_all(b"x").await.unwrap();
        timeout(SOON, stream.read_u8()).await.unwrap().unwrap();
        open.push(stream);
    }

    let mut waiting = TcpStream::connect(tunnel.local_address()).await.unwrap();
    waiting.write_all(b"x").await.unwrap();
    let while_full = timeout(Duration::from_millis(500), waiting.read_u8()).await;
    assert!(while_full.is_err());

    open.pop();
    timeout(SOON, waiting.read_u8()).await.unwrap().unwrap();
}
