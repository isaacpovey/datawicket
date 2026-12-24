//! Cursors that a script opens with a command of its own.

use std::sync::{Arc, Mutex};

use datawicket_core::engine::{EngineError, RunEvent};
use mongodb::bson::{Document, RawDocument, doc};

use super::{Allowing, on_server, request};
use crate::hostile_server::{documents, name_of};

/// Too large for a number in JavaScript, as those of a real server are.
const FIRST_ID: i64 = 1 << 60;

/// The cursors that the server opened, and those that it was told to close.
#[derive(Default)]
struct Server {
    opened: Vec<i64>,
    closed: Vec<i64>,
    /// The batch size of each `aggregate`.
    asked: Vec<i64>,
}

fn answer(server: &mut Server, command: &RawDocument) -> Document {
    match name_of(command) {
        "find" => {
            let id = FIRST_ID + i64::try_from(server.opened.len()).unwrap();
            server.opened.push(id);
            let batch = [doc! { "a": 1 }];
            doc! { "ok": 1, "cursor": { "id": id, "ns": "shop.carts", "firstBatch": batch } }
        }
        "aggregate" => {
            let cursor = command.get_document("cursor").unwrap();
            let size = cursor.get("batchSize").unwrap().unwrap();
            let size = size.as_i64().or(size.as_i32().map(i64::from));
            server.asked.push(size.unwrap());
            documents(vec![])
        }
        "getMore" => {
            doc! { "ok": 1, "cursor": { "id": 0_i64, "ns": "shop.carts", "nextBatch": [] } }
        }
        "killCursors" => {
            assert_eq!(command.get_str("killCursors").unwrap(), "carts");
            assert_eq!(command.get_str("$db").unwrap(), "shop");
            let ids = command.get_array("cursors").unwrap().into_iter();
            let ids = Vec::from_iter(ids.map(|id| id.unwrap().as_i64().unwrap()));
            server.closed.extend(&ids);
            doc! { "ok": 1, "cursorsKilled": ids }
        }
        _ => documents(vec![]),
    }
}

/// The server as it is when the run says that it is finished.
async fn finish(source: &str) -> (Server, Result<(), EngineError>) {
    let server = Arc::new(Mutex::new(Server::default()));
    let answering = Arc::clone(&server);
    let session = on_server(move |command: &RawDocument| {
        let mut server = answering.lock().unwrap();
        answer(&mut server, command)
    });
    let request = request(source, Arc::new(Allowing::default()));
    let mut run = session.await.run(request).await.unwrap();
    loop {
        if let RunEvent::Finished(outcome) = run.events.recv().await.unwrap() {
            let server = std::mem::take(&mut *server.lock().unwrap());
            return (server, outcome.map(|_| ()));
        }
    }
}

const FIND: &str = "db.runCommand({ find: 'carts', batchSize: 0 })";

#[tokio::test]
async fn cursors_of_commands_are_closed_before_the_end() {
    for source in [
        format!("{FIND}; {FIND}"),
        format!("{FIND}; {FIND}; throw new Error('stop')"),
    ] {
        let (server, _) = finish(&source).await;
        assert_eq!(server.opened.len(), 2);
        assert_eq!(server.closed, server.opened, "{source}");
    }
}

#[tokio::test]
async fn a_cursor_that_was_read_to_the_end_is_not_open() {
    let source = "db.runCommand({ getMore: opened.cursor.id, collection: 'carts' })";
    let (server, outcome) = finish(&format!("const opened = {FIND}; {source}")).await;
    assert_eq!(outcome, Ok(()));
    assert_eq!(server.opened.len(), 1);
    assert_eq!(server.closed.len(), 0);
}

#[tokio::test]
async fn cursors_of_commands_count_as_open() {
    let too_many = [
        format!("for (let i = 0; i < 21; i++) {FIND}"),
        format!("for (let i = 0; i < 20; i++) {FIND}; db.carts.find().next()"),
        format!(
            "const kept = Array.from({{ length: 20 }}, () => db.carts.find());
            kept.forEach((cursor) => cursor.hasNext());
            {FIND}"
        ),
    ];
    for source in too_many {
        let (_, outcome) = finish(&source).await;
        assert!(
            matches!(outcome, Err(EngineError::Query { .. })),
            "{source}"
        );
    }
    let caught = format!("for (let i = 0; i < 30; i++) try {{ {FIND} }} catch {{}}");
    let (server, _) = finish(&caught).await;
    assert_eq!(server.opened.len(), 30);
    // Those without a place at once, and the others at the end
    assert_eq!(server.closed[..10], server.opened[20..]);
    assert_eq!(server.closed[10..], server.opened[..20]);
}

#[tokio::test]
async fn a_closed_cursor_gives_its_place_back() {
    for close in [
        "db.runCommand({ getMore: id, collection: 'carts' })",
        "db.runCommand({ killCursors: 'carts', cursors: [id] })",
    ] {
        let source =
            format!("for (let i = 0; i < 30; i++) {{ const id = {FIND}.cursor.id; {close} }}");
        assert_eq!(finish(&source).await.1, Ok(()), "{close}");
    }
}

/// Each `find` here holds a filter of 1 MB, once as it reads and once as it is sent.
#[tokio::test]
async fn cursors_that_nobody_reads_have_a_limit() {
    let keeping = |cursor: &str| {
        format!(
            "const s = 'x'.repeat(1024 * 1024);
            const kept = Array.from({{ length: 40 }}, () => {cursor}); 1"
        )
    };
    for cursor in [
        "db.carts.find({ s })",
        "db.carts.aggregate([{ $match: { s } }])",
        "db.aggregate([{ $documents: [{ s }] }])",
        "db.carts.find().sort({ [s]: 1 })",
    ] {
        let (_, outcome) = finish(&keeping(cursor)).await;
        assert!(
            matches!(outcome, Err(EngineError::Query { .. })),
            "{cursor}"
        );
    }
    let many = "const kept = Array.from({ length: 20_000 }, () => db.carts.find()); 1";
    let (_, outcome) = finish(many).await;
    assert!(matches!(outcome, Err(EngineError::Query { .. })));
    for cursor in [
        "{ db.carts.find({ s }) }",
        "db.carts.find({ s }).close()",
        "{ const cursor = db.carts.find({ s }); cursor.close(); return cursor }",
        "{ const cursor = db.carts.find({ s }); cursor.toArray(); return cursor }",
    ] {
        assert_eq!(finish(&keeping(cursor)).await.1, Ok(()), "{cursor}");
    }
    let refused = "const s = 'x'.repeat(1024 * 1024);
        const cursor = db.carts.find();
        for (let i = 0; i < 100; i++) try { cursor.limit(s) } catch {}
        db.carts.find({ s }); 1";
    assert_eq!(finish(refused).await.1, Ok(()));
}

#[tokio::test]
async fn a_batch_size_of_the_script_stays() {
    for (source, expected) in [
        ("db.carts.aggregate([])", 501),
        ("db.carts.aggregate([], { cursor: {} })", 501),
        ("db.carts.aggregate([], { cursor: { batchSize: 2 } })", 2),
        ("db.carts.aggregate([]).batchSize(1)", 1),
        (
            "db.carts.aggregate([], { cursor: { batchSize: 2 } }).batchSize(1)",
            1,
        ),
        (
            "db.carts.aggregate([], { cursor: { batchSize: 2 } }).toArray()",
            2,
        ),
    ] {
        let (server, outcome) = finish(source).await;
        assert_eq!(outcome, Ok(()), "{source}");
        assert_eq!(server.asked, [expected], "{source}");
    }
}
