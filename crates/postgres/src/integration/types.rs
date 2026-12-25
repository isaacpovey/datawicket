use datawicket_core::{text::write_text, value::Value};
use time::macros::{date, datetime, time};
use uuid::uuid;

use super::{console::Console, on_each_version, server::Server};

on_each_version!(
    every_type_in_a_table,
    float4_has_no_extra_digits,
    system_tables
);

struct Case {
    /// As written in `create table`.
    declared: &'static str,
    reported: &'static str,
    literal: &'static str,
    expected: Value,
}

fn case(types: (&'static str, &'static str), literal: &'static str, expected: Value) -> Case {
    Case {
        declared: types.0,
        reported: types.1,
        literal,
        expected,
    }
}

fn same(name: &'static str, literal: &'static str, expected: Value) -> Case {
    case((name, name), literal, expected)
}

fn tagged(name: &'static str, text: &'static str) -> Case {
    let expected = Value::Tagged {
        type_name: name.to_owned(),
        text: text.to_owned(),
    };
    case((name, name), text, expected)
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn decimal(text: &str) -> Value {
    Value::Decimal(text.to_owned())
}

fn numbers_and_text() -> Vec<Case> {
    vec![
        same("bool", "true", Value::Bool(true)),
        same("int2", "-32768", Value::Int32(-32_768)),
        same("int4", "2147483647", Value::Int32(i32::MAX)),
        same("int8", "-9223372036854775808", Value::Int64(i64::MIN)),
        same("float4", "0.1", Value::Double(0.1)),
        same("float8", "0.1", Value::Double(0.1)),
        same("float8", "-Infinity", Value::Double(f64::NEG_INFINITY)),
        same(
            "numeric",
            "12345678901234567890.1200",
            decimal("12345678901234567890.1200"),
        ),
        same("numeric", "NaN", decimal("NaN")),
        same("oid", "4294967295", Value::Int64(4_294_967_295)),
        same("xid", "4294967295", Value::Int64(4_294_967_295)),
        same("cid", "7", Value::Int64(7)),
        same("xid8", "4294967296", Value::Int64(4_294_967_296)),
        same("text", "é, \" and \\", text("é, \" and \\")),
        same("varchar", "", text("")),
        case(("char(3)", "bpchar"), "a", text("a  ")),
        same("name", "orders", text("orders")),
        same("citext", "Mixed", text("Mixed")),
        same("order_state", "paid now", text("paid now")),
        // The server reports a domain as the type it is made from.
        case(("quantity", "int4"), "3", Value::Int32(3)),
    ]
}

fn times_and_documents() -> Vec<Case> {
    let id = uuid!("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11");
    vec![
        same(
            "uuid",
            "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
            Value::Uuid(id),
        ),
        same(
            "json",
            r#"{"b": 1,  "a":2}"#,
            Value::Json(r#"{"b": 1,  "a":2}"#.to_owned()),
        ),
        same(
            "jsonb",
            r#"{"b":1,"a":2}"#,
            Value::Json(r#"{"a": 2, "b": 1}"#.to_owned()),
        ),
        same("bytea", "\\x00ff10", Value::Bytes(vec![0, 255, 16])),
        same("date", "2024-02-29", Value::Date(date!(2024 - 02 - 29))),
        same(
            "time",
            "13:14:15.123456",
            Value::Time(time!(13:14:15.123_456)),
        ),
        same(
            "timestamp",
            "2024-02-29 13:14:15.5",
            Value::Timestamp(datetime!(2024-02-29 13:14:15.5)),
        ),
        same(
            "timestamptz",
            "2024-02-29 13:14:15+02:30",
            Value::TimestampTz(datetime!(2024-02-29 10:44:15 UTC)),
        ),
    ]
}

fn without_an_exact_value() -> Vec<Case> {
    vec![
        tagged("date", "infinity"),
        tagged("date", "10000-01-01"),
        tagged("date", "0044-03-15 BC"),
        tagged("timestamp", "-infinity"),
        tagged("timestamp", "10000-01-01 00:00:00"),
        tagged("timestamptz", "infinity"),
        tagged("inet", "10.0.0.0/8"),
        tagged("tid", "(0,1)"),
        tagged("tsvector", "'cat' 'fat'"),
        tagged("tsquery", "'fat' & 'cat'"),
        tagged("interval", "1 day 02:03:04"),
        tagged("int4range", "[1,10)"),
        tagged("reading", "(0.1,1e-30)"),
        tagged("reach", "[1e-30,0.1)"),
        tagged("point", "(1.5,2)"),
        tagged("bit", "1"),
        tagged("aclitem", "shop=r/shop"),
        tagged("address", "(\"High St\",7)"),
    ]
}

fn arrays() -> Vec<Case> {
    vec![
        same(
            "int4[]",
            "{{1,2},{3,NULL}}",
            Value::Array(vec![
                Value::Array(vec![Value::Int32(1), Value::Int32(2)]),
                Value::Array(vec![Value::Int32(3), Value::Null]),
            ]),
        ),
        same(
            "text[]",
            r#"{"a,b","say \"hi\"","NULL",""}"#,
            Value::Array(["a,b", "say \"hi\"", "NULL", ""].map(text).to_vec()),
        ),
        same(
            "float4[]",
            "{0.1,NULL}",
            Value::Array(vec![Value::Double(0.1), Value::Null]),
        ),
        same("numeric[]", "{1.10}", Value::Array(vec![decimal("1.10")])),
        same(
            "order_state[]",
            "{new,\"paid now\"}",
            Value::Array(["new", "paid now"].map(text).to_vec()),
        ),
        same("citext[]", "{Mixed}", Value::Array(vec![text("Mixed")])),
        same(
            "date[]",
            "{2024-02-29}",
            Value::Array(vec![Value::Date(date!(2024 - 02 - 29))]),
        ),
        same(
            "jsonb[]",
            r#"{"{\"a\": 1}"}"#,
            Value::Array(vec![Value::Json(r#"{"a": 1}"#.to_owned())]),
        ),
        same(
            "inet[]",
            "{10.0.0.1}",
            Value::Array(vec![Value::Tagged {
                type_name: "inet".to_owned(),
                text: "10.0.0.1".to_owned(),
            }]),
        ),
        tagged("int4[]", "[0:1]={1,2}"),
    ]
}

async fn every_type_in_a_table(server: Server) {
    let console = Console::open(&server).await;
    console
        .setup(
            "create extension citext;
             create type order_state as enum ('new', 'paid now');
             create domain quantity as int4;
             create type address as (street text, number int4);
             create type reading as (low float4, high float4);
             create type reach as range (subtype = float4);
             set timezone to 'UTC'",
        )
        .await;
    let cases: Vec<_> = [
        numbers_and_text(),
        times_and_documents(),
        without_an_exact_value(),
        arrays(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let declared: Vec<_> = (cases.iter().enumerate())
        .map(|(index, case)| format!("c{index} {}", case.declared))
        .collect();
    let literals: Vec<_> = (cases.iter())
        .map(|case| format!("'{}'", case.literal.replace('\'', "''")))
        .collect();
    console
        .setup(&format!(
            "create table fixture ({});
             insert into fixture values ({});
             insert into fixture default values",
            declared.join(", "),
            literals.join(", ")
        ))
        .await;

    let outcome = console.run("table fixture").await;

    outcome.result.unwrap();
    let [values, nulls] = outcome.rows.try_into().unwrap();
    assert_eq!(values.len(), cases.len());
    assert_eq!(outcome.columns.len(), cases.len());
    for ((case, column), value) in cases.iter().zip(&outcome.columns).zip(values) {
        assert_eq!(column.type_name, case.reported);
        assert_eq!(value, case.expected, "{}", case.declared);
    }
    assert_eq!(nulls, vec![Value::Null; cases.len()]);
}

async fn float4_has_no_extra_digits(server: Server) {
    let console = Console::open(&server).await;
    for number in ["0.1", "1e-30", "NaN", "-Infinity", "-0", "16777.216"] {
        let shown = console.value(&format!("select '{number}'::float4")).await;
        let mut written = String::new();
        write_text(&mut written, &shown).unwrap();
        // What `psql` prints.
        let printed = console
            .value(&format!("select '{number}'::float4::text"))
            .await;
        assert_eq!(Value::Text(written), printed);
    }
}

/// These have types the driver cannot ask for in binary, such as `aclitem` and `anyarray`.
async fn system_tables(server: Server) {
    let console = Console::open(&server).await;
    for table in [
        "pg_class",
        "pg_stats",
        "pg_type",
        "pg_proc",
        "pg_stat_activity",
    ] {
        let outcome = console.run(&format!("select * from {table} limit 5")).await;
        outcome.result.unwrap();
        assert!(!outcome.rows.is_empty(), "{table}");
    }
    let row = console.value("select row(1, 'a b')").await;
    assert_eq!(
        row,
        Value::Tagged {
            type_name: "record".to_owned(),
            text: "(1,\"a b\")".to_owned(),
        }
    );
}
