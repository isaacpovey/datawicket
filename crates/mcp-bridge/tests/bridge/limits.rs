use std::os::unix::net::UnixStream;

use datawicket_link::IdentityError;
use tokio::{io::AsyncReadExt, net::UnixStream as AsyncStream};

use crate::support::{App, BRIDGE};

#[tokio::test]
async fn callers_over_the_limit_are_hung_up_on() {
    let app = App::start();
    let mut waiting = Vec::new();
    // None of these callers says anything.
    let refused = loop {
        let mut caller = AsyncStream::connect(app.path("datawicket.sock"))
            .await
            .unwrap();
        tokio::select! {
            connection = app.accept() => waiting.push((caller, connection)),
            read = caller.read_u8() => break read,
        }
    };
    assert!(refused.is_err());
    assert!(waiting.len() > 1);

    waiting.pop();
    let _bridge = app.run(BRIDGE, []);
    assert!(app.identify_next().await.is_ok());
}

#[tokio::test]
async fn callers_that_leave_at_once_do_not_stop_the_app() {
    let app = App::start();
    for _ in 0..100 {
        drop(UnixStream::connect(app.path("datawicket.sock")).unwrap());
    }
    let _bridge = app.run(BRIDGE, []);
    while app.identify_next().await.is_err() {}
}

/// Every bridge here is started by this process, so they are one agent.
#[tokio::test]
async fn one_agent_cannot_take_the_places_of_the_others() {
    let app = App::start();
    let mut connected = Vec::new();
    for _ in 0..16 {
        let bridge = app.run(BRIDGE, []);
        connected.push((bridge, app.identify_next().await.unwrap()));
    }
    let _refused = app.run(BRIDGE, []);
    let refused = app.identify_next().await;
    assert!(matches!(refused, Err(IdentityError::TooManyConnections)));

    // The place is free as soon as the app lets go of an agent that has left.
    let (bridge, mut left) = connected.pop().unwrap();
    drop(bridge);
    assert!(left.stream.read_u8().await.is_err());
    drop(left);
    let _bridge = app.run(BRIDGE, []);
    assert!(app.identify_next().await.is_ok());
}
