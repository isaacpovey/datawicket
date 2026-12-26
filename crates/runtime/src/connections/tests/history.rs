use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use datawicket_core::{
    connection::{Connection, Target},
    engine::{DatabaseChoice, EngineError, Gate, Refusal, RunEvent, RunRequest},
    operation::Operation,
};
use datawicket_store::{Area, History, HistoryEntry, RunOutcome};
use time::OffsetDateTime;

use super::{
    fake_engine::{FakeEngine, FakeServer},
    world::{World, agent, direct, finish, request, run, soon},
};
use crate::connections::{ConsoleGate, Owner};

async fn entries(world: &World) -> Vec<HistoryEntry> {
    History::new(world.store.clone()).load().await.unwrap()
}

#[tokio::test]
async fn every_run_is_written_down_once_with_its_outcome() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let cancelled = request("wait");
    cancelled.cancel.cancel();
    let unconfirmed = request("wait and do not confirm");
    unconfirmed.cancel.cancel();
    let refused = RunRequest {
        gate: Arc::new(ConsoleGate::ReadOnly),
        ..request("change")
    };
    for (request, rows, outcome) in [
        (request("rows"), 3, RunOutcome::Succeeded),
        (request("fail"), 0, RunOutcome::Failed),
        (cancelled, 0, RunOutcome::Cancelled),
        (unconfirmed, 0, RunOutcome::Lost),
        (refused, 0, RunOutcome::Refused),
        (request("vanish"), 0, RunOutcome::Lost),
    ] {
        let before = entries(&world).await.len();
        let source = request.source.clone();
        let session = world.open(key).await.unwrap();
        finish(&session, request).await.ok();
        let entries = entries(&world).await;
        assert_eq!(entries.len(), before + 1, "{source}");
        assert_eq!(entries[0].source, source);
        assert_eq!(entries[0].rows, rows, "{source}");
        assert_eq!(entries[0].outcome, outcome, "{source}");
        assert_eq!(entries[0].connection, key.connection);
    }
}

#[tokio::test]
async fn a_run_is_over_only_when_it_is_written_down() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let blocker = rusqlite::Connection::open(&world.path).unwrap();
    blocker.execute_batch("begin immediate").unwrap();
    let mut events = run(&session, request("read")).await;
    soon(events.recv()).await.unwrap();
    let too_early = tokio::time::timeout(Duration::from_millis(50), events.recv());
    too_early.await.unwrap_err();
    blocker.execute_batch("commit").unwrap();
    let last = soon(events.recv()).await;
    assert!(matches!(last, Some(RunEvent::Finished(Ok(_)))));
}

#[tokio::test]
async fn a_run_in_a_lost_session_is_written_down() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.dies();
    for runs in 1..=2 {
        assert_eq!(
            finish(&session, request("read")).await,
            Err(EngineError::Lost)
        );
        let entries = entries(&world).await;
        assert_eq!(entries.len(), runs);
        assert_eq!(entries[0].outcome, RunOutcome::Lost);
    }
}

#[tokio::test]
async fn the_entry_says_who_ran_it() {
    let world = World::new().await;
    let person = world.save(direct()).await;
    let agent = agent(person.connection);
    for key in [person, agent] {
        let session = world.open(key).await.unwrap();
        finish(&session, request("read")).await.unwrap();
    }
    let owners: Vec<_> = entries(&world)
        .await
        .into_iter()
        .map(|entry| entry.agent.map_or(Owner::Person, Owner::Agent))
        .collect();
    assert_eq!(owners, [agent.owner, Owner::Person]);
}

async fn world_that_chooses(databases: DatabaseChoice) -> World {
    let server = Arc::new(FakeServer::new());
    let mut engine = FakeEngine::new(Arc::clone(&server));
    engine.descriptor.databases = databases;
    World::with((server, Arc::new(engine))).await
}

