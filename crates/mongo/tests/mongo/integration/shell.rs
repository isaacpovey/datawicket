use datawicket_core::value::Value;
use datawicket_mongo::{to_shell_text, to_value};
use mongodb::bson::{RawBsonRef, RawDocumentBuf, doc};

use super::{
    on_each_version,
    server::{Access, Server},
};

on_each_version!(mongosh_reads_shell_text_back);

fn tagged(type_name: &str, text: &str) -> Value {
    Value::Tagged {
        type_name: type_name.to_owned(),
        text: text.to_owned(),
    }
}

fn numbered(names: &[&str]) -> Value {
    let fields = names
        .iter()
        .map(|name| ((*name).to_owned(), Value::Int32(1)));
    Value::Document(fields.collect())
}

/// One of every type that mongosh can write.
fn values() -> Vec<Value> {
    let date = |text: &str| Value::TimestampTz(parse_date(text));
    vec![
        Value::Null,
        Value::Bool(false),
        Value::Int32(i32::MIN),
        Value::Int64(5),
        Value::Int64(i64::MAX),
        Value::Double(5.0),
        Value::Double(-0.0),
        Value::Double(0.1),
        Value::Double(f64::MAX),
        Value::Double(f64::INFINITY),
        Value::Decimal("-1.50E+600".to_owned()),
        Value::Text("a\"b\\c\n\u{0}\u{2028}é$".to_owned()),
        Value::Bytes(vec![0, 255]),
        Value::Uuid(uuid::Uuid::from_u128(7)),
        date("2024-02-03T04:05:06.12Z"),
        date("0000-01-01T00:00:00.001Z"),
        date("9999-12-31T23:59:59.999Z"),
        tagged("date", "8640000000000000"),
        tagged("date", "-8640000000000000"),
        Value::ObjectId([0xAB; 12]),
        Value::Array(vec![Value::Int32(1), Value::Array(vec![])]),
        Value::Document(vec![]),
        numbered(&["0", "7", "4294967294", "a", "4294967295", "07", "-1"]),
        tagged("binary", "03:AAEC"),
        tagged("binary", "80:AAEC"),
        tagged("regex", "/^a/b\\d$/im"),
        tagged("timestamp", "4294967295:7"),
        tagged("code", "f()"),
        tagged("codeWithScope", "BQAAAAA=:f()"),
        tagged("symbol", "a"),
        tagged("minKey", "minKey"),
        tagged("maxKey", "maxKey"),
    ]
}

fn parse_date(text: &str) -> time::OffsetDateTime {
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
}

async fn mongosh_reads_shell_text_back(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let names = ["_id", "a-b", "__proto__", "$a.b"];
    let fields = names
        .into_iter()
        .map(|name| (name.to_owned(), Value::Int32(1)));
    let written = Value::Document(
        fields
            .chain([("values".to_owned(), Value::Array(values()))])
            .collect(),
    );
    let text = to_shell_text(&written).unwrap();
    let script = format!("db.getSiblingDB('activity').events.insertOne({text})");
    assert!(
        server
            .run(&["mongosh", "--quiet", "--norc", "--eval", &script])
            .await
    );

    let events = server.driver().await.database("activity");
    let events = events.collection::<RawDocumentBuf>("events");
    let stored = events.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(to_value(RawBsonRef::Document(&stored)), Ok(written));
}
