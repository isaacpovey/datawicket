//! What a script would send, seen from the gate. The server here only knows which collections are
//! views.

mod cursors;
mod database;
mod ending;
mod results;
mod risk;
mod routing;
mod script_object;
mod sent;
mod shown;
mod views;

use std::{
    collections::BTreeSet,
    num::NonZeroU64,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{TabId, Target},
    engine::{
        Engine, EngineError, Gate, Limits, PrepareRequest, Prepared, Refusal, RunEvent, RunRequest,
        Session,
    },
    operation::{
        Operation,
        Risk::{Change, High, Read},
        Trait::NotUnderstood,
    },
};
use datawicket_mongo::MongoEngine;
use mongodb::bson::{Document, RawDocument};
use tokio_util::sync::CancellationToken;

use crate::{
    hostile_server::{Answer, documents, listening, name_of},
    support::{direct, request as connection_request, target},
};

/// Remembers what it is asked, and refuses it.
#[derive(Default)]
struct Refusing(Mutex<Vec<Operation>>);

#[async_trait]
impl Gate for Refusing {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.0.lock().unwrap().push(operation.clone());
        Err(Refusal::Denied)
    }
}

/// Remembers the sources it is asked about, and lets them through.
#[derive(Default)]
pub struct Allowing(Mutex<Vec<String>>);

#[async_trait]
impl Gate for Allowing {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.0.lock().unwrap().push(operation.source.clone());
        Ok(())
    }
}

struct Attempt {
    asked: Vec<Operation>,
    outcome: Result<(), EngineError>,
}

fn only_plain_collections(command: &RawDocument) -> Document {
    match name_of(command) {
        "listCollections" => documents(vec![]),
        name => panic!("sent {name}"),
    }
}

async fn on_server<A: Into<Answer>>(
    answers: impl Fn(&RawDocument) -> A + Send + Sync + 'static,
) -> Arc<dyn Session> {
    let target = Target {
        database: Some("shop".to_owned()),
        ..target(vec![listening(answers).await])
    };
    let engine = MongoEngine::default();
    engine
        .connect(connection_request(direct(target)))
        .await
        .unwrap()
}

async fn attempt(source: &str) -> Attempt {
    attempt_on(&*on_server(only_plain_collections).await, source).await
}

async fn first_guess(session: &dyn Session, source: &str) -> Prepared {
    let place = None;
    let request = PrepareRequest { source, place };
    session.prepare(request).await.unwrap()
}

fn request(source: &str, gate: Arc<dyn Gate>) -> RunRequest {
    RunRequest {
        tab: TabId::generate(),
        source: source.to_owned(),
        database: None,
        schema: None,
        on: None,
        limits: Limits {
            rows: NonZeroU64::new(500).unwrap(),
            bytes: None,
            time: Duration::from_secs(20),
        },
        read_only: false,
        gate,
        cancel: CancellationToken::new(),
    }
}

async fn attempt_on(session: &dyn Session, source: &str) -> Attempt {
    let gate = Arc::new(Refusing::default());
    let mut run = session.run(request(source, gate.clone())).await.unwrap();
    let mut outcome = None;
    while let Some(event) = run.events.recv().await {
        if let RunEvent::Finished(result) = event {
            outcome = Some(result.map(|_| ()));
        }
    }
    let asked = std::mem::take(&mut *gate.0.lock().unwrap());
    Attempt {
        asked,
        outcome: outcome.unwrap(),
    }
}

/// The one operation the script asks for. The gate stops it there.
async fn asked(source: &str) -> Operation {
    let Attempt { asked, outcome } = attempt(source).await;
    let refused = Err(EngineError::Refused(Refusal::Denied));
    assert_eq!(outcome, refused, "{source}");
    assert_eq!(asked.len(), 1, "{source}");
    asked.into_iter().next().unwrap()
}

fn collection(database: &str, name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Collection,
        path: vec![database.to_owned(), name.to_owned()],
    }
}

