//! What a preview may send, and how much time and memory it may take.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    engine::{
        AwsKeys, Credentials, EngineError,
        Matched::{Estimate, Exact, Unknown},
        Refusal,
    },
    operation::Risk,
    value::Value,
};
use secrecy::SecretString;
use tokio_postgres::error::SqlState;

use super::{
    console::{Admits, Console, plain},
    on_each_version,
    server::{PASSWORD, Server},
};

on_each_version!(
    the_gate_sees_every_query,
    a_refused_query_is_not_sent,
    a_time_limit,
    connecting_counts,
    many_values,
    a_statement_too_long_to_read,
    large_rows,
    row_security,
    row_security_of_a_table_in_the_filter,
    many_values_and_a_long_filter,
);

/// Of the whole call.
const TIME_LIMIT: Duration = Duration::from_secs(3);
/// For a busy machine to wake up after the limit. Less than a second, which it once had on top.
const TO_WAKE_UP: Duration = Duration::from_millis(500);

async fn the_gate_sees_every_query(server: Server) {
    let console = Console::with_orders(&server).await;
    let orders = console.operation("select from orders").await.objects;
    assert!(matches!(
        orders.as_slice(),
        [ObjectRef { kind: ObjectKind::Table, path }] if path[1..] == ["public", "orders"]
    ));
    for (source, queries, objects) in [
        ("delete from orders where id = 1", 2, &orders[..]),
        ("update orders set total = 0 where id = 1", 2, &orders),
        ("insert into orders (total) select 1", 1, &orders),
        ("select * from orders", 1, &orders),
        (
            "insert into customers (id) values ((select max(id) from orders))",
            1,
            &orders,
        ),
        // Computing these reads no table.
        ("insert into orders (total) values (1)", 1, &[]),
        ("truncate orders", 0, &[]),
    ] {
        let gate = Admits::first(usize::MAX);
        console.preview_through(source, gate.clone()).await.unwrap();
        let asked = gate.asked();
        assert_eq!(asked.len(), queries, "{source}");
        for operation in asked {
            assert_eq!(operation.risk, Risk::Read, "{source}");
            assert_eq!(operation.objects, objects, "{source}");
            assert_ne!(operation.source, source);
        }
    }
}

/// The last query of each preview fails on the server, so a refusal instead of that error
/// means it was not sent.
async fn a_refused_query_is_not_sent(server: Server) {
    let console = Console::with_orders(&server).await;
    for (source, queries) in [
        ("delete from orders where 1 / (id - id) = 0", 1),
        // Only counting gets as far as row 50.
        ("delete from orders where 1 / (50 - id) is not null", 2),
        ("update orders set total = 1 / 0", 1),
        ("insert into orders (total) values (1 / 0)", 1),
        ("insert into orders (total) select 1 / 0", 1),
    ] {
        let all = Admits::first(queries);
        let failed = console.preview_through(source, all.clone()).await;
        assert!(
            matches!(failed, Err(EngineError::Query { code: Some(code), .. }) if code == SqlState::DIVISION_BY_ZERO.code()),
            "{source}"
        );
        assert_eq!(all.asked().len(), queries, "{source}");

        let refused = console
            .preview_through(source, Admits::first(queries - 1))
            .await;
        assert_eq!(
            refused,
            Err(EngineError::Refused(Refusal::Denied)),
            "{source}"
        );
    }
}

async fn a_time_limit(server: Server) {
    let console = Console::with_orders(&server).await;
    let slow = "(select count(*) from generate_series(1, 100000000000) n)";
    for source in [
        format!("delete from orders where {slow} = id"),
        format!("update orders set total = {slow} where id = 1"),
    ] {
        let operation = console.operation(&source).await;
        let asked = Instant::now();
        let preview = console.preview_of(operation).await.unwrap();
        assert!(asked.elapsed() < TIME_LIMIT + TO_WAKE_UP);
        assert_eq!(preview.matched, Unknown);
    }
    // The first rows come at once, and counting takes too long.
    console
        .setup(
            "create table events (id bigint); insert into events select generate_series(1, 3000)",
        )
        .await;
    let preview = console
        .preview("delete from events where (select count(*) from events a, events b where a.id + b.id > events.id) > 0")
        .await;
    assert_eq!(preview.matched, Unknown);
    assert_eq!(console.matched("delete from orders").await, Exact(100));
}

/// Signs in at once the first time, for the session itself.
struct SlowAfterwards(AtomicUsize);

#[async_trait]
impl Credentials for SlowAfterwards {
    async fn password(&self) -> Result<SecretString, EngineError> {
        if self.0.fetch_add(1, Ordering::SeqCst) > 0 {
            tokio::time::sleep(3 * TIME_LIMIT).await;
        }
        Ok(PASSWORD.into())
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(EngineError::Unsupported("AWS keys".to_owned()))
    }
}

async fn connecting_counts(server: Server) {
    let mut request = plain(&server);
    request.credentials = Arc::new(SlowAfterwards(AtomicUsize::new(0)));
    let console = Console::connect(request).await.unwrap();
    let operation = console
        .operation("delete from pg_class where oid = 1")
        .await;
    let asked = Instant::now();
    let preview = console.preview_of(operation).await.unwrap();
    assert!(asked.elapsed() < TIME_LIMIT + TO_WAKE_UP);
    assert_eq!(preview.matched, Unknown);
}

