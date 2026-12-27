mod routing;

use std::sync::Arc;

use datawicket_core::{connection::Environment, engine::Matched, operation::Risk, value::Value};
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{ChangeEnding, Counted, DenyReason, OperationPreview, Outcome};
use serde_json::json;
use testcontainers::{GenericImage, ImageExt, core::IntoContainerPort};

use tokio::time::timeout;

use super::app::{App, PASSWORD, SOON, Server, USER, endings};

const PORT: u16 = 5432;
const MEMORY_BYTES: i64 = 256 * 1024 * 1024;

const COUNT: &str = "select count(*), current_setting('transaction_read_only') from orders";

/// Fails with a division by zero while no rows are fetched, which is how the engine reads.
const ROWS_ARE_READ: &str = "select 1 / count(*) from pg_stat_activity
    where state = 'active' and query like 'fetch %'";

async fn each_ending_belongs_to_its_own_statement(app: &App) {
    let source = "insert into orders values (8), (9); select 1; delete from orders where id = 8;
        update orders set sent = true where id > 100; delete from orders where id = 9";
    let (_, result) = app.approved(source).await;
    let done = |affected| ChangeEnding::Done {
        affected: Some(affected),
    };
    let expected = [done(2), done(1), done(0), done(1)];
    assert_eq!(endings(&result.changes.listed), expected);
}

async fn an_agent_is_helped_with_names(app: &App) {
    let shop = json!({ "connection": "shop" });
    let objects = app.calls(("list_objects", shop)).await;
    assert_eq!(objects["objects"][0]["name"], "public.orders");
    let orders = json!({ "connection": "shop", "object": "orders" });
    let detail = app.calls(("describe_object", orders)).await;
    assert_eq!(detail["fields"][1]["name"], "sent");
    assert_eq!(detail["fields"][1]["types"], json!(["boolean"]));
    for (query, column, meant) in [
        ("select id,\n o.snt from orders o", 2, "sent"),
        ("select 1 from\npublic.ordrs", 1, "public.orders"),
    ] {
        let run = json!({ "connection": "shop", "query": query, "reason": "to test" });
        let failed = app.calls(("run_query", run)).await;
        assert_eq!(failed["error"]["line"], 2);
        assert_eq!(failed["error"]["column"], column);
        assert_eq!(failed["did_you_mean"], meant);
    }
}

async fn postgres(version: &str) -> Server {
    let image = GenericImage::new("postgres", version)
        .with_exposed_port(PORT.tcp())
        .with_env_var("POSTGRES_USER", USER)
        .with_env_var("POSTGRES_PASSWORD", PASSWORD);
    let server = Server::start((image, PORT, MEMORY_BYTES)).await;
    // The server that runs the init scripts does not listen on TCP.
    let ready = ["pg_isready", "-h", "127.0.0.1", "-U", USER];
    server.until_it_runs(&ready).await;
    server
}

async fn an_agent_works_with_postgres(version: &str) {
    let server = postgres(version).await;
    let table = "create table orders as select id, false as sent from generate_series(1, 7) id";
    let made = ["psql", "-U", USER, "-c", table];
    assert!(server.run(&made).await);
    let engine = Arc::new(PostgresEngine::default());
    let app = App::new((engine, &server, Environment::Staging)).await;

    let is_read_only = Value::Text("on".to_owned());
    let counted = |orders| [[Value::Int64(orders), is_read_only.clone()]];
    assert_eq!(app.done(COUNT).await.sets[0].rows, counted(7));

    let (question, result) = app.approved("delete from orders where id < 4").await;
    assert_eq!(question.risk, Risk::Change);
    let OperationPreview::Ready(Counted { preview, .. }) = &question.operations[0].preview else {
        panic!("not counted: {question:?}")
    };
    assert_eq!(preview.matched, Matched::Exact(3));
    let affected = Some(3);
    let ending = ChangeEnding::Done { affected };
    assert_eq!(result.changes.listed[0].ending, ending);
    assert_eq!(app.done(COUNT).await.sets[0].rows, counted(4));

    an_agent_is_helped_with_names(&app).await;
    each_ending_belongs_to_its_own_statement(&app).await;

    // A transaction that is left open does not wait for the agent's next request.
    app.approved("begin; delete from orders where id = 4").await;
    app.done(COUNT).await;
    app.approved("commit").await;
    assert_eq!(app.done(COUNT).await.sets[0].rows, counted(4));

    let endless = "select count(*) from generate_series(1, 100000000000) id";
    let reads = ["psql", "-U", USER, "-c", ROWS_ARE_READ];
    let removed = async {
        server.until_it_runs(&reads).await;
        app.remove_agent().await;
    };
    let (outcome, ()) = tokio::join!(app.submit(endless), removed);
    let reason = DenyReason::AgentRemoved;
    assert!(matches!(outcome, Outcome::Denied { reason: why, .. } if why == reason));
    let ended = async { while server.run(&reads).await {} };
    timeout(SOON, ended).await.unwrap();
    app.shut_down().await;
}

#[tokio::test]
async fn an_agent_works_with_postgres_14() {
    an_agent_works_with_postgres("14").await;
}

#[tokio::test]
async fn an_agent_works_with_postgres_18() {
    an_agent_works_with_postgres("18").await;
}