#[tokio::test]
async fn an_operation_names_everything_it_touches() {
    let copy = "{ into: { db: 'other', coll: 'copy' }, whenMatched: 'replace' }";
    let cases = [
        ("db.carts.findOne()".to_owned(), vec![("shop", "carts")]),
        ("db.fs.files.findOne()".to_owned(), vec![("shop", "fs.files")]),
        (
            "db.getSiblingDB('other').getCollection('odd name').findOne()".to_owned(),
            vec![("other", "odd name")],
        ),
        (
            format!("db.carts.aggregate([{{ $merge: {copy} }}])"),
            vec![("shop", "carts"), ("other", "copy")],
        ),
        (
            "db.carts.aggregate([{ $out: { db: 'other', coll: 'copy' } }])".to_owned(),
            vec![("shop", "carts"), ("other", "copy")],
        ),
        (
            "db.carts.aggregate([{ $unionWith: 'a' }, { $facet: { x: [{ $graphLookup: { from: 'b' } }] } }])".to_owned(),
            vec![("shop", "carts"), ("shop", "a"), ("shop", "b")],
        ),
        (
            "db.carts.renameCollection('old')".to_owned(),
            vec![("shop", "carts"), ("shop", "old")],
        ),
    ];
    for (source, expected) in cases {
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(database, name)| collection(database, name))
            .collect();
        assert_eq!(asked(&source).await.objects, expected, "{source}");
    }
    let database = ObjectRef {
        kind: ObjectKind::Database,
        path: vec!["other".to_owned()],
    };
    let dropped = asked("db.getSiblingDB('other').dropDatabase()").await;
    assert_eq!(dropped.objects, [database]);
}

#[tokio::test]
async fn the_source_reads_like_the_script() {
    let cases = [
        (
            "db.carts.find({ a: ObjectId('64b1f09a7c3d5e001f8822e7') }, { b: 1 }).sort({ c: -1 }).limit(5).toArray()",
            "find carts",
            "db.getCollection(\"carts\").find({ a: ObjectId(\"64b1f09a7c3d5e001f8822e7\") }, { b: 1 }).sort({ c: -1 }).limit(5)",
        ),
        (
            "db.getSiblingDB('other').a.updateOne({ d: ISODate('2026-12-01') }, { $set: { n: Double(5), l: NumberLong('7') } })",
            "updateOne a",
            "db.getSiblingDB(\"other\").getCollection(\"a\").updateOne({ d: ISODate(\"2026-12-01T00:00:00Z\") }, { $set: { n: Double(5.0), l: NumberLong(\"7\") } })",
        ),
        (
            "db.carts.aggregate([{ $merge: { into: { db: 'other', coll: 'copy' } } }])",
            "aggregate carts",
            "db.getCollection(\"carts\").aggregate([{ $merge: { into: { db: \"other\", coll: \"copy\" } } }])",
        ),
        (
            "db.dropDatabase()",
            "dropDatabase shop",
            "db.dropDatabase()",
        ),
        (
            "db.carts.find({ a: /x\\/y/i }).count()",
            "count carts",
            "db.getCollection(\"carts\").find({ a: BSONRegExp(\"x\\\\/y\", \"i\") }).count()",
        ),
        (
            "db.carts.findOne({ a: [BinData(0, 'AAEC'), BinData(5, 'AAEC'), new BinData(128, '')] })",
            "findOne carts",
            "db.getCollection(\"carts\").findOne({ a: [BinData(0, \"AAEC\"), BinData(5, \"AAEC\"), BinData(128, \"\")] })",
        ),
    ];
    for (source, summary, text) in cases {
        let operation = asked(source).await;
        assert_eq!(
            (operation.summary.as_str(), operation.source.as_str()),
            (summary, text)
        );
    }
}

