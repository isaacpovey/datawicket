use std::{net::SocketAddr, time::Duration};

use datawicket_core::{
    connection::Tls,
    engine::{ConnectRequest, EngineError},
    value::Value,
};

use super::{
    console::{Console, Outcome, plain},
    on_each_version,
    server::{LOCAL_NAME, Server, TUNNELLED_NAME},
};

on_each_version!(direct, through_a_tunnel, cancel_through_a_tunnel);

struct Attempt {
    host: &'static str,
    dial: Option<SocketAddr>,
    tls: Tls,
}

async fn connect(server: &Server, attempt: Attempt) -> Result<Console, EngineError> {
    let mut request = plain(server);
    attempt
        .host
        .clone_into(&mut request.connection.target.hosts[0].host);
    request.connection.tls = attempt.tls;
    Console::connect(ConnectRequest {
        dial: attempt.dial,
        ..request
    })
    .await
}

/// Tries the right name, a wrong name, and a server whose authority is not trusted.
async fn check(server: &Server, names: [&'static str; 2], dial: Option<SocketAddr>) {
    let [right, wrong] = names;
    let unknown_authority = Tls::Verified {
        root_certificate: None,
    };

    let console = connect(
        server,
        Attempt {
            host: right,
            dial,
            tls: server.trusted(),
        },
    )
    .await
    .unwrap();
    let encrypted = "select ssl from pg_stat_ssl where pid = pg_backend_pid()";
    assert_eq!(console.value(encrypted).await, Value::Bool(true));

    for (host, tls) in [(wrong, server.trusted()), (right, unknown_authority)] {
        let refused = connect(server, Attempt { host, dial, tls }).await.err();
        let host = host.to_owned();
        assert_eq!(refused, Some(EngineError::Certificate { host }));
    }

    let unverified = Attempt {
        host: wrong,
        dial,
        tls: Tls::Unverified,
    };
    assert!(connect(server, unverified).await.is_ok());
}

async fn direct(server: Server) {
    check(&server, [LOCAL_NAME, "127.0.0.1"], None).await;
}

async fn through_a_tunnel(server: Server) {
    let names = [TUNNELLED_NAME, "other.shop.example"];
    check(&server, names, Some(server.address())).await;
}

/// The cancel request is a second connection, which has to take the same way.
async fn cancel_through_a_tunnel(server: Server) {
    let attempt = Attempt {
        host: TUNNELLED_NAME,
        dial: Some(server.address()),
        tls: server.trusted(),
    };
    let console = connect(&server, attempt).await.unwrap();
    let request = console.request("select pg_sleep(60)");
    let cancel = request.cancel.clone();
    let handle = console.session.run(request).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(1), Outcome::of(handle)).await;
    assert_eq!(outcome.unwrap().result, Err(EngineError::Cancelled));
}
