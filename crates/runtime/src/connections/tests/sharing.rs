use std::sync::{Arc, atomic::Ordering};

use datawicket_core::engine::EngineError;

use super::world::{World, becomes, direct, person};
use crate::connections::{ConnectionError, ConnectionState, Step};

#[tokio::test]
async fn callers_at_once_share_one_attempt() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    let answer = async {
        world.sees_waiting(key, 2).await;
        assert!(matches!(
            *world.state(key).borrow(),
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
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    *world.server.refusal.lock().unwrap() = Some(EngineError::SignInRefused);
    let answer = async {
        world.sees_waiting(key, 2).await;
        world.server.answers.send_replace(true);
    };
    let (first, second, ()) = tokio::join!(world.open(key), world.open(key), answer);
    for outcome in [first, second] {
        assert!(matches!(
            outcome,
            Err(ConnectionError::Engine(EngineError::SignInRefused))
        ));
    }
    assert!(matches!(
        *world.state(key).borrow(),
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
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    let mut first = Box::pin(world.open(key));
    let mut second = Box::pin(world.open(key));
    tokio::select! {
        biased;
        _ = &mut first => panic!("nobody answered"),
        _ = &mut second => panic!("nobody answered"),
        () = world.sees_waiting(key, 2) => {}
    }
    drop(first);
    assert_eq!(world.server.given_up.load(Ordering::SeqCst), 0);
    drop(second);
    assert_eq!(world.server.given_up.load(Ordering::SeqCst), 1);
    assert!(matches!(
        *world.state(key).borrow(),
        ConnectionState::Closed
    ));

    world.server.answers.send_replace(true);
    world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test]
async fn whoever_stays_still_gets_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    world.server.answers.send_replace(false);
    let leaves = async {
        tokio::select! {
            _ = world.open(key) => panic!("nobody answered"),
            () = world.sees_waiting(key, 2) => {}
        }
        world.server.answers.send_replace(true);
    };
    let (stays, ()) = tokio::join!(world.open(key), leaves);
    stays.unwrap();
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
            *world.state(key).borrow(),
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
    assert!(matches!(*world.state(key).borrow(), ConnectionState::Open));
    assert_eq!(world.server.open_sessions(), 1);
}

#[tokio::test]
async fn closing_ends_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.connections.close(key);
    world.server.sessions()[0].closed.cancelled().await;
    assert_eq!(session.catalog().await.unwrap_err(), EngineError::Lost);
    let mut state = world.state(key);
    becomes(&mut state, |state| matches!(state, ConnectionState::Closed)).await;
}

#[tokio::test]
async fn quitting_drops_every_tunnel_and_opens_nothing_more() {
    let world = World::new().await;
    let open = world.save(super::world::through_ssh()).await;
    let opening = world.save(super::world::through_ssh()).await;
    world.open(open).await.unwrap();
    world.server.answers.send_replace(false);
    let quit = async {
        world.server.sees_connects(2).await;
        assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 2);
        world.connections.shut_down().await;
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
