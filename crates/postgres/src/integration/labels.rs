use datawicket_core::operation::{Operation, Risk};
use serde_json::json;

use super::{console::Console, on_each_version, server::Server};

on_each_version!(
    labels,
    one_label_for_each_statement,
    summaries,
    types_named_in_text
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
        ("update orders set total = 0", "update orders"),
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

fn as_row(operation: &Operation) -> String {
    let label = [json!(operation.risk)]
        .into_iter()
        .chain(operation.traits.iter().map(|reason| json!(reason)));
    let objects = operation.objects.iter().map(|object| {
        let path = object.path.as_slice();
        path.get(1..)
            .filter(|path| !path.is_empty())
            .unwrap_or(path)
            .join(".")
    });
    let label: Vec<_> = label
        .filter_map(|word| word.as_str().map(str::to_owned))
        .collect();
    let objects: Vec<_> = objects.collect();
    format!("{} | {} | ", label.join(" "), objects.join(" ")).replace("|  |", "| |")
}
