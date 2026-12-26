//! What a tab hears when its session ended while it may have had a transaction open.

use std::{sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Environment, TabId},
    engine::{EngineError, Place, PrepareRequest, RunRequest, Session, Stop},
};

use super::world::{World, agent, direct, eventually, finish, outcome, request, run, through_ssh};
use crate::connections::SessionKey;

const SLEEP: Duration = Duration::from_secs(60);
const HOURS: Duration = Duration::from_secs(8 * 60 * 60);

fn in_tab(tab: TabId, source: &str) -> RunRequest {
    RunRequest {
        tab,
        ..request(source)
    }
}

async fn ask(session: &Arc<dyn Session>, tab: TabId) -> Result<(), EngineError> {
    let place = Some(Place { tab, schema: None });
    let source = "commit";
    let prepared = session.prepare(PrepareRequest { source, place }).await;
    prepared.map(|_| ())
}

async fn begin(world: &World, key: SessionKey) -> TabId {
    let session = world.open(key).await.unwrap();
    let begin = request("begin");
    let tab = begin.tab;
    finish(&session, begin).await.unwrap();
    tab
}

/// In the session that is open by then.
async fn commit(world: &World, (key, tab): (SessionKey, TabId)) -> Result<(), EngineError> {
    let session = world.open(key).await.unwrap();
    finish(&session, in_tab(tab, "commit")).await.map(|_| ())
}

fn commits(world: &World) -> usize {
    let sent = world.server.sent();
    sent.iter().filter(|source| *source == "commit").count()
}

#[track_caller]
fn assert_refused_once((first, second): (Result<(), EngineError>, Result<(), EngineError>)) {
    assert_eq!(first, Err(EngineError::Reconnected));
    assert_eq!(second, Ok(()));
}

#[derive(Debug, Clone, Copy)]
enum End {
    RunOfAnotherTab(&'static str),
    CatalogCall,
    Tunnel,
    Sleep,
    Settings,
    Closed,
}

async fn end_session(world: &World, (key, end): (SessionKey, End)) {
    let session = world.open(key).await.unwrap();
    match end {
        End::RunOfAnotherTab(source) => {
            let running = request(source);
            running.cancel.cancel();
            finish(&session, running).await.unwrap_err();
        }
        End::CatalogCall => {
            world.server.dies();
            session.catalog().await.unwrap_err();
        }
        End::Tunnel => world.tunnels.cut(),
        End::Sleep => {
            world.server.dies();
            world.clock.sleep(SLEEP);
        }
        End::Settings => {
            let mut edited = world.saved().load(key.connection).await.unwrap();
            edited.target.hosts[0].host = "new.shop.example".to_owned();
            edited.environment = Environment::Staging;
            world.saved().update(edited).await.unwrap();
        }
        End::Closed => world.connections.close(key),
    }
    if !matches!(end, End::Sleep) {
        eventually(|| world.server.open_sessions() == 0).await;
    }
}

#[tokio::test]
async fn a_tab_is_refused_once_however_its_session_ended() {
    for end in [
        End::RunOfAnotherTab("vanish"),
        End::RunOfAnotherTab("wait and do not confirm"),
        End::CatalogCall,
        End::Tunnel,
        End::Sleep,
        End::Settings,
        End::Closed,
    ] {
        let world = World::new().await;
        let key = world.save(through_ssh()).await;
        let tab = begin(&world, key).await;
        end_session(&world, (key, end)).await;
        let first = commit(&world, (key, tab)).await;
        assert_eq!(commits(&world), 0, "{end:?}");
        assert_refused_once((first, commit(&world, (key, tab)).await));
        assert_eq!(commits(&world), 1, "{end:?}");
        assert_eq!(world.server.connects(), 2, "the new session goes on");
    }
}

#[tokio::test]
async fn a_question_is_refused_like_a_run() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    let session = world.open(key).await.unwrap();
    let first = ask(&session, tab).await;
    assert_refused_once((first, ask(&session, tab).await));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
    assert_eq!(world.server.connects(), 2);
}

#[tokio::test]
async fn other_tabs_are_not_refused() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let only_changes = request("change");
    let tab = only_changes.tab;
    finish(&session, only_changes).await.unwrap();
    begin(&world, key).await;
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    for tab in [tab, TabId::generate()] {
        assert_eq!(commit(&world, (key, tab)).await, Ok(()));
    }
}

#[tokio::test]
async fn a_tab_that_heard_of_the_loss_is_not_refused() {
    for (source, heard) in [
        ("vanish", EngineError::Lost),
        ("lost before it is accepted", EngineError::Lost),
        (
            "wait and do not confirm",
            EngineError::StopUnconfirmed(Stop::Cancelled),
        ),
    ] {
        let world = World::new().await;
        let key = world.save(direct()).await;
        let tab = begin(&world, key).await;
        let session = world.open(key).await.unwrap();
        let running = in_tab(tab, source);
        let cancel = running.cancel.clone();
        let mut events = run(&session, running).await;
        cancel.cancel();
        assert_eq!(outcome(&mut events).await, Err(heard), "{source}");
        assert_eq!(commit(&world, (key, tab)).await, Ok(()), "{source}");
    }
}

#[tokio::test]
async fn a_question_that_heard_of_the_loss_is_enough() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    assert_eq!(ask(&session, tab).await, Err(EngineError::Lost));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

#[tokio::test]
async fn a_run_that_the_end_cut_short_is_enough() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    let mut events = run(&session, in_tab(tab, "wait")).await;
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    assert_eq!(outcome(&mut events).await, Err(EngineError::Lost));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

/// It asked for the session before it ended.
#[tokio::test]
async fn a_run_that_comes_too_late_for_its_session_is_enough() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    let late = finish(&session, in_tab(tab, "commit")).await;
    assert_eq!(late.map(|_| ()), Err(EngineError::Lost));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

#[tokio::test]
async fn a_tab_without_a_server_connection_of_its_own_has_nothing_to_lose() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let script = request("script");
    let tab = script.tab;
    finish(&session, script).await.unwrap();
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

#[tokio::test]
async fn owners_do_not_lose_what_others_had() {
    let world = World::new().await;
    let connection = direct();
    let other = agent(connection.id);
    let key = world.save(connection).await;
    let tab = begin(&world, other).await;
    begin(&world, key).await;
    world.connections.close(key);
    assert_eq!(commit(&world, (other, tab)).await, Ok(()));
}

/// Time only passes for the clock here, so nothing else can end the session.
#[tokio::test(start_paused = true)]
async fn what_was_left_behind_does_not_keep_the_next_session_open() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    begin(&world, key).await;
    end_session(&world, (key, End::Closed)).await;
    world.open(key).await.unwrap();
    tokio::time::sleep(HOURS).await;
    assert_eq!(world.server.open_sessions(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_new_transaction_after_the_refusal_keeps_the_session_open() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    end_session(&world, (key, End::Closed)).await;
    commit(&world, (key, tab)).await.unwrap_err();
    let session = world.open(key).await.unwrap();
    finish(&session, in_tab(tab, "begin")).await.unwrap();
    tokio::time::sleep(HOURS).await;
    assert_eq!(world.server.open_sessions(), 1);
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}
