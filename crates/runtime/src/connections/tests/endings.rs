use std::{sync::atomic::Ordering, time::Duration};

use datawicket_core::engine::{EngineError, Stop};

use super::world::{
    World, agent, becomes, direct, finish, outcome, request, run, soon, through_ssh,
};
use crate::connections::{ConnectionError, ConnectionState};

fn is_lost(state: &ConnectionState) -> bool {
    matches!(
        state,
        ConnectionState::Failed(ConnectionError::Engine(EngineError::Lost))
    )
}

#[tokio::test]
async fn a_lost_server_is_reached_again_once_and_the_statement_is_not_repeated() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    assert_eq!(
        finish(&session, request("change")).await,
        Err(EngineError::Lost)
    );
    becomes(world.connections.state(key), is_lost).await;
    assert_eq!(world.server.connects(), 1);
    // Whoever kept the session cannot bring it back.
    assert_eq!(
        finish(&session, request("change")).await,
        Err(EngineError::Lost)
    );
    assert_eq!(world.server.connects(), 1);

    let session = world.open(key).await.unwrap();
    assert_eq!(world.server.connects(), 2);
    assert_eq!(world.server.sent(), ["change"]);
    finish(&session, request("read")).await.unwrap();
    assert_eq!(world.server.sent(), ["change", "read"]);
}

#[tokio::test]
async fn work_that_nobody_asked_for_never_connects() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let is_there = async || {
        let session = soon(world.connections.already_open(key)).await.unwrap();
        session.is_some()
    };
    assert!(!is_there().await);
    world.server.answers.send_replace(false);
    let looking = async {
        world.server.sees_connects(1).await;
        assert!(!is_there().await);
        world.server.answers.send_replace(true);
    };
    let (opened, ()) = tokio::join!(world.open(key), looking);
    opened.unwrap();
    assert!(is_there().await);
    world.connections.close(key);
    assert!(!is_there().await);
    assert_eq!(world.server.connects(), 1);

    // The Mac wakes up, and the server is gone.
    world.open(key).await.unwrap();
    world.clock.sleep(Duration::from_secs(5 * 60));
    world.server.dies();
    assert!(!is_there().await);
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test]
async fn a_loss_outside_a_run_ends_the_session_too() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    assert_eq!(session.catalog().await.unwrap_err(), EngineError::Lost);
    world.open(key).await.unwrap().catalog().await.unwrap();
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test]
async fn a_loss_before_the_engine_accepts_a_run_ends_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let lost = request("lost before it is accepted");
    assert_eq!(finish(&session, lost).await, Err(EngineError::Lost));
    becomes(world.connections.state(key), is_lost).await;
}

#[tokio::test]
async fn a_stop_that_is_not_confirmed_ends_the_session() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let ignored = request("wait and do not confirm");
    ignored.cancel.cancel();
    assert_eq!(
        finish(&session, ignored).await,
        Err(EngineError::StopUnconfirmed(Stop::Cancelled))
    );
    becomes(world.connections.state(key), is_lost).await;
}

#[tokio::test]
async fn a_stop_that_nobody_asked_for_is_a_loss() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let session = world.open(key).await.unwrap();
    let mut events = run(&session, request("wait and do not confirm")).await;
    world.tunnels.cut();
    assert_eq!(outcome(&mut events).await, Err(EngineError::Lost));
}

#[tokio::test]
async fn reconnecting_is_tried_once_for_each_use() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    finish(&session, request("read")).await.unwrap_err();
    let refusal = EngineError::Unreachable {
        host: "db.shop.example".to_owned(),
    };
    *world.server.refusal.lock().unwrap() = Some(refusal.clone());
    for connects in 2..4 {
        assert!(matches!(
            world.open(key).await,
            Err(ConnectionError::Engine(error)) if error == refusal
        ));
        assert_eq!(world.server.connects(), connects);
    }
}

#[tokio::test]
async fn a_cut_tunnel_ends_the_sessions_of_everyone_and_their_runs() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let agent = agent(key.connection);
    let session = world.open(key).await.unwrap();
    world.open(agent).await.unwrap();
    let mut events = run(&session, request("wait")).await;

    world.tunnels.cut();
    assert_eq!(outcome(&mut events).await, Err(EngineError::Lost));
    becomes(world.connections.state(key), is_lost).await;
    becomes(world.connections.state(agent), is_lost).await;

    world.open(key).await.unwrap();
    world.open(agent).await.unwrap();
    assert_eq!(world.tunnels.opened.load(Ordering::SeqCst), 2);
    assert_eq!(world.server.connects(), 4);
    assert_eq!(world.server.sent(), ["wait"]);
}
