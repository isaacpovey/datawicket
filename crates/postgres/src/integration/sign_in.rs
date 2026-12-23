use std::sync::{Arc, atomic::Ordering};

use datawicket_core::engine::{ConnectRequest, EngineError};

use super::{
    console::{Console, FixedPassword, plain},
    on_each_version,
    server::{PASSWORD, Server, USER},
};

on_each_version!(
    every_connection_asks_for_the_password,
    a_closed_session_stays_closed,
    failures
);

async fn every_connection_asks_for_the_password(server: Server) {
    let credentials = FixedPassword::new(PASSWORD);
    let request = ConnectRequest {
        credentials: Arc::<FixedPassword>::clone(&credentials),
        ..plain(&server)
    };
    let console = Console::connect(request).await.unwrap();
    assert_eq!(credentials.asked.load(Ordering::SeqCst), 1);
    console.setup("select 1").await;
    console.setup("select 1").await;
    assert_eq!(credentials.asked.load(Ordering::SeqCst), 2);
    console.other_tab().setup("select 1").await;
    assert_eq!(credentials.asked.load(Ordering::SeqCst), 3);

    let info = console.session.server().await.unwrap();
    assert_eq!(info.signed_in_as.as_deref(), Some(USER));
    console.session.close().await;
    assert_eq!(console.session.server().await, Err(EngineError::Lost));
}

async fn a_closed_session_stays_closed(server: Server) {
    let credentials = FixedPassword::new(PASSWORD);
    let request = ConnectRequest {
        credentials: Arc::<FixedPassword>::clone(&credentials),
        ..plain(&server)
    };
    let console = Console::connect(request).await.unwrap();
    console.session.close().await;
    let refused = console.session.run(console.request("select 1")).await;
    assert_eq!(refused.err(), Some(EngineError::Lost));
    assert_eq!(credentials.asked.load(Ordering::SeqCst), 1);
}

async fn failures(server: Server) {
    let wrong_password = ConnectRequest {
        credentials: FixedPassword::new("wrong"),
        ..plain(&server)
    };
    let refused = Console::connect(wrong_password).await.err();
    assert_eq!(refused, Some(EngineError::SignInRefused));

    let nobody_there = ConnectRequest {
        dial: Some(([127, 0, 0, 1], 1).into()),
        ..plain(&server)
    };
    let unreachable = Console::connect(nobody_there).await.err();
    assert!(matches!(unreachable, Some(EngineError::Unreachable { .. })));
}
