use std::sync::{Arc, atomic::Ordering};

use super::world::{World, agent, becomes, direct, finish, person, request, through_ssh};
use crate::connections::ConnectionState;

#[tokio::test]
async fn every_owner_has_a_session_of_its_own() {
    let world = World::new().await;
    let person = world.save(direct()).await;
    let (one, other) = (agent(person.connection), agent(person.connection));
    for round in 1..=2 {
        let sessions = [
            world.open(person).await.unwrap(),
            world.open(one).await.unwrap(),
            world.open(other).await.unwrap(),
        ];
        assert_eq!(world.server.connects(), 3 * round);
        assert!(!Arc::ptr_eq(&sessions[0], &sessions[1]));
        assert!(!Arc::ptr_eq(&sessions[0], &sessions[2]));
        assert!(!Arc::ptr_eq(&sessions[1], &sessions[2]));
        world.server.dies();
        for session in sessions {
            finish(&session, request("read")).await.unwrap_err();
        }
    }
}

#[tokio::test]
async fn owners_share_a_tunnel_until_the_last_one_closes() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let agent = agent(key.connection);
    let (first, second) = tokio::join!(world.open(key), world.open(agent));
    first.unwrap();
    second.unwrap();
    assert_eq!(world.server.connects(), 2);
    assert_eq!(world.tunnels.opened.load(Ordering::SeqCst), 1);
    let dialled: Vec<_> = world
        .server
        .reached
        .lock()
        .unwrap()
        .iter()
        .map(|(_, dial)| dial.unwrap())
        .collect();
    assert_eq!(dialled[0], dialled[1]);

    world.connections.close(key);
    while world.server.open_sessions() > 1 {
        tokio::task::yield_now().await;
    }
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 1);
    world.connections.close(agent);
    while world.tunnels.open.load(Ordering::SeqCst) > 0 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn one_owner_closing_does_not_show_for_the_other() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let agent = agent(key.connection);
    world.open(key).await.unwrap();
    world.open(agent).await.unwrap();
    world.connections.close(agent);
    becomes(&mut world.state(agent), |state| {
        matches!(state, ConnectionState::Closed)
    })
    .await;
    assert!(matches!(
        *world.state(person(key.connection)).borrow(),
        ConnectionState::Open
    ));
}

#[tokio::test]
async fn a_cut_tunnel_is_not_shared_with_whoever_comes_next() {
    let world = World::new().await;
    let connection = through_ssh();
    let tunnels = &world.connections.parts.tunnels;
    let first = tunnels.lease(&connection).await.unwrap().unwrap();
    world.tunnels.cut();
    let second = tunnels.lease(&connection).await.unwrap().unwrap();
    assert_ne!(first.tunnel.local_address(), second.tunnel.local_address());
}
