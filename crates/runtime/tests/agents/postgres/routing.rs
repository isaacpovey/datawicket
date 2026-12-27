//! Different data on each host makes the selected endpoint observable, as with replica lag.

use std::sync::Arc;

use datawicket_core::{
    browse::CountRequest,
    catalog::{ObjectKind, ObjectRef},
    connection::{Environment, ServerConnectionId, TabId},
    engine::{EngineError, Place, PrepareRequest, Refusal, RunEvent, RunRequest, Session},
    value::Value,
};
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::ConsoleGate;
use tokio_util::sync::CancellationToken;

use super::{App, USER, postgres};
use crate::app::limits;

const READ: &str = "select count(*) from orders";

fn query(tab: TabId, source: &str) -> RunRequest {
    RunRequest {
        tab,
        source: source.to_owned(),
        schema: None,
        database: None,
        on: None,
        limits: limits(),
        read_only: false,
        gate: Arc::new(ConsoleGate::Writable),
        cancel: CancellationToken::new(),
    }
}

async fn execute(
    session: &Arc<dyn Session>,
    request: RunRequest,
) -> Result<Vec<Vec<Value>>, EngineError> {
    let mut events = session.run(request).await?.events;
    let mut rows = vec![];
    while let Some(event) = events.recv().await {
        match event {
            RunEvent::Rows(next) => rows.extend(next),
            RunEvent::Finished(result) => return result.map(|_| rows),
            RunEvent::Started { .. }
            | RunEvent::Columns(_)
            | RunEvent::Result { .. }
            | RunEvent::MoreItems(_)
            | RunEvent::Print(_)
            | RunEvent::Notice(_)
            | RunEvent::OperationDone { .. } => {}
        }
    }
    panic!("no end to the run")
}

async fn prepare(session: &Arc<dyn Session>, tab: TabId) -> ServerConnectionId {
    let place = Some(Place { tab, schema: None });
    let request = PrepareRequest {
        source: READ,
        place,
    };
    session.prepare(request).await.unwrap().on.unwrap()
}

async fn tab_routes(app: &App) {
    let tab = TabId::generate();
    let auto = app.person().await;
    let writer = app.writer().await;
    let replica = prepare(&auto, tab).await;
    let primary = prepare(&writer, tab).await;
    assert_ne!(replica, primary);
    let bound = || RunRequest {
        on: Some(replica),
        ..query(tab, READ)
    };
    assert_eq!(execute(&auto, bound()).await.unwrap(), [[Value::Int64(3)]]);
    assert_eq!(
        execute(&writer, bound()).await,
        Err(EngineError::Reconnected)
    );
    assert_eq!(
        execute(&writer, query(tab, READ)).await.unwrap(),
        [[Value::Int64(1)]]
    );

    execute(&auto, query(tab, "begin")).await.unwrap();
    assert_eq!(prepare(&auto, tab).await, primary);
    assert_eq!(
        execute(&auto, query(tab, READ)).await.unwrap(),
        [[Value::Int64(1)]]
    );
    execute(&auto, query(tab, "insert into orders values (4)"))
        .await
        .unwrap();
    assert_eq!(prepare(&auto, tab).await, primary);
    assert_eq!(
        execute(&auto, query(tab, READ)).await.unwrap(),
        [[Value::Int64(2)]]
    );
    let other = TabId::generate();
    assert_eq!(
        execute(&auto, query(other, READ)).await.unwrap(),
        [[Value::Int64(3)]]
    );
    auto.close_tab(other).await;
    execute(&auto, query(tab, "rollback")).await.unwrap();
    assert_eq!(prepare(&auto, tab).await, replica);

    execute(&writer, query(tab, "set application_name = 'shop'"))
        .await
        .unwrap();
    assert_eq!(prepare(&auto, tab).await, primary);
    writer.close_tab(tab).await;
    assert_ne!(prepare(&auto, tab).await, replica);
    auto.close_tab(tab).await;
}

async fn paired(version: &str) {
    let (writer, reader) = tokio::join!(postgres(version), postgres(version));
    for (server, values) in [(&writer, "(1)"), (&reader, "(1),(2),(3)")] {
        let sql =
            format!("create table orders (id int primary key); insert into orders values {values}");
        assert!(server.run(&["psql", "-U", USER, "-c", &sql]).await);
    }
    let locks = "create view queued as select * from orders for update";
    assert!(reader.run(&["psql", "-U", USER, "-c", locks]).await);
    let engine = Arc::new(PostgresEngine::default());
    let app = App::with_reader((engine, &writer, Environment::Staging), Some(&reader)).await;
    tab_routes(&app).await;
    let locks = query(TabId::generate(), "select * from queued");
    assert_eq!(
        execute(&app.person().await, locks).await,
        Err(EngineError::Refused(Refusal::Denied))
    );
    let count = CountRequest {
        object: ObjectRef {
            kind: ObjectKind::Table,
            path: vec![USER.into(), "public".into(), "orders".into()],
        },
        filter: None,
    };
    assert_eq!(app.person().await.count(&count).await.unwrap(), 3);
    assert_eq!(app.writer().await.count(&count).await.unwrap(), 1);
    assert_eq!(app.done(READ).await.sets[0].rows, [[Value::Int64(3)]]);
    let (_, result) = app
        .approved("insert into orders values (4); select count(*) from orders")
        .await;
    assert_eq!(result.sets.last().unwrap().rows, [[Value::Int64(2)]]);
    assert_eq!(app.done(READ).await.sets[0].rows, [[Value::Int64(3)]]);
    assert_eq!(app.writer().await.count(&count).await.unwrap(), 2);
    locked(&app).await;
    app.shut_down().await;
}

async fn locked(app: &App) {
    app.lock_writes().await;
    for session in [app.person().await, app.writer().await] {
        let tab = TabId::generate();
        let read = |source| RunRequest {
            read_only: true,
            gate: Arc::new(ConsoleGate::ReadOnly),
            ..query(tab, source)
        };
        assert_eq!(
            execute(&session, read("begin read write")).await,
            Err(EngineError::Refused(Refusal::Denied))
        );
        assert_eq!(
            execute(
                &session,
                read("select current_setting('transaction_read_only')")
            )
            .await
            .unwrap(),
            [[Value::Text("on".to_owned())]]
        );
        session.close_tab(tab).await;
    }
    let write = "insert into orders values (8)";
    assert!(matches!(
        app.submit(write).await,
        datawicket_runtime::Outcome::Denied { .. }
    ));
    assert_eq!(app.done(READ).await.sets[0].rows, [[Value::Int64(3)]]);
}

#[tokio::test]
async fn paired_postgres_14() {
    paired("14").await;
}

#[tokio::test]
async fn paired_postgres_18() {
    paired("18").await;
}
