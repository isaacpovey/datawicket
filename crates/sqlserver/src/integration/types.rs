use std::sync::Arc;

use datawicket_core::{
    edit::{FieldChange, RowChange, RowEdit},
    engine::EditRequest,
    value::Value,
};
use time::macros::{date, datetime, time};
use uuid::uuid;

use super::{
    console::{AllowEverything, Console, table, text},
    on_each_version,
    server::Server,
};

on_each_version!(every_type, newer_types, system_tables);

/// The type, a value as SQL, and what it is here.
type Case = (&'static str, &'static str, Value);

fn decimal(text: &str) -> Value {
    Value::Decimal(text.to_owned())
}

fn tagged((type_name, text): (&str, &str)) -> Value {
    Value::Tagged {
        type_name: type_name.to_owned(),
        text: text.to_owned(),
    }
}

fn numbers_and_text() -> Vec<Case> {
    vec![
        ("bit", "1", Value::Bool(true)),
        ("tinyint", "255", Value::Int32(255)),
        ("smallint", "-32768", Value::Int32(-32_768)),
        ("int", "2147483647", Value::Int32(i32::MAX)),
        ("bigint", "-9223372036854775808", Value::Int64(i64::MIN)),
        ("real", "0.1", Value::Double(0.1)),
        ("float", "0.1", Value::Double(0.1)),
        ("float", "-1.7976931348623157e308", Value::Double(f64::MIN)),
        (
            "decimal(38, 4)",
            "-1234567890123456789012345678901234.5600",
            decimal("-1234567890123456789012345678901234.5600"),
        ),
        ("numeric(5, 0)", "7", decimal("7")),
        (
            "money",
            "-922337203685477.5808",
            decimal("-922337203685477.5808"),
        ),
        ("smallmoney", "214748.3647", decimal("214748.3647")),
        ("char(3)", "'a'", text("a  ")),
        ("varchar(20)", "'it''s '", text("it's ")),
        (
            "varchar(20) collate Latin1_General_CI_AS",
            "'é€'",
            text("é€"),
        ),
        ("varchar(max)", "'a'", text("a")),
        ("nvarchar(20)", "N'é 日本 😀'", text("é 日本 😀")),
        ("nvarchar(20)", "N''", text("")),
        ("nchar(2)", "N'日'", text("日 ")),
        ("nvarchar(max)", "N'日本'", text("日本")),
        ("text", "'a'", text("a")),
        ("ntext", "N'日'", text("日")),
        ("binary(3)", "0x01", Value::Bytes(vec![1, 0, 0])),
        ("varbinary(9)", "0x00ff", Value::Bytes(vec![0, 255])),
        ("varbinary(max)", "0x", Value::Bytes(vec![])),
        ("image", "0x0102", Value::Bytes(vec![1, 2])),
    ]
}

fn times_and_others() -> Vec<Case> {
    vec![
        ("date", "'0001-01-01'", Value::Date(date!(0001 - 01 - 01))),
        (
            "time",
            "'23:59:59.9999999'",
            Value::Time(time!(23:59:59.9999999)),
        ),
        ("time(0)", "'10:00'", Value::Time(time!(10:00))),
        (
            "datetime",
            "'2024-02-29T23:59:59.997'",
            Value::Timestamp(datetime!(2024-02-29 23:59:59.997)),
        ),
        (
            "smalldatetime",
            "'2024-02-29T23:59:00'",
            Value::Timestamp(datetime!(2024-02-29 23:59)),
        ),
        (
            "datetime2",
            "'9999-12-31T23:59:59.9999999'",
            Value::Timestamp(datetime!(9999-12-31 23:59:59.9999999)),
        ),
        (
            "datetime2(3)",
            "'1753-01-01T00:00:00.123'",
            Value::Timestamp(datetime!(1753-01-01 0:00:00.123)),
        ),
        (
            "datetimeoffset",
            "'2024-02-29T23:59:59.1234567-03:30'",
            Value::TimestampTz(datetime!(2024-02-29 23:59:59.1234567 -03:30)),
        ),
        (
            "uniqueidentifier",
            "'6f1c2f7e-0b1d-4b8e-9d5c-0a1b2c3d4e5f'",
            Value::Uuid(uuid!("6f1c2f7e-0b1d-4b8e-9d5c-0a1b2c3d4e5f")),
        ),
        (
            "xml",
            "N'<a b=\"1\">日</a>'",
            tagged(("xml", "<a b=\"1\">日</a>")),
        ),
        ("sysname", "N'orders'", text("orders")),
        ("hierarchyid", "0x58", Value::Bytes(vec![0x58])),
    ]
}

async fn every_type(server: Server) {
    let console = Console::open(&server).await;
    for case in numbers_and_text().into_iter().chain(times_and_others()) {
        check((&server, &console), case).await;
    }
    for (value, expected) in [
        ("cast(5 as sql_variant)", Value::Int32(5)),
        ("cast(null as int)", Value::Null),
        (
            "0x00000000000007d1",
            Value::Bytes(vec![0, 0, 0, 0, 0, 0, 7, 0xd1]),
        ),
    ] {
        assert_eq!(console.value(&format!("select {value}")).await, expected);
    }
}

async fn newer_types(server: Server) {
    let console = Console::open(&server).await;
    if console
        .session
        .server()
        .await
        .unwrap()
        .version
        .starts_with("14.")
    {
        return;
    }
    let json = Value::Json(r#"{"a":[1,"日"]}"#.to_owned());
    let vector = tagged(("vector", "[0.1,-2,3.5]"));
    for case in [
        ("json", r#"N'{"a":[1,"日"]}'"#, json),
        ("vector(3)", "'[0.1, -2, 3.5]'", vector),
    ] {
        check((&server, &console), case).await;
    }
}

/// Reads it, writes it back by an edit, and finds the row by it.
async fn check((server, console): (&Server, &Console), (declared, literal, expected): Case) {
    let made = console
        .run(&format!(
            "drop table if exists cells;
             create table cells (id int primary key, cell {declared} null);
             insert into cells values (1, {literal}), (2, null)"
        ))
        .await;
    assert!(made.result.is_ok(), "{declared} {:?}", made.result);
    let read = "select cell from cells order by id";
    assert_eq!(console.value(read).await, expected, "{declared}");
    let edit = |id, (before, after): (&Value, &Value)| {
        let object = table(server, "cells");
        let change = RowChange::Update {
            key: vec![("id".to_owned(), Value::Int32(id))],
            fields: vec![FieldChange {
                path: vec!["cell".to_owned()],
                before: before.clone(),
                after: after.clone(),
            }],
        };
        console.session.apply_edits(EditRequest {
            edits: vec![RowEdit { object, change }],
            gate: Arc::new(AllowEverything),
        })
    };
    assert_eq!(
        edit(2, (&Value::Null, &expected)).await,
        Ok(()),
        "{declared}"
    );
    let both = console.rows(read).await;
    assert_eq!(both, [[expected.clone()], [expected.clone()]], "{declared}");
    assert_eq!(
        edit(1, (&expected, &Value::Null)).await,
        Ok(()),
        "{declared}"
    );
}

/// They have types that no table of a user has.
async fn system_tables(server: Server) {
    let console = Console::open(&server).await;
    for name in [
        "objects",
        "columns",
        "indexes",
        "types",
        "database_files",
        "sql_modules",
        "all_parameters",
    ] {
        let rows = console
            .rows(&format!("select top (100) * from sys.{name}"))
            .await;
        assert!(rows.iter().flatten().all(|value| {
            !matches!(value, Value::Tagged { type_name, .. } if type_name == "unknown")
        }));
    }
}
