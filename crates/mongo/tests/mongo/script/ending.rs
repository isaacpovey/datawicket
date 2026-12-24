//! A run ends when it is told to, whatever its reader does.

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Gate, Limits, Refusal, RunEvent, RunHandle, RunRequest},
    operation::Operation,
};
use mongodb::bson::{Document, RawDocument, doc};
use tokio::{
    task::block_in_place,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{Allowing, on_server, request};
use crate::hostile_server::{documents, name_of};

const PATIENCE: Duration = Duration::from_secs(5);

fn carts(command: &RawDocument) -> Document {
    match name_of(command) {
        "insert" | "drop" => doc! { "ok": 1, "n": 1 },
        "listCollections" => documents(vec![]),
        "find" => documents(vec![doc! { "a": 1 }, doc! { "a": 2 }]),
        name => panic!("sent {name}"),
    }
}

/// Waits until the run cannot say anything more without a reader.
async fn until_full(run: &RunHandle) {
    let full = async {
        let mut before = 0;
        while before == 0 || run.events.len() != before {
            before = run.events.len();
            sleep(Duration::from_millis(100)).await;
        }
    };
    timeout(PATIENCE, full).await.unwrap();
}

/// Looks without reading anything.
async fn until_ended(run: &RunHandle) {
    while !run.events.is_closed() {
        sleep(Duration::from_millis(10)).await;
    }
}

async fn rest_of(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = vec![];
    while let Some(event) = run.events.recv().await {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn a_cancelled_run_ends_without_a_reader() {
    for source in [
        "for (let i = 0; i < 500; i++) print(i)",
        "for (let i = 0; i < 500; i++) db.carts.insertOne({ i })",
        "for (let i = 0; i < 500; i++) { print(i); db.carts.insertOne({ i }) }",
        "for (let i = 0; i < 500; i++) db.carts.find().toArray()",
        "for (let i = 0; i < 500; i++) db.carts.find().next()",
        // Over before it is cancelled, but not everything is read
        "for (let i = 0; i < 70; i++) print(i)",
    ] {
        let session = on_server(carts).await;
        let request = request(source, Arc::new(Allowing::default()));
        let cancel = request.cancel.clone();
        let run = session.run(request).await.unwrap();
        until_full(&run).await;
        cancel.cancel();
        let ended = timeout(PATIENCE, until_ended(&run)).await;
        assert_eq!(ended, Ok(()), "{source}");
        let last = rest_of(run).await.pop();
        let Some(RunEvent::Finished(outcome)) = last else {
            panic!("{source}: {last:?}");
        };
        assert_eq!(outcome, Err(EngineError::Cancelled), "{source}");
    }
}

/// Lets an operation through and cancels its run.
#[derive(Default)]
struct Cancelling(OnceLock<CancellationToken>);

#[async_trait]
impl Gate for Cancelling {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        self.0.get().unwrap().cancel();
        Ok(())
    }
}

/// Notes every command that a script asked for.
fn writing_down(sent: Arc<Mutex<Vec<String>>>) -> impl Fn(&RawDocument) -> Document {
    move |command| {
        let looks_for_views = name_of(command) == "listCollections";
        let looks_for_work = command.get_i32("aggregate").is_ok();
        if !looks_for_views && !looks_for_work {
            sent.lock().unwrap().push(name_of(command).to_owned());
        }
        documents(vec![])
    }
}

/// The gate lets the operation through, but the run is cancelled by then.
#[tokio::test]
async fn nothing_is_sent_after_a_cancel() {
    for source in [
        "db.carts.insertOne({ a: 1 })",
        "db.carts.insertMany([{ a: 1 }])",
        "db.carts.drop()",
        "db.carts.aggregate([{ $out: 'copy' }])",
        "db.carts.find().next()",
        "db.runCommand({ drop: 'carts' })",
    ] {
        let sent = Arc::new(Mutex::new(vec![]));
        let session = on_server(writing_down(Arc::clone(&sent)));
        let gate = Arc::new(Cancelling::default());
        let request = request(source, gate.clone());
        gate.0.set(request.cancel.clone()).unwrap();
        let events = rest_of(session.await.run(request).await.unwrap()).await;
        assert_eq!(*sent.lock().unwrap(), Vec::<String>::new(), "{source}");
        let [RunEvent::Finished(outcome)] = events.as_slice() else {
            panic!("{source}: {events:?}");
        };
        assert_eq!(*outcome, Err(EngineError::Cancelled), "{source}");
    }
}

#[tokio::test]
async fn an_operation_that_never_started_is_never_done() {
    // One less than fits, one that fills the last place, and one too many
    for prints in 61..=64 {
        let source = format!("for (let i = 0; i < {prints}; i++) print(i); db.carts.drop()");
        let gate = Arc::new(Cancelling::default());
        let request = request(&source, gate.clone());
        let cancel = request.cancel.clone();
        gate.0.set(cancel.clone()).unwrap();
        let session = on_server(carts).await;
        let run = session.run(request).await.unwrap();
        timeout(PATIENCE, cancel.cancelled()).await.unwrap();
        let events = rest_of(run).await;
        let started = |event: &RunEvent| matches!(event, RunEvent::Started { .. });
        let done = |event: &RunEvent| matches!(event, RunEvent::OperationDone { .. });
        let has_started = events.iter().any(started);
        assert!(has_started || !events.iter().any(done), "{prints}");
    }
}

/// Holds up its thread, as reading a very large operation does.
struct Slow;

#[async_trait]
impl Gate for Slow {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        block_in_place(|| std::thread::sleep(Duration::from_secs(2)));
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_once_the_time_is_up() {
    let run = request("db.carts.insertOne({ a: 1 })", Arc::new(Slow));
    let time = Duration::from_millis(500);
    let limits = Limits { time, ..run.limits };
    let session = on_server(carts).await;
    let run = session.run(RunRequest { limits, ..run }).await.unwrap();
    let events = rest_of(run).await;
    let [RunEvent::Finished(outcome)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(*outcome, Err(EngineError::TimedOut(time)));
}
