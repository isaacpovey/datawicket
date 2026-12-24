//! What reaches the server, and when.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Gate, Limits, Refusal, RunEvent, RunHandle, RunRequest},
    operation::Operation,
};
use futures_util::future::join_all;
use mongodb::bson::{Bson, Document, RawDocument, doc};
use tokio::{
    task::block_in_place,
    time::{Instant, sleep, timeout},
};

use super::{Allowing, on_server, request};
use crate::hostile_server::{documents, name_of};

const PATIENCE: Duration = Duration::from_secs(10);
/// A second more than the script has, in milliseconds.
const SERVER_LIMIT: i64 = 21_000;

async fn rest_of(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = vec![];
    while let Some(event) = run.events.recv().await {
        events.push(event);
    }
    events
}

struct Sent {
    command: Document,
    /// Since before the script started.
    after: Duration,
}

/// The one command that a script sends.
async fn sent(source: &str) -> Sent {
    let started = Instant::now();
    let received = Arc::new(Mutex::new(vec![]));
    let receiving = Arc::clone(&received);
    let session = on_server(move |command: &RawDocument| {
        if name_of(command) != "listCollections" {
            receiving.lock().unwrap().push(Sent {
                command: Document::try_from(command).unwrap(),
                after: started.elapsed(),
            });
        }
        documents(vec![])
    });
    let request = request(source, Arc::new(Allowing::default()));
    rest_of(session.await.run(request).await.unwrap()).await;
    let mut received = std::mem::take(&mut *received.lock().unwrap());
    assert_eq!(received.len(), 1, "{source}");
    received.remove(0)
}

fn time_limit(command: &Document) -> i64 {
    match command.get("maxTimeMS") {
        Some(Bson::Int64(limit)) => *limit,
        Some(Bson::Int32(limit)) => i64::from(*limit),
        other => panic!("{other:?}"),
    }
}

const HINTED: [&str; 9] = [
    "find({ a: 1 }).hint({ a: 1 }).maxTimeMS(1000).toArray()",
    "find({ a: 1 }).hint({ a: 1 }).maxTimeMS(1000).count()",
    "find({ a: 1 }, null, { hint: { a: 1 }, maxTimeMS: 1000 }).next()",
    "findOne({ a: 1 }, null, { hint: { a: 1 }, maxTimeMS: 1000 })",
    "countDocuments({ a: 1 }, { hint: { a: 1 }, maxTimeMS: 1000 })",
    "distinct('a', {}, { hint: { a: 1 }, maxTimeMS: 1000 })",
    "aggregate([], { hint: { a: 1 }, maxTimeMS: 1000 }).toArray()",
    "aggregate([]).hint({ a: 1 }).maxTimeMS(1000).toArray()",
    "findOneAndDelete({ a: 1 }, { hint: { a: 1 }, maxTimeMS: 1000 })",
];

#[tokio::test]
async fn an_index_and_a_time_limit_of_the_script_are_sent() {
    for call in HINTED {
        let Sent { command, .. } = sent(&format!("db.carts.{call}")).await;
        assert_eq!(
            command.get_document("hint").unwrap(),
            &doc! { "a": 1 },
            "{call}"
        );
        assert_eq!(time_limit(&command), 1000, "{call}");
    }
    for (call, list) in [
        (
            "updateOne({}, { $set: { a: 1 } }, { hint: 'a_1' })",
            "updates",
        ),
        ("replaceOne({}, { a: 1 }, { hint: 'a_1' })", "updates"),
        ("deleteOne({}, { hint: 'a_1' })", "deletes"),
        (
            "bulkWrite([{ deleteOne: { filter: {}, hint: 'a_1' } }])",
            "deletes",
        ),
    ] {
        let Sent { command, .. } = sent(&format!("db.carts.{call}")).await;
        let statement = command.get_array(list).unwrap()[0].as_document().unwrap();
        assert_eq!(statement.get_str("hint").unwrap(), "a_1", "{call}");
    }
}

/// Its one document is always in the first answer.
#[tokio::test]
async fn find_one_does_not_ask_for_an_empty_batch() {
    for size in [0, 5] {
        let source = format!("db.carts.findOne({{}}, null, {{ batchSize: {size} }})");
        let Sent { command, .. } = sent(&source).await;
        assert_eq!(command.get("batchSize"), Some(&Bson::Int32(1)), "{size}");
    }
}