#[tokio::test]
async fn the_entry_says_in_which_database_it_started() {
    let a_run = DatabaseChoice::OnePerRun { default: "test" };
    for (databases, own, named, started) in [
        (a_run, None, None, Some("test")),
        (a_run, Some("shop"), None, Some("shop")),
        (a_run, Some("shop"), Some("activity"), Some("activity")),
        (DatabaseChoice::OnePerConnection, Some("shop"), None, None),
    ] {
        let world = world_that_chooses(databases).await;
        let person = world.save(on_database(own)).await;
        for key in [person, agent(person.connection)] {
            let session = world.open(key).await.unwrap();
            let request = RunRequest {
                database: named.map(str::to_owned),
                ..request("read")
            };
            finish(&session, request).await.unwrap();
            assert_eq!(entries(&world).await[0].database.as_deref(), started);
        }
    }
}

#[tokio::test]
async fn the_entry_has_the_database_of_the_session_and_not_of_what_is_saved_now() {
    let world = world_that_chooses(DatabaseChoice::OnePerRun { default: "test" }).await;
    let connection = on_database(Some("shop"));
    let key = world.save(connection.clone()).await;
    let session = world.open(key).await.unwrap();
    let edited = Connection {
        id: connection.id,
        ..on_database(Some("activity"))
    };
    world.saved().update(edited).await.unwrap();
    finish(&session, request("read")).await.ok();
    assert_eq!(entries(&world).await[0].database.as_deref(), Some("shop"));
}

fn on_database(name: Option<&str>) -> Connection {
    let plain = direct();
    Connection {
        target: Target {
            database: name.map(str::to_owned),
            ..plain.target
        },
        ..plain
    }
}

#[tokio::test(start_paused = true)]
async fn the_entry_says_when_and_how_long() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let started_at = OffsetDateTime::UNIX_EPOCH + world.elapsed();
    let running = request("wait");
    let cancel = running.cancel.clone();
    let (outcome, ()) = tokio::join!(finish(&session, running), async {
        tokio::time::sleep(Duration::from_secs(9)).await;
        cancel.cancel();
    });
    assert_eq!(outcome, Err(EngineError::Cancelled));
    let entry = &entries(&world).await[0];
    assert_eq!(entry.started_at, started_at);
    assert_eq!(entry.took, Duration::from_secs(9));
}

#[tokio::test]
async fn a_reader_that_leaves_cancels_the_run_and_it_is_still_written_down() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let mut changes = world.store.changes();
    let mut events = run(&session, request("wait")).await;
    soon(events.recv()).await.unwrap();
    drop(events);
    soon(async { while changes.recv().await.unwrap() != Area::History {} }).await;
    assert_eq!(entries(&world).await[0].outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn a_run_that_could_not_be_written_down_says_so() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.execute("drop table history");
    let mut events = run(&session, request("read")).await;
    let mut last_two = [None, None];
    while let Some(event) = soon(events.recv()).await {
        last_two = [last_two[1].take(), Some(event)];
    }
    assert!(matches!(
        last_two,
        [Some(RunEvent::Notice(_)), Some(RunEvent::Finished(Ok(_)))]
    ));
}

struct NeedsApproval;

#[async_trait]
impl Gate for NeedsApproval {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        Err(Refusal::NeedsApproval(Box::new(operation.clone())))
    }
}

#[tokio::test]
async fn nothing_is_sent_that_the_gate_refuses() {
    let world = World::new().await;
    let person = world.save(direct()).await;
    let agent = agent(person.connection);
    let session = world.open(agent).await.unwrap();
    let request = RunRequest {
        gate: Arc::new(NeedsApproval),
        ..request("change")
    };
    assert!(matches!(
        finish(&session, request).await,
        Err(EngineError::Refused(Refusal::NeedsApproval(_)))
    ));
    assert!(world.server.sent().is_empty());
    assert_eq!(entries(&world).await[0].outcome, RunOutcome::Refused);
}

#[tokio::test]
async fn the_console_gate_follows_the_tab() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    for (gate, source, sent) in [
        (ConsoleGate::ReadOnly, "read", true),
        (ConsoleGate::ReadOnly, "change", false),
        (ConsoleGate::ReadOnly, "begin", false),
        (ConsoleGate::Writable, "read", true),
        (ConsoleGate::Writable, "change", true),
        (ConsoleGate::Writable, "begin", true),
    ] {
        let before = world.server.sent().len();
        let request = RunRequest {
            gate: Arc::new(gate),
            ..request(source)
        };
        assert_eq!(finish(&session, request).await.is_ok(), sent);
        assert_eq!(world.server.sent().len() - before, usize::from(sent));
    }
}
