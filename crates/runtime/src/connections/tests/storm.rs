use std::{sync::atomic::Ordering, time::Duration};

use datawicket_core::connection::{Connection, Target};

use super::world::{World, agent, finish, request, through_ssh};
use crate::connections::{ConnectionState, SessionKey};

const ROUNDS: usize = 40;

/// Opens, closes, edits, cuts and gives up all at once, and then counts what is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_left_behind_by_callers_in_each_others_way() {
    let world = World::new().await;
    let connection = through_ssh();
    let person = world.save(connection.clone()).await;
    let keys = [person, agent(person.connection)];
    for round in 0..ROUNDS {
        let edited = Connection {
            target: Target {
                database: Some(format!("shop-{round}")),
                ..connection.target.clone()
            },
            ..connection.clone()
        };
        let edit = async { world.saved().update(edited).await.unwrap() };
        let cut = async { world.tunnels.cut() };
        tokio::join!(
            use_it(&world, keys[0]),
            use_it(&world, keys[1]),
            use_it(&world, keys[0]),
            give_up(&world, keys[0]),
            give_up(&world, keys[1]),
            edit,
            cut,
        );
        world.connections.close(keys[round % 2]);
    }
    for key in keys {
        world.open(key).await.unwrap();
        assert!(matches!(*world.state(key).borrow(), ConnectionState::Open));
    }
    settles(|| world.server.open_sessions() == keys.len()).await;
    settles(|| world.tunnels.open.load(Ordering::SeqCst) == 1).await;
    for key in keys {
        world.connections.close(key);
    }
    settles(|| world.server.open_sessions() == 0).await;
    settles(|| world.tunnels.open.load(Ordering::SeqCst) == 0).await;
}

async fn use_it(world: &World, key: SessionKey) {
    if let Ok(session) = world.open(key).await {
        finish(&session, request("read")).await.ok();
    }
}

async fn give_up(world: &World, key: SessionKey) {
    tokio::time::timeout(Duration::from_micros(200), world.open(key))
        .await
        .ok();
}

async fn settles(is_so: impl Fn() -> bool) {
    let waiting = async {
        while !is_so() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap();
}
