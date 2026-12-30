use datawicket_core::{operation::Risk, value::Value};

use super::{console::Console, on_each_version, server::Server};
use crate::label::table::{LABELS, as_row};

on_each_version!(
    labels,
    in_a_tab_with_odd_settings,
    names_made_by_with,
    names_in_a_module,
    names_in_other_places,
    a_long_script,
);

const SCHEMA: &str = include_str!("labels.sql");
/// Not in the schema: the server has no linked server, no assembly and no function of that name.
const NOT_HERE: [&str; 4] = ["openquery", "reaching", "compiled", "newer"];

/// The table that the tests without a server use too, where the test wrote down what a server
/// would answer.
async fn labels(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    let rows = LABELS.lines();
    let rows = rows.filter(|row| !row.is_empty() && !row.starts_with('#'));
    let mut wrong = vec![];
    for row in rows.filter(|row| !NOT_HERE.iter().any(|name| row.contains(name))) {
        let source = row.splitn(3, '|').nth(2).unwrap().trim();
        let label = row.strip_suffix(source).unwrap().trim_end();
        let source = source.replace("shop..", &format!("{}..", server.database));
        let operations = console.prepare(&source).await.operations;
        let labelled = operations.iter();
        let labelled: Vec<_> = labelled
            .map(|label| as_row((label, &server.database)))
            .collect();
        if labelled != [label] {
            wrong.push(format!("{row}\n  got {}", labelled.join("\n      ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The lookup itself runs in the tab. An answer that such a setting changed must not make a
/// change look like a read.
async fn in_a_tab_with_odd_settings(server: Server) {
    let console = Console::open(&server).await;
    console.setup(SCHEMA).await;
    for setting in [
        "set rowcount 1",
        "set noexec on",
        "set fmtonly on",
        "set parseonly on",
        "set showplan_all on",
        "set showplan_xml on",
        "set statistics xml on",
        "set nocount on",
        "set language French",
        "set ansi_defaults off",
        "set quoted_identifier off",
        "set implicit_transactions on",
        "set transaction isolation level serializable",
        "set textsize 1",
    ] {
        let tab = console.other_tab();
        tab.setup(setting).await;
        let place = datawicket_core::engine::Place {
            tab: tab.tab,
            schema: None,
        };
        let source = "select dbo.tax(1), dbo.evil() from nested";
        let request = datawicket_core::engine::PrepareRequest {
            source,
            place: Some(place),
        };
        if let Ok(prepared) = tab.session.prepare(request).await {
            assert_eq!(prepared.operations[0].risk, Risk::High, "{setting}");
        }
    }
}

/// What the labels take for granted: `with` can hide a table only after it made the name.
async fn names_made_by_with(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create table orders (id int); insert orders values (7)")
        .await;
    for (source, expected) in [
        ("with orders as (select 1 id) select id from orders", 1),
        ("with orders as (select 1 id) select id from .orders", 7),
        (
            "with a as (select id from orders), orders as (select 1 id) select id from a",
            7,
        ),
    ] {
        assert_eq!(
            console.value(source).await,
            Value::Int32(expected),
            "{source}"
        );
    }
}

/// A module in another schema finds names there first, and then in `dbo`.
async fn names_in_a_module(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create schema warehouse;\ngo\ncreate table warehouse.stock (id int);\ngo\ncreate view warehouse.full_stock as select s.* from stock s")
        .await;
    let prepared = console.prepare("select * from warehouse.full_stock").await;
    let operation = &prepared.operations[0];
    assert_eq!(operation.risk, Risk::Read);
    assert!(operation.traits.is_empty());
}

async fn names_in_other_places(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup("create schema warehouse;\ngo\ncreate table warehouse.stock (id int); create table [a.b] (id int)")
        .await;
    for (source, path) in [
        ("select * from warehouse.stock", vec!["warehouse", "stock"]),
        (
            "select * from WAREHOUSE.[STOCK]",
            vec!["warehouse", "stock"],
        ),
        ("select * from [a.b]", vec!["dbo", "a.b"]),
    ] {
        let operation = &console.prepare(source).await.operations[0];
        assert_eq!(operation.objects[0].path[1..], path, "{source}");
    }
    let operation = &console
        .prepare("select * from tempdb.dbo.nowhere")
        .await
        .operations[0];
    assert_eq!(operation.objects[0].path, ["tempdb", "dbo", "nowhere"]);
    let elsewhere = console.prepare("select * from nowhere.dbo.orders").await;
    assert_eq!(elsewhere.operations[0].objects[0].path[0], "nowhere");
}

/// Asking the server about one statement at a time would take longer than there is.
async fn a_long_script(server: Server) {
    let console = Console::open(&server).await;
    let sources: Vec<_> = (0..3_000)
        .map(|number| format!("select {number} from t{}", number % 1_500))
        .collect();
    let prepared = console.prepare(&sources.join(";\n")).await;
    assert_eq!(prepared.operations.len(), sources.len());
}
