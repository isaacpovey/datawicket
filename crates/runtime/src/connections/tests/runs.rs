use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use datawicket_core::{
    connection::ConnectionId,
    engine::{EditRequest, EngineError, RunEvent, RunRequest},
    operation::Risk,
};
use datawicket_store::{History, HistoryEntry, RunOutcome};
use futures_util::FutureExt;
use tokio::sync::broadcast::Receiver;

use super::world::{World, direct, eventually, finish, outcome, request, run, soon, through_ssh};
use crate::connections::ConsoleGate;

/// Long enough to notice that something did not wait.
const A_MOMENT: Duration = Duration::from_millis(50);

async fn entries(world: &World) -> Vec<HistoryEntry> {
    History::new(world.store.clone()).load().await.unwrap()
}

#[derive(Debug)]
enum Stop {
    Cancel,
    Close,
    Cut,
}

/// Everything here happens while the caller holds on to the events and reads none.
#[tokio::test]
async fn a_run_ends_even_when_its_reader_stopped_reading() {
    for (stop, expected) in [
        (Stop::Cancel, RunOutcome::Cancelled),
        (Stop::Close, RunOutcome::Cancelled),
        (Stop::Cut, RunOutcome::Lost),
    ] {
        let world = World::new().await;
        let key = world.save(through_ssh()).await;
        let session = world.open(key).await.unwrap();
        let flood = request("flood");
        let cancel = flood.cancel.clone();
        let mut changes = world.store.changes();
        let mut events = run(&session, flood).await;
        eventually(|| events.len() == 1).await;
        match stop {
            Stop::Cancel => cancel.cancel(),
            Stop::Close => world.connections.close(key),
            Stop::Cut => world.tunnels.cut(),
        }
        soon(changes.recv()).await.unwrap();
        assert_eq!(entries(&world).await[0].outcome, expected, "{stop:?}");
        outcome(&mut events).await.unwrap_err();
    }
}

#[tokio::test]
async fn a_run_that_succeeds_after_all_says_that_rows_are_missing() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let flood = request("flood until it is done");
    let cancel = flood.cancel.clone();
    let mut events = run(&session, flood).await;
    eventually(|| events.len() == 1).await;
    let mut changes = world.store.changes();
    cancel.cancel();
    soon(changes.recv()).await.unwrap();
    assert!(outcome(&mut events).await.unwrap().truncated);
    assert_eq!(entries(&world).await[0].outcome, RunOutcome::Succeeded);
}

/// Otherwise nobody could tell that this run may still change data.
#[tokio::test]
async fn a_reader_that_fell_behind_still_hears_that_a_change_started() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let flood = request("flood and change");
    let cancel = flood.cancel.clone();
    let mut events = run(&session, flood).await;
    eventually(|| events.len() == 1).await;
    let mut changes = world.store.changes();
    cancel.cancel();
    soon(changes.recv()).await.unwrap();
    let mut started = vec![];
    while let Some(event) = soon(events.recv()).await {
        if let RunEvent::Started { operation, .. } = event {
            started.push(operation.risk);
        }
    }
    assert_eq!(started, [Risk::Read, Risk::Change]);
}

#[tokio::test]
async fn a_run_starts_only_when_the_engine_accepts_it() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.answers.send_replace(false);
    let waiting = tokio::time::timeout(A_MOMENT, session.run(request("read")));
    assert!(waiting.await.is_err());
    // Whoever gave up waiting never ran anything.
    world.server.answers.send_replace(true);
    finish(&session, request("change")).await.unwrap();
    assert_eq!(world.server.sent(), ["change"]);
    assert_eq!(entries(&world).await.len(), 1);
}

#[tokio::test]
async fn a_run_can_be_cancelled_before_the_engine_accepts_it() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.answers.send_replace(false);
    let cancelled = request("change");
    cancelled.cancel.cancel();
    assert_eq!(
        finish(&session, cancelled).await,
        Err(EngineError::Cancelled)
    );
    assert!(world.server.sent().is_empty());
    assert_eq!(entries(&world).await[0].outcome, RunOutcome::Cancelled);
}

#[tokio::test]
async fn a_run_the_engine_does_not_accept_finishes_and_is_written_down() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    assert!(matches!(
        finish(&session, request("unaccepted")).await,
        Err(EngineError::Unsupported(_))
    ));
    assert_eq!(entries(&world).await[0].outcome, RunOutcome::Failed);
}

