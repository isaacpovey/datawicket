use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use datawicket_core::{connection::Connection, engine::EngineError};

use super::world::{World, becomes, direct, eventually, person, soon, through_ssh};
use crate::connections::{
    ConnectionError, ConnectionState, SessionKey, Step,
    slots::{Attempt, Claim, Wanted},
};

/// What `open` waits for, without the time it takes to load the connection.
fn join(world: &World, key: SessionKey, connection: &Connection) -> Attempt {
    let manager = &world.connections.manager;
    let wanted = Wanted {
        asked: manager.slots.ask(key),
        settings: crate::connections::opening::Settings {
            writer: connection.clone(),
            reader: None,
        },
    };
    match manager.claim(wanted) {
        Claim::Opening(attempt) => attempt,
        Claim::Open(_) | Claim::Unchecked(_) | Claim::Closed => panic!("it is open"),
    }
}

#[tokio::test]
async fn callers_at_once_share_one_attempt() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    let answer = async {
        world.server.sees_connects(1).await;
        assert!(matches!(
            *world.connections.state(key).borrow(),
            ConnectionState::Opening(Step::SignIn)
        ));
        world.server.answers.send_replace(true);
    };
    let (first, second, ()) = tokio::join!(world.open(key), world.open(key), answer);
    assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()));
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn callers_at_once_share_one_failure() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    *world.server.refusal.lock().unwrap() = Some(EngineError::SignInRefused);
    let first = join(&world, key, &connection);
    let second = join(&world, key, &connection);
    let (first, second) = soon(async { tokio::join!(first, second) }).await;
    for outcome in [first, second] {
        assert!(matches!(
            outcome.map(|_| ()),
            Err(ConnectionError::Engine(EngineError::SignInRefused))
        ));
    }
    assert!(matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Failed(ConnectionError::Engine(EngineError::SignInRefused))
    ));
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn an_open_session_is_used_again() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let first = world.open(key).await.unwrap();
    let second = world.open(key).await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn an_attempt_lives_until_the_last_caller_leaves() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.server.answers.send_replace(false);
    let mut first = join(&world, key, &connection);
    let mut second = join(&world, key, &connection);
    tokio::select! {
        biased;
        _ = &mut first => panic!("nobody answered"),
        _ = &mut second => panic!("nobody answered"),
        () = world.server.sees_connects(1) => {}
    }
    drop(first);
    assert_eq!(world.server.given_up.load(Ordering::SeqCst), 0);
    drop(second);
    assert_eq!(world.server.given_up.load(Ordering::SeqCst), 1);
    assert!(matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Closed
    ));

    world.server.answers.send_replace(true);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test]
async fn whoever_stays_still_gets_the_session() {
    let world = World::new().await;
    let connection = direct();
    let key = world.save(connection.clone()).await;
    world.server.answers.send_replace(false);
    let leaves = join(&world, key, &connection);
    let stays = join(&world, key, &connection);
    tokio::select! {
        _ = leaves => panic!("nobody answered"),
        () = world.server.sees_connects(1) => {}
    }
    world.server.answers.send_replace(true);
    assert!(soon(stays).await.is_ok());
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn closing_counts_while_the_connection_is_still_being_loaded() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let blocker = rusqlite::Connection::open(&world.path).unwrap();
    blocker.execute_batch("begin immediate").unwrap();
    let close = async {
        world.connections.close(key);
        blocker.execute_batch("commit").unwrap();
    };
    let (opened, ()) = tokio::join!(biased; world.open(key), close);
    assert!(matches!(opened, Err(ConnectionError::ClosedWhileOpening)));
    assert_eq!(world.server.connects(), 0);
    world.open(key).await.unwrap();
}

/// The news that a connection could not be loaded may come after it was closed and opened again.
#[tokio::test]
async fn a_failed_load_leaves_a_newer_session_alone() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let slots = &world.connections.manager.slots;
    let before = slots.ask(key);
    world.connections.close(key);
    world.open(key).await.unwrap();
    slots.end(before, ConnectionState::Closed);
    assert!(!world.server.sessions()[0].closed.is_cancelled());
    slots.end(slots.ask(key), ConnectionState::Closed);
    soon(world.server.sessions()[0].closed.cancelled()).await;
}

#[tokio::test]
async fn closing_counts_while_a_session_is_checked_after_a_sleep() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.open(key).await.unwrap();
    world.clock.sleep(Duration::from_secs(5 * 60));
    world.server.answers.send_replace(false);
    let close = async {
        let session = &world.server.sessions()[0];
        eventually(|| session.checks.load(Ordering::SeqCst) == 1).await;
        world.connections.close(key);
        world.server.answers.send_replace(true);
    };
    let (opened, ()) = tokio::join!(world.open(key), close);
    assert!(matches!(opened, Err(ConnectionError::ClosedWhileOpening)));
    assert_eq!(world.server.connects(), 1);
}

#[tokio::test]
async fn closing_stops_an_attempt_and_leaves_the_next_alone() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    let close_then_open = async {
        world.server.sees_connects(1).await;
        world.connections.close(key);
        assert!(matches!(
            *world.connections.state(key).borrow(),
            ConnectionState::Closed
        ));
        let answer = async {
            world.server.sees_connects(2).await;
            world.server.sees_given_up(1).await;
            world.server.answers.send_replace(true);
        };
        tokio::join!(world.open(key), answer).0
    };
    let (closed, next) = tokio::join!(world.open(key), close_then_open);
    assert!(matches!(closed, Err(ConnectionError::ClosedWhileOpening)));
    next.unwrap();
    assert!(matches!(
        *world.connections.state(key).borrow(),
        ConnectionState::Open
    ));
    assert_eq!(world.server.open_sessions(), 1);
}

#[tokio::test]
async fn closing_ends_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.connections.close(key);
    soon(world.server.sessions()[0].closed.cancelled()).await;
    assert_eq!(session.catalog().await.unwrap_err(), EngineError::Lost);
    becomes(world.connections.state(key), |state| {
        matches!(state, ConnectionState::Closed)
    })
    .await;
}

#[tokio::test]
async fn quitting_drops_every_tunnel_and_opens_nothing_more() {
    let world = World::new().await;
    let open = world.save(through_ssh()).await;
    let opening = world.save(through_ssh()).await;
    world.open(open).await.unwrap();
    world.server.answers.send_replace(false);
    let quit = async {
        world.server.sees_connects(2).await;
        assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 2);
        soon(world.connections.shut_down()).await;
        assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 0);
    };
    let (cut_short, ()) = tokio::join!(world.open(opening), quit);
    assert!(matches!(
        cut_short,
        Err(ConnectionError::ClosedWhileOpening)
    ));
    assert!(matches!(
        world.open(person(open.connection)).await,
        Err(ConnectionError::ClosedWhileOpening)
    ));
}