/// Mistakes that must not reach the gate, let alone the server.
const BAD_CALLS: &[&str] = &[
    // An undefined value could turn a narrow filter into one that matches everything
    "const missing = {}; db.users.deleteMany({ _id: missing.id })",
    "const missing = {}; db.users.deleteMany(missing.filter)",
    "const missing = {}; db.users.find({ a: 1 }, {}, { limit: missing.limit })",
    "const name = {}.name; db.users.updateOne({ a: 1 }, { $set: { a: 1 } }, { [name]: true })",
    "db.users.deleteMany()",
    "db.users.deleteMany(null)",
    "db.users.deleteMany('64b1f09a7c3d5e001f8822e7')",
    "db.users.deleteMany([])",
    "db.users.countDocuments(null)",
    "db.users.deleteMany({ a: 1 }, { limit: 1 })",
    "db.users.deleteOne({ a: 1 }, {}, {})",
    "db.users.updateOne({ a: 1 }, { a: 2 })",
    "db.users.updateOne({ a: 1 }, { $set: { a: 1 }, b: 2 })",
    "db.users.updateOne({ a: 1 }, {})",
    "db.users.updateOne({ a: 1 }, [])",
    "db.users.updateMany({ a: 1 })",
    "db.users.updateMany({ a: 1 }, { $set: { b: 1 } }, { multi: false })",
    "db.users.replaceOne({ a: 1 }, { $set: { a: 1 } })",
    "db.users.findOneAndUpdate({ a: 1 }, { $set: { a: 1 } }, { returnDocument: 'later' })",
    "db.users.findOneAndReplace({ a: 1 }, { a: 1 }, { arrayFilters: [] })",
    "db.users.insertMany([])",
    "db.users.insertMany([{ a: 1 }, 5])",
    "db.users.insertMany([{ a: 1 }], { ordered: 'no' })",
    "db.users.bulkWrite([{ dropDatabase: {} }])",
    "db.users.bulkWrite([{ deleteMany: { a: 1 } }])",
    "db.users.bulkWrite([{ deleteMany: { filter: {}, limit: 1 } }])",
    "db.users.bulkWrite([{ deleteOne: { filter: {} }, deleteMany: { filter: {} } }])",
    "db.users.find({ a: 1 }, {}, { filter: {} })",
    "db.users.aggregate([], { cursor: { batchSize: 2, unknown: true } })",
    "db.users.aggregate([], { cursor: 2 })",
    "db.users.find().limit(-1)",
    "db.users.find().sort('a')",
    "db.users.find({ a: /x/g }).next()",
    "db.users.find({ a: 1 }).project()",
    "db.users.find({}, {}, { comment: 'mine' }).next()",
    "db.users.insertOne({ a: 1 }, { writeConcern: { w: 0 } })",
    "db.runCommand({ insert: 'users', documents: [{}], writeConcern: { w: 0.0 } })",
    "db.runCommand({ ping: 1, comment: 'mine' })",
    "db.runCommand({ ping: 1, $db: 'admin' })",
    "db.runCommand({ ping: 1, lsid: {} })",
    "db.runCommand({ commitTransaction: 1, txnNumber: 1, autocommit: false })",
    "db.runCommand(5)",
    "db.getCollection('').findOne()",
    // With the database and a dot, one byte too long
    "db.getCollection('x'.repeat(251)).findOne()",
    "db.getCollection('é'.repeat(126)).findOne()",
    "let long = db.a; for (let i = 0; i < 30; i++) long = long.getCollection('123456789')",
    "db.getSiblingDB('x'.repeat(65)).a.findOne()",
    "db.getCollection('$cmd').findOne({ dropDatabase: 1 })",
    "db.getSiblingDB('admin.$cmd').x.findOne()",
    "db.getSiblingDB('')",
    "db.getSiblingDB('x'.repeat(65))",
    "db.users.dropIndex('*')",
    "db.users.createIndex({ a: 1 }, { uniq: true })",
    "db.createCollection('x', { cappd: true })",
    "db.users.remove({ a: 1 })",
    "db.users.save({ a: 1 })",
    "db.users.watch()",
    "db.currentOp()",
    "ISODate('yesterday')",
    "Timestamp(1)",
];

#[tokio::test]
async fn bad_calls_ask_for_nothing() {
    for source in BAD_CALLS {
        let Attempt { asked, outcome } = attempt(source).await;
        assert_eq!(asked, [], "{source}");
        assert!(
            matches!(outcome, Err(EngineError::Query { .. })),
            "{source}: {outcome:?}"
        );
    }
}

/// A chain asks for nothing until somebody reads it.
#[tokio::test]
async fn a_cursor_waits_until_it_is_read() {
    let source = "const carts = db.carts.find().sort({ a: 1 }); 1";
    let Attempt { asked, outcome } = attempt(source).await;
    assert_eq!((asked, outcome), (vec![], Ok(())));
}

