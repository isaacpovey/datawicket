//! A cancel is a connection of its own. The server can act on it after the client has sent it, and
//! hangs up once it has.

use std::time::Duration;

use datawicket_core::engine::{ConnectRequest, EngineError, RunHandle, Stop};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::{
    console::{Console, Outcome},
    on_each_version,
    relay::{Relay, Silent},
    server::{LOCAL_NAME, Server},
};

on_each_version!(
    the_next_statement_waits_for_the_cancel,
    the_next_statement_waits_for_the_cancel_over_tls,
    a_cancel_that_never_ends,
    a_cancel_that_comes_too_late,
    a_cancel_that_cannot_be_sent,
);

/// Far less than the client waits for a hang up.
const HELD_BACK: Duration = Duration::from_millis(500);
const SLEEP: &str = "select pg_sleep(60)";
const NAP: &str = "select pg_sleep(3)";
const CONNECTION: &str = "select pg_backend_pid()";

async fn asleep(
    (server, console): (&Server, &Console),
    source: &str,
) -> (RunHandle, CancellationToken) {
    let started = console.start(source).await;
    let watcher = Console::open(server).await;
    watcher.sees(("wait_event = 'PgSleep'", 1)).await;
    started
}

async fn check((server, relay): (&Server, &Relay), request: ConnectRequest) {
    let console = Console::connect(request).await.unwrap();
    let before = console.value(CONNECTION).await;
    let (sleeping, cancel) = asleep((server, &console), SLEEP).await;
    let (next, _) = console.start(CONNECTION).await;
    cancel.cancel();
    relay.holds_a_hang_up().await;
    let mut next = Box::pin(Outcome::of(next));
    assert!(timeout(HELD_BACK, &mut next).await.is_err());

    relay.pass_on_hang_ups();
    let sleeping = Outcome::of(sleeping).await;
    assert_eq!(sleeping.result, Err(EngineError::Cancelled));
    assert_eq!(next.await.rows, [[before]]);
}

async fn the_next_statement_waits_for_the_cancel(server: Server) {
    let relay = Relay::before((&server, Silent::AtHangUp)).await;
    check((&server, &relay), relay.request(&server)).await;
}

/// The name can have an address that the relay does not listen on, and the cancel must not go there.
async fn the_next_statement_waits_for_the_cancel_over_tls(server: Server) {
    let relay = Relay::before((&server, Silent::AtHangUp)).await;
    let mut request = relay.request(&server);
    LOCAL_NAME.clone_into(&mut request.connection.target.hosts[0].host);
    request.connection.tls = server.trusted();
    check((&server, &relay), request).await;
}

async fn a_cancel_that_never_ends(server: Server) {
    let relay = Relay::before((&server, Silent::AtHangUp)).await;
    let console = relay.console(&server).await;
    let before = console.value(CONNECTION).await;
    let (sleeping, cancel) = asleep((&server, &console), SLEEP).await;
    cancel.cancel();
    relay.holds_a_hang_up().await;
    let sleeping = timeout(Duration::from_secs(30), Outcome::of(sleeping)).await;
    assert_eq!(sleeping.unwrap().result, Err(EngineError::Cancelled));
    assert_eq!(console.value(CONNECTION).await, before);
}

async fn a_cancel_that_comes_too_late(server: Server) {
    let relay = Relay::before((&server, Silent::Never)).await;
    let console = relay.console(&server).await;
    let before = console.value(CONNECTION).await;
    let (napping, cancel) = asleep((&server, &console), NAP).await;
    cancel.cancel();
    let napping = Outcome::of(napping).await;
    assert_eq!(napping.result, Err(EngineError::Cancelled));
    assert_eq!(console.value(CONNECTION).await, before);
}

async fn a_cancel_that_cannot_be_sent(server: Server) {
    let relay = Relay::before((&server, Silent::Never)).await;
    let console = relay.console(&server).await;
    console.setup("select 1").await;
    let (sleeping, cancel) = asleep((&server, &console), SLEEP).await;
    relay.stop_listening().await;
    cancel.cancel();
    let sleeping = Outcome::of(sleeping).await;
    let unconfirmed = EngineError::StopUnconfirmed(Stop::Cancelled);
    assert_eq!(sleeping.result, Err(unconfirmed));
    let next = console.run("select 1").await;
    assert!(matches!(next.result, Err(EngineError::Unreachable { .. })));
}
