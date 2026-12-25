use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    operation::{Operation, Risk},
};
use serde_json::json;

use super::{
    console::Console,
    on_each_version,
    server::{Server, USER},
};

on_each_version!(
    labels,
    one_label_for_each_statement,
    summaries,
    summaries_of_changes_with_a_choice,
    types_named_in_text,
    a_long_script,
);

pub const SCHEMA: &str = include_str!("labels.sql");
/// Every labelling bug adds a row.
const LABELS: &str = include_str!("labels.txt");

async fn labels(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    let rows = LABELS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let mut wrong = vec![];
    for row in rows {
        let source = row.splitn(3, '|').nth(2).unwrap().trim();
        let operations = console.session.prepare(source).await.unwrap().operations;
        let labelled: Vec<_> = operations.iter().map(as_row).collect();
        if labelled != [row.trim_end_matches(source)] {
            wrong.push(format!("{row}\n  got {}", labelled.join("\n")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

async fn one_label_for_each_statement(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    let source = "select ';' -- ; drop table orders\n; /* ; */ delete from orders;; select 1";
    let operations = console.session.prepare(source).await.unwrap().operations;
    let labels: Vec<_> = operations.iter().map(as_row).collect();
    assert_eq!(
        labels,
        [
            "read | | ",
            "high no_filter | public.orders | ",
            "read | | "
        ]
    );
    // The gate is asked about these exact pieces of the source.
    for operation in &operations {
        assert!(source.contains(&operation.source));
    }
    assert!(operations[1].source.ends_with("delete from orders"));
}

async fn summaries(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    for (source, summary) in [
        ("select * from orders", "select from orders"),
        ("select * from public.orders", "select from public.orders"),
        ("update orders set total = 0", "update orders"),
        ("update public.orders set total = 0", "update public.orders"),
        ("drop table public.orders", "drop table public.orders"),
        (
            "drop index orders_status_idx",
            "drop index orders_status_idx",
        ),
        (
            "with a as (delete from orders) select evil()",
            "delete from orders, call evil",
        ),
        ("select pg_sleep(1)", "call pg_sleep"),
        ("explain analyze delete from orders", "delete from orders"),
        ("select from where", "run SQL that DataWicket cannot read"),
        (
            "copy orders to program 'cat'",
            "run a program on the server",
        ),
        ("set role reader", "set role"),
        (
            "insert into \"a\nb\" default values",
            "insert into \"a\\nb\"",
        ),
    ] {
        let prepared = console.session.prepare(source).await.unwrap();
        assert_eq!(prepared.operations[0].summary, summary, "{source}");
    }
}

async fn summaries_of_changes_with_a_choice(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    for (source, summary) in [
        (
            "insert into orders (id) values (1) on conflict do nothing",
            "insert into orders",
        ),
        (
            "insert into orders (id) values (1) on conflict (id) do update set total = 1",
            "insert or update in orders",
        ),
        (
            "merge into orders using orders as o on false when matched then do nothing",
            "merge into orders",
        ),
        (
            "merge into orders using orders as o on orders.id = o.id
            when matched and o.id = 1 then delete
            when matched then update set total = 1
            when not matched then insert (id) values (1)",
            "insert or update or delete in orders",
        ),
        (
            "merge into orders using orders as o on orders.id = o.id when matched then delete",
            "delete from orders",
        ),
    ] {
        let prepared = console.session.prepare(source).await.unwrap();
        assert_eq!(prepared.operations[0].summary, summary, "{source}");
    }
}

/// Not in the table, because Postgres 14 does not have these functions.
async fn types_named_in_text(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    for source in [
        "select pg_input_is_valid('1', 'checked')",
        "select * from pg_input_error_info('1', 'checked')",
    ] {
        assert_eq!(console.label(source).await.risk, Risk::High, "{source}");
    }
}

/// Asking the server about one statement at a time would take longer than there is.
async fn a_long_script(server: Server) {
    let console = Console::open(&server).await;
    let sources: Vec<_> = (0..10_000)
        .map(|number| match number % 1_000 {
            7 => format!("select pg_sleep({number})"),
            _ => format!("select abs({number})"),
        })
        .collect();
    let prepared = console.session.prepare(&sources.join(";")).await.unwrap();
    assert_eq!(prepared.operations.len(), sources.len());
    for (operation, source) in prepared.operations.iter().zip(&sources) {
        assert_eq!(operation.source, *source);
        let calls_sleep = source.contains("sleep");
        assert_eq!(operation.risk == Risk::High, calls_sleep, "{source}");
    }
}

fn as_row(operation: &Operation) -> String {
    let label = [json!(operation.risk)]
        .into_iter()
        .chain(operation.traits.iter().map(|reason| json!(reason)));
    let label: Vec<_> = label
        .filter_map(|word| word.as_str().map(str::to_owned))
        .collect();
    let objects: Vec<_> = operation.objects.iter().map(object).collect();
    format!("{} | {} | ", label.join(" "), objects.join(" ")).replace("|  |", "| |")
}

/// `view:public.open_orders`. Tables have no prefix, and only another database is named.
fn object(object: &ObjectRef) -> String {
    let path = match object.path.as_slice() {
        [database, path @ ..] if database == USER && !path.is_empty() => path.join("."),
        path => path.join("/"),
    };
    if object.kind == ObjectKind::Table {
        return path;
    }
    format!("{}:{path}", json!(object.kind).as_str().unwrap())
}