/// Like mongosh does, because its result is not in the cursor.
#[tokio::test]
async fn an_aggregate_that_writes_does_not_wait() {
    for source in [
        "db.carts.aggregate([{ $out: 'copy' }]); 1",
        "db.carts.aggregate([{ $merge: 'copy' }]); 1",
        "db.aggregate([{ $documents: [{ a: 1 }] }, { $merge: 'copy' }]); 1",
    ] {
        asked(source).await;
    }
}

/// A refusal is not an error that the script could catch and go on from.
#[tokio::test]
async fn a_script_cannot_catch_a_refusal() {
    let source = "try { db.a.drop() } catch { db.b.drop() } finally { db.c.drop() }";
    assert_eq!(asked(source).await.summary, "drop a");
}

#[tokio::test]
async fn a_script_gets_a_guess_before_it_runs() {
    let session = on_server(only_plain_collections).await;
    let not_understood = BTreeSet::from([NotUnderstood]);
    let cases = [
        ("db.carts.find({ a: 1 })", Read, BTreeSet::new()),
        ("db.carts.insertOne({ a: 1 })", Change, BTreeSet::new()),
        (
            "db.carts.aggregate([{ $merge: 'x' }])",
            Change,
            BTreeSet::new(),
        ),
        ("db.carts.find({ $where: 'x' })", Change, BTreeSet::new()),
        ("db.carts.aggregate([{ $out: 'x' }])", High, BTreeSet::new()),
        (
            "db.carts.insertOne({}); db.carts.drop()",
            High,
            BTreeSet::new(),
        ),
        ("db.runCommand({ ping: 1 })", High, BTreeSet::new()),
        ("db.carts.mapReduce(a, b)", High, BTreeSet::new()),
        ("db.carts['dr' + 'op']()", High, not_understood.clone()),
        ("db.carts['\\x64rop']()", High, not_understood),
    ];
    for (source, risk, traits) in cases {
        let guess = first_guess(&*session, source).await;
        assert!(!guess.complete);
        let operation = &guess.operations[0];
        assert_eq!(
            (operation.risk, &operation.traits),
            (risk, &traits),
            "{source}"
        );
        assert_eq!(operation.source, source);
    }
}

#[tokio::test]
async fn a_guess_names_the_changes_that_are_written_out() {
    let session = on_server(only_plain_collections).await;
    let source = "
        const old = db.carts.find({ stale: true }).toArray();
        for (const cart of old) db.getCollection('carts').updateOne({ _id: cart._id }, {});
        db.carts.updateOne({}, {});
        db.getSiblingDB('shop')['old carts'].drop();
        old.deleteMany({});
        db.dropDatabase()";
    let guess = first_guess(&*session, source).await;
    let named = guess.operations[1..].iter();
    let named: Vec<_> = named.map(|it| (it.summary.as_str(), it.risk)).collect();
    assert_eq!(
        named,
        [
            ("updateOne carts", Change),
            ("drop \"shop.old carts\"", High),
            ("deleteMany", Change),
            ("dropDatabase", High),
        ]
    );
}

/// Each call holds the text of all calls inside it.
#[tokio::test]
async fn a_guess_does_not_repeat_a_long_script_for_each_change() {
    let session = on_server(only_plain_collections).await;
    let calls = (0..400).map(|index| format!("db.c{index}.insertOne('é', "));
    let source = calls.collect::<String>() + &")".repeat(400);
    let guess = first_guess(&*session, &source).await;
    let named = &guess.operations[1..];
    assert_eq!(named.len(), 400);
    assert!(named.iter().all(|it| it.source.len() <= 1024));

    let long = format!("db.getCollection('{}').drop()", "x".repeat(2000));
    let guess = first_guess(&*session, &long).await;
    assert_eq!(guess.operations[1].summary, "drop");
}

#[tokio::test]
async fn the_longest_name_that_a_server_takes_is_allowed() {
    let longest = "x".repeat(250);
    let found = asked(&format!("db.getCollection('{longest}').findOne()")).await;
    assert_eq!(found.objects, [collection("shop", &longest)]);
}
