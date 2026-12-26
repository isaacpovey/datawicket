//! Which database `db` means.

use std::sync::{Arc, Mutex};

use datawicket_core::{
    connection::TabId,
    engine::{Before, EngineError, Matched, Place, PrepareRequest, PreviewRequest, RunRequest},
    operation::Operation,
};
use mongodb::bson::doc;

use super::{Allowing, Refusing, on_server, only_plain_collections, request};
use crate::hostile_server::{documents, name_of};

async fn operation_on(database: Option<&str>, source: &str) -> Operation {
    let session = on_server(only_plain_collections).await;
    let gate = Arc::new(Refusing::default());
    let request = RunRequest {
        database: database.map(str::to_owned),
        ..request(source, gate.clone())
    };
    let mut run = session.run(request).await.unwrap();
    while run.events.recv().await.is_some() {}
    gate.0.lock().unwrap().remove(0)
}

#[tokio::test]
async fn db_is_the_chosen_database() {
    let source = "db.carts.deleteMany({})";
    for (chosen, expected) in [(None, "shop"), (Some("activity"), "activity")] {
        let operation = operation_on(chosen, source).await;
        assert_eq!(operation.objects[0].path, [expected, "carts"]);
        assert_eq!(
            operation.source,
            r#"db.getCollection("carts").deleteMany({})"#
        );
    }
    let operation = operation_on(
        Some("activity"),
        "db.getSiblingDB('shop').carts.deleteMany({})",
    )
    .await;
    assert_eq!(operation.objects[0].path, ["shop", "carts"]);
    assert_eq!(
        operation.source,
        r#"db.getSiblingDB("shop").getCollection("carts").deleteMany({})"#
    );
}

#[tokio::test]
async fn a_name_no_database_can_have_is_refused() {
    let session = on_server(only_plain_collections).await;
    for name in ["", "a.b", "a$b", &"x".repeat(65)] {
        let request = RunRequest {
            database: Some(name.to_owned()),
            ..request("1", Arc::new(Allowing::default()))
        };
        let refused = session.run(request).await.err();
        assert!(
            matches!(refused, Some(EngineError::Unsupported(_))),
            "{name}"
        );
    }
}

#[tokio::test]
async fn there_is_no_schema_to_choose() {
    let session = on_server(only_plain_collections).await;
    let request = RunRequest {
        schema: Some("public".to_owned()),
        ..request("1", Arc::new(Allowing::default()))
    };
    let refused = session.run(request).await.err();
    assert!(matches!(refused, Some(EngineError::Unsupported(_))));
    let request = PrepareRequest {
        source: "1",
        place: Some(Place {
            tab: TabId::generate(),
            schema: Some("public"),
        }),
    };
    let refused = session.prepare(request).await.err();
    assert!(matches!(refused, Some(EngineError::Unsupported(_))));
}

#[tokio::test]
async fn a_preview_reads_where_the_change_would_run() {
    let asked = Arc::new(Mutex::new(vec![]));
    let asking = Arc::clone(&asked);
    let session = on_server(move |command| {
        let database = command.get_str("$db").unwrap_or_default().to_owned();
        asking
            .lock()
            .unwrap()
            .push((name_of(command).to_owned(), database));
        match name_of(command) {
            "aggregate" => documents(vec![doc! { "_id": 1, "n": 1 }]),
            _ => documents(vec![]),
        }
    })
    .await;
    let request = PreviewRequest {
        operation: operation_on(Some("activity"), "db.carts.deleteMany({})").await,
        database: Some("activity".to_owned()),
        before: Before::OnlyReads,
        gate: Arc::new(Allowing::default()),
    };
    let preview = session.preview(request).await.unwrap();
    assert_eq!(preview.matched, Matched::Exact(1));
    let asked = asked.lock().unwrap();
    let reads = asked
        .iter()
        .filter(|(name, _)| name == "find" || name == "aggregate");
    let databases: Vec<_> = reads.map(|(_, database)| database.as_str()).collect();
    assert_eq!(databases, ["activity", "activity"]);
}
