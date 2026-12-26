//! What a tab hears when its session ended while it may have had a transaction open.

use std::{sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Environment, TabId},
    engine::{EngineError, Place, PrepareRequest, RunRequest, Session, Stop},
};

use super::world::{World, agent, direct, eventually, finish, outcome, request, run, through_ssh};
use crate::connections::{
    SessionKey,
    tabs::{Marks, Tabs},
};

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

/// Whether it was news, when the console shows that the connection is gone.
fn tell(world: &World, place: (SessionKey, TabId)) -> bool {
    world.connections.was_told(place)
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
async fn a_tab_is_refused_until_it_was_told_however_its_session_ended() {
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
        for _ in 0..2 {
            let refused = commit(&world, (key, tab)).await;
            assert_eq!(refused, Err(EngineError::Reconnected), "{end:?}");
        }
        assert_eq!(commits(&world), 0, "{end:?}");
        assert!(tell(&world, (key, tab)));
        assert_eq!(commit(&world, (key, tab)).await, Ok(()));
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
    for _ in 0..2 {
        assert_eq!(ask(&session, tab).await, Err(EngineError::Reconnected));
    }
    assert!(tell(&world, (key, tab)));
    assert_eq!(ask(&session, tab).await, Ok(()));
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
        assert!(!tell(&world, (key, tab)));
        assert_eq!(commit(&world, (key, tab)).await, Ok(()));
    }
}

#[tokio::test]
async fn telling_of_the_loss_is_enough() {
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
        assert!(tell(&world, (key, tab)), "{source}");
        assert_eq!(commit(&world, (key, tab)).await, Ok(()), "{source}");
    }
}

#[tokio::test]
async fn telling_of_a_question_that_lost_it_is_enough() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    assert_eq!(ask(&session, tab).await, Err(EngineError::Lost));
    assert!(tell(&world, (key, tab)));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

#[tokio::test]
async fn telling_of_a_run_that_the_end_cut_short_is_enough() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    let mut events = run(&session, in_tab(tab, "wait")).await;
    end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
    assert_eq!(outcome(&mut events).await, Err(EngineError::Lost));
    assert!(tell(&world, (key, tab)));
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}

#[tokio::test]
async fn a_loss_that_nobody_was_told_of_is_still_news() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let session = world.open(key).await.unwrap();
    let lost = finish(&session, in_tab(tab, "vanish")).await;
    assert_eq!(lost.map(|_| ()), Err(EngineError::Lost));
    let refused = commit(&world, (key, tab)).await;
    assert_eq!(refused, Err(EngineError::Reconnected));
}

#[tokio::test]
async fn telling_does_not_forget_what_the_open_session_has() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let tab = begin(&world, key).await;
    let earlier = world.open(key).await.unwrap();
    for _ in 0..2 {
        assert!(!tell(&world, (key, tab)), "it is still open");
        end_session(&world, (key, End::RunOfAnotherTab("vanish"))).await;
        let refused = commit(&world, (key, tab)).await;
        assert_eq!(refused, Err(EngineError::Reconnected));
        assert!(tell(&world, (key, tab)));

        let session = world.open(key).await.unwrap();
        finish(&session, in_tab(tab, "begin")).await.unwrap();
        let late = finish(&earlier, in_tab(tab, "commit")).await;
        assert_eq!(late.map(|_| ()), Err(EngineError::Lost));
    }
}

#[test]
fn a_late_mark_of_an_earlier_session_changes_nothing() {
    let marks = Marks::default();
    let [earlier, now] = [1, 2].map(|session| Tabs {
        marks: marks.clone(),
        session,
    });
    let tab = TabId::generate();
    let late = earlier.get(tab);
    now.get(tab).mark();
    late.mark();
    assert!(now.may_have_a_transaction());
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
    assert!(tell(&world, (key, tab)));
    let session = world.open(key).await.unwrap();
    finish(&session, in_tab(tab, "begin")).await.unwrap();
    tokio::time::sleep(HOURS).await;
    assert_eq!(world.server.open_sessions(), 1);
    assert_eq!(commit(&world, (key, tab)).await, Ok(()));
}
