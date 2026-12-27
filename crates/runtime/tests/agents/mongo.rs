use std::{sync::Arc, time::Duration};

use datawicket_core::{
    connection::{Environment, TabId},
    engine::{Matched, RunEvent, RunRequest},
    operation::Risk,
};
use datawicket_mongo::MongoEngine;
use datawicket_runtime::{
    AgentFailure, ChangeEnding, ConsoleGate, Extent, OperationPreview, Outcome, PendingApproval,
};
use serde_json::json;
use testcontainers::{GenericImage, ImageExt, core::IntoContainerPort};
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::app::{App, PASSWORD, SOON, Server, USER, endings, limits};

const PORT: u16 = 27017;
const MEMORY_BYTES: i64 = 640 * 1024 * 1024;

/// How many scripts run at once in the whole app.
const MOST_SCRIPTS: usize = 32;

/// The tests of one program share that number.
static SCRIPTS: Mutex<()> = Mutex::const_new(());

/// The person's scripts take the last place that an agent could have had.
async fn a_person_and_an_agent_share_the_scripts(app: &App) {
    let person = app.person().await;
    let mut scripts = vec![];
    for _ in 0..MOST_SCRIPTS {
        let request = RunRequest {
            tab: TabId::generate(),
            // Waits once nobody reads what it prints.
            source: "while (true) print(1)".to_owned(),
            database: None,
            schema: None,
            on: None,
            limits: limits(),
            read_only: true,
            gate: Arc::new(ConsoleGate::ReadOnly),
            cancel: CancellationToken::new(),
        };
        let mut events = person.run(request).await.unwrap().events;
        let first = timeout(SOON, events.recv()).await.unwrap();
        assert!(matches!(first, Some(RunEvent::Print(_))));
        scripts.push(events);
    }
    let outcome = app.submit("print(1)").await;
    let Outcome::Failed { error, changes } = outcome else {
        panic!("not failed: {outcome:?}")
    };
    assert_eq!(error, AgentFailure::Internal);
    assert!(changes.is_empty());

    scripts.clear();
    let runs = async {
        while !matches!(app.submit("print(1)").await, Outcome::Done(_)) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(SOON, runs).await.unwrap();
}

/// Also after one that failed.
async fn each_ending_belongs_to_its_own_command(app: &App) {
    let source = "db.carts.insertMany([{ _id: 5 }, { _id: 6 }]);
        try { db.carts.insertOne({ _id: 5 }) } catch {}
        db.carts.countDocuments();
        db.carts.deleteOne({ _id: 100 });
        db.carts.deleteOne({ _id: 5 });";
    let result = app.done(source).await;
    let done = |affected| ChangeEnding::Done {
        affected: Some(affected),
    };
    let expected = [done(2), ChangeEnding::MayHaveRun, done(0), done(1)];
    assert_eq!(endings(&result.changes.listed), expected);
}

/// How much of the script each entry is, and how many documents it is said to match.
fn shown(question: &PendingApproval) -> Vec<(Extent, Option<Matched>)> {
    let operations = question.operations.iter();
    operations
        .map(|asked| match &asked.preview {
            OperationPreview::Ready(counted) => (asked.extent, Some(counted.preview.matched)),
            OperationPreview::NotCounted => (asked.extent, None),
            OperationPreview::Awaited
            | OperationPreview::OutOfDate(_)
            | OperationPreview::Failed(_) => panic!("neither: {asked:?}"),
        })
        .collect()
}

/// The connection names no database, so counting and changing both have to end up in `test`.
async fn a_script_is_only_counted_when_that_is_true(app: &App) {
    let seed = "db.notes.insertMany([{ a: 1 }, { a: 1 }, { a: 2 }])";
    app.approved(seed).await;

    let (question, result) = app.approved("db.notes.deleteMany({ a: 1 })").await;
    let whole = (Extent::Whole, Some(Matched::Exact(2)));
    assert_eq!(shown(&question), [whole, (Extent::Named, None)]);
    let affected = Some(2);
    let done = [ChangeEnding::Done { affected }];
    assert_eq!(endings(&result.changes.listed), done);

    // What the second one matches depends on the first. Before the run it is nothing.
    let source = "db.notes.updateMany({ a: 2 }, { $set: { a: 3 } });
        db.notes.deleteMany({ a: 3 });";
    let (question, result) = app.approved(source).await;
    let whole = (Extent::Whole, Some(Matched::Unknown));
    let named = (Extent::Named, None);
    assert_eq!(shown(&question), [whole, named, named]);
    let affected = Some(1);
    let done = [ChangeEnding::Done { affected }; 2];
    assert_eq!(endings(&result.changes.listed), done);
}

async fn an_agent_reads_extended_json(app: &App) {
    let id = "new ObjectId('0a0a0a0a0a0a0a0a0a0a0a0a')";
    let query = format!("[{{ _id: {id}, n: NumberDecimal('0.10') }}]");
    let run = json!({ "connection": "shop", "query": query, "reason": "to test" });
    let result = app.calls(("run_query", run)).await;
    let expected = json!([{
        "_id": { "$oid": "0a0a0a0a0a0a0a0a0a0a0a0a" },
        "n": { "$numberDecimal": "0.10" },
    }]);
    assert_eq!(result["values"][0]["value"], expected);
}

async fn a_locked_connection_still_allows_reads(app: &App) {
    app.lock_writes().await;
    let insert = "db.carts.insertOne({ _id: 812 })";
    assert!(matches!(app.submit(insert).await, Outcome::Denied { .. }));
    let count = app
        .done("print(db.carts.countDocuments({ _id: 812 }))")
        .await;
    assert_eq!(count.output, ["0"]);
}

async fn an_agent_works_with_mongo(version: &str) {
    let _alone = SCRIPTS.lock().await;
    let image = GenericImage::new("mongo", version)
        .with_exposed_port(PORT.tcp())
        .with_cmd(["mongod", "--wiredTigerCacheSizeGB", "0.25"])
        .with_env_var("MONGO_INITDB_ROOT_USERNAME", USER)
        .with_env_var("MONGO_INITDB_ROOT_PASSWORD", PASSWORD);
    let server = Server::start((image, PORT, MEMORY_BYTES)).await;
    let sign_in = [
        "-u",
        USER,
        "-p",
        PASSWORD,
        "--authenticationDatabase",
        "admin",
    ];
    let seed = "db.getSiblingDB('test').carts.insertMany([{ _id: 1 }, { _id: 2 }])";
    let seed = ["mongosh", "--host", "127.0.0.1", "--quiet", "--eval", seed];
    server.until_it_runs(&[&seed[..], &sign_in].concat()).await;
    let engine = Arc::new(MongoEngine::default());
    let app = App::new((engine.clone(), &server, Environment::Development)).await;

    let counted = app.done("print(db.carts.countDocuments())").await;
    assert_eq!(counted.output, ["2"]);

    // Changes run on Development. That the filter is empty only shows when it runs.
    let source = "db.carts.insertOne({ _id: 3 });
        db.carts.deleteMany({});
        db.carts.insertOne({ _id: 4 });";
    let outcome = app.submit(source).await;
    let Outcome::StoppedPartWay { changes, needs } = outcome else {
        panic!("not stopped part way: {outcome:?}")
    };
    assert_eq!(needs.risk, Risk::High);
    assert_eq!(changes.listed.len(), 1);
    let affected = Some(1);
    assert_eq!(changes.listed[0].ending, ChangeEnding::Done { affected });

    let (question, _) = app.approved("db.carts.createIndex({ total: 1 })").await;
    assert_eq!(question.risk, Risk::High);
    let indexes = "print(db.carts.getIndexes().length, db.carts.countDocuments())";
    assert_eq!(app.done(indexes).await.output, ["2 3"]);

    an_agent_reads_extended_json(&app).await;
    each_ending_belongs_to_its_own_command(&app).await;
    a_person_and_an_agent_share_the_scripts(&app).await;
    a_locked_connection_still_allows_reads(&app).await;
    app.shut_down().await;

    let careful = App::new((engine, &server, Environment::Staging)).await;
    a_script_is_only_counted_when_that_is_true(&careful).await;
    careful.shut_down().await;
}

#[tokio::test]
async fn an_agent_works_with_mongo_6() {
    an_agent_works_with_mongo("6").await;
}

#[tokio::test]
async fn an_agent_works_with_mongo_8() {
    an_agent_works_with_mongo("8").await;
}