/// Neither the engine nor the reader does anything to end these.
#[tokio::test]
async fn quitting_writes_down_what_runs_and_waits_for_nothing_else() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    let session = world.open(key).await.unwrap();
    let mut deaf = run(&session, request("deaf")).await;
    let flood = run(&session, request("flood")).await;
    eventually(|| world.server.sent().len() == 2 && flood.len() == 1).await;
    world.server.answers.send_replace(false);
    let quit = soon(world.connections.shut_down());
    let (unaccepted, ()) = tokio::join!(finish(&session, request("read")), quit);
    assert_eq!(unaccepted, Err(EngineError::Cancelled));
    let outcome_of = async |source: &str| {
        let entries = entries(&world).await;
        let entry = entries.into_iter().find(|entry| entry.source == source);
        entry.unwrap().outcome
    };
    assert_eq!(outcome_of("deaf").await, RunOutcome::Lost);
    assert_eq!(outcome_of("flood").await, RunOutcome::Lost);
    assert_eq!(outcome_of("read").await, RunOutcome::Cancelled);
    assert_eq!(outcome(&mut deaf).await, Err(EngineError::Lost));
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn quitting_does_not_wait_for_a_caller_that_stopped_polling() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    world.server.answers.send_replace(false);
    let mut waiting = session.run(request("read"));
    assert!((&mut waiting).now_or_never().is_none());
    soon(world.connections.shut_down()).await;
    drop(waiting);
    assert!(world.server.sent().is_empty());
}

#[tokio::test]
async fn quitting_does_not_wait_for_a_session_that_is_already_closing() {
    let world = World::new().await;
    let key = world.save(through_ssh()).await;
    world.open(key).await.unwrap();
    world.server.answers.send_replace(false);
    world.connections.close(key);
    eventually(|| world.server.open_sessions() == 0).await;
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 1);
    soon(world.connections.shut_down()).await;
    assert_eq!(world.tunnels.open.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn quitting_waits_until_the_history_is_saved() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let _deaf = run(&session, request("deaf")).await;
    let blocker = rusqlite::Connection::open(&world.path).unwrap();
    blocker.execute_batch("begin immediate").unwrap();
    let too_early = tokio::time::timeout(A_MOMENT, world.connections.shut_down());
    too_early.await.unwrap_err();
    blocker.execute_batch("commit").unwrap();
    soon(world.connections.shut_down()).await;
    assert_eq!(entries(&world).await.len(), 1);
}

fn announced(changes: &mut Receiver<ConnectionId>) -> usize {
    std::iter::from_fn(|| changes.try_recv().ok()).count()
}

#[tokio::test]
async fn a_run_that_may_change_data_says_so_before_and_after() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let mut changes = world.connections.data_changes();
    let read_only = RunRequest {
        read_only: true,
        ..request("change")
    };
    for harmless in [request("read"), read_only] {
        finish(&session, harmless).await.unwrap();
        assert_eq!(announced(&mut changes), 0);
        assert!(!entries(&world).await[0].may_have_changed);
    }

    let long = request("change and wait");
    let cancel = long.cancel.clone();
    let mut events = run(&session, long).await;
    assert_eq!(soon(changes.recv()).await.unwrap(), key.connection);
    assert!(changes.is_empty());
    cancel.cancel();
    outcome(&mut events).await.unwrap_err();
    assert_eq!(announced(&mut changes), 1);
    assert!(entries(&world).await[0].may_have_changed);
}

#[tokio::test]
async fn an_edit_of_rows_says_so_before_and_after() {
    let world = World::new().await;
    let key = world.save(direct()).await;
    let session = world.open(key).await.unwrap();
    let mut changes = world.connections.data_changes();
    let gate = Arc::new(ConsoleGate::Writable);
    let edits = EditRequest {
        edits: vec![],
        gate,
    };
    // Also one that failed, which may have saved some of it.
    session.apply_edits(edits).await.unwrap_err();
    assert_eq!(announced(&mut changes), 2);
}

#[tokio::test]
async fn read_only_connections_enforce_the_lock_even_with_a_writable_gate() {
    use datawicket_core::engine::Refusal;
    let world = World::new().await;
    let mut connection = direct();
    connection.read_only = true;
    let key = world.save(connection).await;
    for session in [
        world.open(key).await.unwrap(),
        world.connections.open_writer(key).await.unwrap(),
    ] {
        let denied = EngineError::Refused(Refusal::Denied);
        let read = |text| RunRequest {
            read_only: true,
            ..request(text)
        };
        finish(&session, read("read")).await.unwrap();
        for source in ["change", "begin"] {
            assert!(matches!(
                session.run(request(source)).await,
                Err(EngineError::Refused(Refusal::Denied))
            ));
            assert_eq!(finish(&session, read(source)).await, Err(denied.clone()));
        }
        assert_eq!(session.plan_edits(&[]), Err(denied.clone()));
        let edits = EditRequest {
            edits: vec![],
            gate: Arc::new(ConsoleGate::Writable),
        };
        assert_eq!(session.apply_edits(edits).await, Err(denied));
    }
}
