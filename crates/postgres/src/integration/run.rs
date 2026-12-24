use std::{num::NonZeroU64, sync::Arc, time::Duration};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Gate, Limits, Refusal, RunRequest},
    operation::Operation,
    value::Value,
};

use super::{console::Console, on_each_version, server::Server};

on_each_version!(
    row_limit,
    byte_limit,
    limits_do_not_hide_errors,
    gate,
    another_database_is_refused,
    transactions,
    a_setting_is_not_a_transaction,
);

impl Console {
    fn limited(&self, source: &str, limits: (u64, Option<u64>)) -> RunRequest {
        RunRequest {
            limits: Limits {
                rows: NonZeroU64::new(limits.0).unwrap(),
                bytes: limits.1.map(|bytes| NonZeroU64::new(bytes).unwrap()),
                time: Duration::from_secs(30),
            },
            ..self.request(source)
        }
    }
}

async fn row_limit(server: Server) {
    let console = Console::open(&server).await;
    let numbers = "select generate_series(1, 1200)";
    for (source, limit, returned, truncated) in [
        (numbers, 1199, 1199, true),
        (numbers, 1200, 1200, false),
        (numbers, 5000, 1200, false),
        ("select generate_series(1, 500)", 500, 500, false),
        ("select 1 where false", 1, 0, false),
        ("select 1; select 2; select 3", 2, 2, true),
        ("select 1; select 2", 2, 2, false),
    ] {
        let outcome = console
            .run_request(console.limited(source, (limit, None)))
            .await;
        let summary = outcome.result.unwrap();
        assert_eq!(
            (summary.returned, summary.truncated),
            (returned, truncated),
            "{source}"
        );
        assert_eq!(u64::try_from(outcome.rows.len()).unwrap(), returned);
    }
    let last = console
        .run_request(console.limited(numbers, (1199, None)))
        .await;
    assert_eq!(last.rows.last(), Some(&vec![Value::Int32(1199)]));

    console.setup("create table orders (id int)").await;
    let insert = "insert into orders select generate_series(1, 10) returning id";
    let outcome = console
        .run_request(console.limited(insert, (3, None)))
        .await;
    assert!(outcome.result.unwrap().truncated);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int64(10)
    );
}

async fn byte_limit(server: Server) {
    let console = Console::open(&server).await;
    let hundred_each = "select repeat('x', 100) from generate_series(1, 10)";
    for (bytes, returned, truncated) in [(1000, 10, false), (999, 9, true), (99, 0, true)] {
        let request = console.limited(hundred_each, (1_000, Some(bytes)));
        let summary = console.run_request(request).await.result.unwrap();
        assert_eq!((summary.returned, summary.truncated), (returned, truncated));
    }
}

async fn limits_do_not_hide_errors(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table orders (id int)").await;
    console
        .setup(
            "create function add_order(id int) returns int language sql as
             'insert into orders values (id) returning 1 / (100 - id)'",
        )
        .await;
    let source = "select add_order(id) from generate_series(1, 200) id";
    let outcome = console
        .run_request(console.limited(source, (1_000, Some(5))))
        .await;
    assert_eq!(outcome.code(), "22012");
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int64(0)
    );
}

struct RefuseDeletes;

#[async_trait]
impl Gate for RefuseDeletes {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        match operation.source.contains("delete") {
            true => Err(Refusal::Denied),
            false => Ok(()),
        }
    }
}

async fn gate(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); insert into orders values (1)")
        .await;
    let request = RunRequest {
        gate: Arc::new(RefuseDeletes),
        ..console.request("insert into orders values (2); delete from orders; drop table orders")
    };
    let outcome = console.run_request(request).await;
    assert_eq!(outcome.result, Err(EngineError::Refused(Refusal::Denied)));
    assert_eq!(outcome.started, 1);
    assert_eq!(outcome.affected, [Some(1)]);
    assert_eq!(
        console.value("select count(*) from orders").await,
        Value::Int64(2)
    );
}

async fn another_database_is_refused(server: Server) {
    let console = Console::open(&server).await;
    let request = RunRequest {
        database: Some("other".to_owned()),
        ..console.request("select 1")
    };
    let refused = console.session.run(request).await.err();
    assert!(matches!(refused, Some(EngineError::Unsupported(_))));
}

async fn transactions(server: Server) {
    let console = Console::open(&server).await;
    let other = console.other_tab();
    let count = "select count(*) from orders";
    console
        .setup("create table orders (id int); vacuum orders")
        .await;

    console
        .setup("begin; insert into orders values (1) returning id")
        .await;
    assert_eq!(console.value(count).await, Value::Int64(1));
    assert_eq!(other.value(count).await, Value::Int64(0));
    console.setup("commit").await;
    assert_eq!(other.value(count).await, Value::Int64(1));

    console.setup("begin; delete from orders").await;
    assert_eq!(console.run("select 1 / 0").await.code(), "22012");
    assert_eq!(console.run("select 1").await.code(), "25P02");
    console.setup("rollback").await;
    assert_eq!(console.value(count).await, Value::Int64(1));

    console.setup("begin; delete from orders").await;
    console.session.close_tab(console.tab).await;
    assert_eq!(console.value(count).await, Value::Int64(1));
}

async fn a_setting_is_not_a_transaction(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table orders (id int); set datawicket.transaction = 'open';
             insert into orders values (1) returning id",
        )
        .await;
    assert_eq!(
        console
            .other_tab()
            .value("select count(*) from orders")
            .await,
        Value::Int64(1)
    );
}