/// Asking the server about one value at a time would take longer than there is.
async fn many_values(server: Server) {
    const COLUMNS: usize = 100;
    let console = Console::open(&server).await;
    let columns: Vec<_> = (0..COLUMNS)
        .map(|column| format!("c{column} int"))
        .collect();
    console
        .setup(&format!(
            "create table wide ({}); insert into wide default values;
             create function quietly(int) returns int language plpgsql volatile as
             $$ begin perform pg_sleep(60); return $1; end $$",
            columns.join(", ")
        ))
        .await;
    // Every tenth calls something that must not run.
    let value = |column: usize| match column % 10 {
        3 => format!("quietly({column})"),
        _ => format!("abs(-{column})"),
    };
    let values: Vec<_> = (0..COLUMNS).map(value).collect();
    let shown: Vec<_> = (0..COLUMNS)
        .map(|column| match column % 10 {
            3 => Value::Tagged {
                type_name: "expression".to_owned(),
                text: value(column),
            },
            _ => Value::Int32(i32::try_from(column).unwrap()),
        })
        .collect();

    let rows = vec![format!("({})", values.join(", ")); 20];
    let preview = console
        .preview(&format!("insert into wide values {}", rows.join(", ")))
        .await;
    assert_eq!(preview.matched, Exact(20));
    assert_eq!(preview.sample.len(), 20);
    for row in preview.sample {
        assert_eq!(row.after.as_ref(), Some(&shown));
    }

    let assignments = values
        .iter()
        .enumerate()
        .map(|(column, value)| format!("c{column} = {value}"));
    let assignments: Vec<_> = assignments.collect();
    let preview = console
        .preview(&format!("update wide set {}", assignments.join(", ")))
        .await;
    assert_eq!(preview.matched, Exact(1));
    assert_eq!(preview.sample[0].after, Some(shown));
}

async fn a_statement_too_long_to_read(server: Server) {
    let console = Console::with_orders(&server).await;
    let long = "insert into customers (id) values ".to_owned() + &"(1),".repeat(40_000) + "(1)";
    let gate = Admits::first(usize::MAX);
    let preview = console.preview_through(&long, gate.clone()).await.unwrap();
    assert_eq!(preview.matched, Unknown);
    assert_eq!(preview.sample, []);
    assert_eq!(gate.asked(), []);
}

async fn large_rows(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create table documents (id int, body text);
             insert into documents select id, repeat('x', 200000) from generate_series(1, 20) id",
        )
        .await;
    let preview = console.preview("delete from documents").await;
    assert_eq!(preview.matched, Exact(20));
    assert!((1..10).contains(&preview.sample.len()));
}

/// Reading shows rows that the policy for deleting does not let through.
async fn row_security(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create role clerk login password 'correct horse/battery';
             grant all on orders, customers to clerk;
             alter table orders enable row level security;
             create policy see on orders for select using (true);
             create policy remove on orders for delete using (id <= 10);
             create policy add on orders for insert with check (true)",
        )
        .await;
    let mut request = plain(&server);
    request.connection.target.user = Some("clerk".to_owned());
    let clerk = Console::connect(request).await.unwrap();
    for console in [clerk, console] {
        let matched = console.matched("delete from orders").await;
        assert_eq!(matched, Estimate(100));
        let matched = console
            .matched("insert into orders (id) values (200)")
            .await;
        assert_eq!(matched, Estimate(1));
        let matched = console.matched("delete from customers").await;
        assert_eq!(matched, Exact(0));
    }
}

async fn row_security_of_a_table_in_the_filter(server: Server) {
    let console = Console::with_orders(&server).await;
    console
        .setup(
            "create view known as select id from customers;
             create table regions (id int)",
        )
        .await;
    let sources = [
        "delete from orders where customer_id in (select id from customers)",
        "update orders set total = 0 where customer_id in (select id from known)",
    ];
    for source in sources {
        let matched = console.matched(source).await;
        assert!(matches!(matched, Exact(_)), "{source} gave {matched:?}");
    }
    console
        .setup("alter table customers enable row level security")
        .await;
    for source in sources {
        let matched = console.matched(source).await;
        assert!(matches!(matched, Estimate(_)), "{source} gave {matched:?}");
    }
    let matched = console
        .matched("delete from orders where id in (select id from regions)")
        .await;
    assert_eq!(matched, Exact(0));
}

/// A copy of the filter for each value would be millions of nodes.
async fn many_values_and_a_long_filter(server: Server) {
    let console = Console::with_orders(&server).await;
    let columns: Vec<_> = (0..500).map(|column| format!("c{column} int")).collect();
    console
        .setup(&format!(
            "create table wide (id int, {})",
            columns.join(", ")
        ))
        .await;
    let assignments: Vec<_> = (0..500)
        .map(|column| format!("c{column} = {column}"))
        .collect();
    let preview = console
        .preview(&format!(
            "update wide set {} where id in (0{})",
            assignments.join(", "),
            ", 1".repeat(5_000)
        ))
        .await;
    assert_eq!(preview.matched, Exact(0));
}
