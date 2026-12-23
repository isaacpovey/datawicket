use std::sync::Arc;

use datawicket_core::engine::{ConnectRequest, EngineError};

use super::{
    on_each_version,
    server::{Access, Server, USER, connect, signed_in, with_password},
};
use crate::support::{Password, direct, request, target};

on_each_version!(without_a_password, with_a_password);

async fn without_a_password(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let connection = direct(target(vec![server.address().await]));
    let session = connect(request(connection)).await.unwrap();
    let info = session.server().await.unwrap();
    assert_eq!(info.version.split('.').next(), Some(version));
    assert_eq!(info.signed_in_as, None);
}

async fn with_a_password(version: &str) {
    let server = Server::start(version, Access::Password).await;
    let connection = signed_in(server.address().await);
    let session = connect(with_password(connection.clone())).await.unwrap();
    let info = session.server().await.unwrap();
    assert_eq!(info.version.split('.').next(), Some(version));
    assert_eq!(info.signed_in_as.as_deref(), Some(USER));

    let refused = connect(ConnectRequest {
        credentials: Arc::new(Password(Some("wrong"))),
        ..request(connection)
    });
    assert_eq!(refused.await.err(), Some(EngineError::SignInRefused));
}
