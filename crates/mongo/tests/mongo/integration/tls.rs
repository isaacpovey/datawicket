use datawicket_core::{
    connection::{Connection, Tls},
    engine::EngineError,
};

use super::{
    on_each_version,
    server::{Access, Server, connect, impatient},
};
use crate::support::{direct, request, target, verified};

on_each_version!(a_certificate_is_checked_when_asked);

async fn a_certificate_is_checked_when_asked(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let named = server.named_address().await;
    let unnamed = server.address().await;
    let wrong = |name: &str| {
        Some(EngineError::Certificate {
            host: name.to_owned(),
        })
    };
    for (address, tls, expected) in [
        (&named, server.trusted(), None),
        (&unnamed, server.trusted(), wrong("127.0.0.1")),
        (&named, verified(), wrong("localhost")),
        (&unnamed, Tls::Unverified, None),
    ] {
        let connection = impatient(Connection {
            tls,
            ..direct(target(vec![address.clone()]))
        });
        let error = connect(request(connection.clone())).await.err();
        assert_eq!(error, expected, "{:?}", connection.tls);
    }
}
