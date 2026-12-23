use std::{sync::atomic::Ordering, time::Duration};

use datawicket_core::{
    connection::TabId,
    engine::{EngineError, RunRequest},
};
use tokio::time::sleep;

use super::world::{World, direct, finish, outcome, request, run, through_ssh};
use crate::connections::{ConnectionState, ConsoleGate, SessionKey};

const MINUTE: Duration = Duration::from_secs(60);
const SECOND: Duration = Duration::from_secs(1);

fn is_open(world: &World, key: SessionKey) -> bool {
    let open = matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Open
    );
    assert_eq!(world.server.open_sessions(), usize::from(open));
    open
}

/// Tokio skips the time nobody waits through, so none of this takes minutes.
#[tokio::test(start_paused = true)]
async fn a_session_closes_15_minutes_after_its_last_use() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    world.open(key).await.unwrap();
    sleep(10 * MINUTE).await;
    let session = world.open(key).await.unwrap();
    session.catalog().await.unwrap();
    sleep(15 * MINUTE - SECOND).await;
    assert!(is_open(&world, key));
    sleep(2 * SECOND).await;
    assert!(!is_open(&world, key));
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 0);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_long_statement_keeps_the_session_open() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let running = request("wait");
    let cancel = running.cancel.clone();
    let mut events = run(&session, running).await;
    sleep(40 * MINUTE).await;
    assert!(is_open(&world, key));
    cancel.cancel();
    outcome(&mut events).await.unwrap_err();
    sleep(15 * MINUTE - SECOND).await;
    assert!(is_open(&world, key));
    sleep(2 * SECOND).await;
    assert!(!is_open(&world, key));
}

#[tokio::test(start_paused = true)]
async fn a_tab_that_may_have_a_transaction_keeps_the_session_open_until_it_closes() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let begin = request("begin");
    let tab = begin.tab;
    finish(&session, begin).await.unwrap();
    finish(
        &session,
        RunRequest {
            tab,
            ..request("change")
        },
    )
    .await
    .unwrap();
    sleep(60 * MINUTE).await;
    assert!(is_open(&world, key));
    session.close_tab(tab).await;
    sleep(15 * MINUTE - SECOND).await;
    assert!(is_open(&world, key));
    sleep(2 * SECOND).await;
    assert!(!is_open(&world, key));
}

#[tokio::test(start_paused = true)]
async fn a_statement_that_cannot_open_a_transaction_does_not() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    finish(&session, request("change")).await.unwrap();
    let refused = RunRequest {
        gate: std::sync::Arc::new(ConsoleGate::ReadOnly),
        ..request("begin")
    };
    finish(&session, refused).await.unwrap_err();
    sleep(16 * MINUTE).await;
    assert!(!is_open(&world, key));
}

#[tokio::test(start_paused = true)]
async fn an_unsaved_edit_keeps_the_session_open() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    let first = world.connections.start_edit(key);
    let second = world.connections.start_edit(key);
    sleep(30 * MINUTE).await;
    drop(first);
    sleep(30 * MINUTE).await;
    assert!(is_open(&world, key));
    drop(second);
    sleep(15 * MINUTE - SECOND).await;
    assert!(is_open(&world, key));
    sleep(2 * SECOND).await;
    assert!(!is_open(&world, key));
}

#[tokio::test(start_paused = true)]
async fn a_session_is_checked_once_after_the_mac_wakes() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    let checks = || world.server.sessions()[0].checks.load(Ordering::SeqCst);
    sleep(5 * MINUTE).await;
    world.open(key).await.unwrap();
    assert_eq!(checks(), 0);
    world.clock.sleep(5 * MINUTE);
    world.open(key).await.unwrap();
    assert_eq!(checks(), 1);
    world.open(key).await.unwrap();
    assert_eq!(checks(), 1);
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_did_not_survive_sleep_is_replaced_before_anything_is_sent() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    world.server.dies();
    world.clock.sleep(5 * MINUTE);
    let session = world.open(key).await.unwrap();
    finish(&session, request("change")).await.unwrap();
    assert_eq!(world.server.connects(), 2);
    assert_eq!(world.server.sessions()[0].sent.lock().unwrap().len(), 0);
}

/// MongoDB never says `Lost`.
#[tokio::test]
async fn any_failed_check_after_a_sleep_ends_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    let error = EngineError::Unreachable {
        host: "db.shop.example".to_owned(),
    };
    *world.server.sessions()[0].check_fails_with.lock().unwrap() = Some(error);
    world.clock.sleep(5 * MINUTE);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test(start_paused = true)]
async fn time_asleep_counts_as_idle() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    world.clock.sleep(8 * 60 * MINUTE);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
    assert_eq!(world.server.sessions()[0].checks.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn an_open_transaction_survives_a_long_sleep() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let begin = RunRequest {
        tab: TabId::generate(),
        ..request("begin")
    };
    finish(&session, begin).await.unwrap();
    world.clock.sleep(8 * 60 * MINUTE);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 1);
    assert_eq!(world.server.sessions()[0].checks.load(Ordering::SeqCst), 1);
}