/// The script ends first, so the server's own limit is for when it cannot be told.
#[tokio::test]
async fn the_server_gets_a_second_more_than_the_script() {
    for call in [
        "findOne()",
        "deleteOne({ a: 1 })",
        "find().maxTimeMS(90000).next()",
    ] {
        let Sent { command, after } = sent(&format!("db.carts.{call}")).await;
        let limit = time_limit(&command);
        let earliest = SERVER_LIMIT - i64::try_from(after.as_millis()).unwrap() - 1;
        assert!(
            (earliest..=SERVER_LIMIT).contains(&limit),
            "{call}: {limit}"
        );
    }
}

/// Lets nobody through until three wait, and then waits for a fourth.
#[derive(Default)]
struct Crowd {
    inside: AtomicUsize,
    most: AtomicUsize,
}

#[async_trait]
impl Gate for Crowd {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        let inside = self.inside.fetch_add(1, Ordering::Relaxed) + 1;
        self.most.fetch_max(inside, Ordering::Relaxed);
        let three = async {
            while self.most.load(Ordering::Relaxed) < 3 {
                sleep(Duration::from_millis(5)).await;
            }
        };
        drop(timeout(PATIENCE, three).await);
        sleep(Duration::from_millis(100)).await;
        self.inside.fetch_sub(1, Ordering::Relaxed);
        Ok(())
    }
}

#[tokio::test]
async fn three_scripts_of_a_session_work_at_once() {
    let session = on_server(|_| doc! { "ok": 1, "n": 1 }).await;
    let gate = Arc::new(Crowd::default());
    let runs = (0..5).map(async |_| {
        let request = request("db.carts.deleteOne({ a: 1 })", gate.clone());
        rest_of(session.run(request).await.unwrap()).await.pop()
    });
    for last in join_all(runs).await {
        assert!(matches!(last, Some(RunEvent::Finished(Ok(_)))), "{last:?}");
    }
    assert_eq!(gate.most.load(Ordering::Relaxed), 3);
}

/// What a write of four commands came to, when it had to stop during the one with this number.
struct Stopped {
    inserts: usize,
    affected: Option<u64>,
    outcome: Result<(), EngineError>,
}

/// Fifteen documents of 1 MB fit in one command.
async fn stopped_in(
    (number, stop): (usize, impl Fn() + Send + Sync + 'static),
    run: RunRequest,
) -> Stopped {
    let inserts = Arc::new(AtomicUsize::new(0));
    let inserted = Arc::clone(&inserts);
    let session = on_server(move |command: &RawDocument| {
        if name_of(command) != "insert" {
            return documents(vec![]);
        }
        if inserted.fetch_add(1, Ordering::Relaxed) + 1 == number {
            stop();
        }
        let documents = command.get_array("documents").unwrap();
        doc! { "ok": 1, "n": i32::try_from(documents.into_iter().count()).unwrap() }
    });
    let run = session.await.run(run).await.unwrap();
    let mut events = timeout(PATIENCE, rest_of(run)).await.unwrap();
    let Some(RunEvent::Finished(outcome)) = events.pop() else {
        panic!("{events:?}");
    };
    let done = events.into_iter().find_map(|event| {
        if let RunEvent::OperationDone { affected, .. } = event {
            return affected;
        }
        None
    });
    Stopped {
        inserts: inserts.load(Ordering::Relaxed),
        affected: done,
        outcome: outcome.map(|_| ()),
    }
}

fn four_commands() -> RunRequest {
    let source = "const text = 'x'.repeat(1_000_000);
        db.carts.insertMany(Array.from({ length: 60 }, (_, _id) => ({ _id, text })))";
    request(source, Arc::new(Allowing::default()))
}

#[tokio::test]
async fn a_write_that_is_cancelled_sends_no_more_and_tells_what_it_wrote() {
    let run = four_commands();
    let cancel = run.cancel.clone();
    let stopped = stopped_in((2, move || cancel.cancel()), run).await;
    assert_eq!(stopped.inserts, 2);
    assert_eq!(stopped.affected, Some(30));
    assert_eq!(stopped.outcome, Err(EngineError::Cancelled));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_is_out_of_time_sends_no_more() {
    let time = Duration::from_secs(2);
    let run = four_commands();
    let limits = Limits { time, ..run.limits };
    let slow = || block_in_place(|| std::thread::sleep(Duration::from_secs(4)));
    let stopped = stopped_in((2, slow), RunRequest { limits, ..run }).await;
    // A busy machine may not even get to the second in time
    assert!(stopped.inserts <= 2, "{}", stopped.inserts);
    assert_eq!(stopped.outcome, Err(EngineError::TimedOut(time)));
}
