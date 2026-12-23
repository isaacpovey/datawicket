use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    engine::EngineError,
    operation::Risk,
    value::Value,
};

use super::{plan, statement::Statement};

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn on(kind: ObjectKind, change: RowChange) -> RowEdit {
    RowEdit {
        object: ObjectRef {
            kind,
            path: vec!["shop".to_owned(), "orders".to_owned()],
        },
        change,
    }
}

fn key(name: &str) -> Vec<(String, Value)> {
    vec![(name.to_owned(), Value::Int32(1))]
}

fn update(paths: &[&[&str]]) -> RowChange {
    let fields = paths.iter().map(|path| FieldChange {
        path: path.iter().map(|name| (*name).to_owned()).collect(),
        before: text("open"),
        after: text("paid"),
    });
    RowChange::Update {
        key: key("_id"),
        fields: fields.collect(),
    }
}

#[test]
fn a_plan_reads_like_a_script() {
    let edits = [
        update(&[&["status"]]),
        RowChange::Delete { key: key("_id") },
        RowChange::Insert {
            fields: vec![("a".to_owned(), Value::Int64(5))],
        },
    ]
    .map(|change| on(ObjectKind::Collection, change));
    let on = "db.getCollection(\"orders\")";
    let field = "{ $getField: { field: \"status\", input: \"$$ROOT\" } }";
    let expected = [
        format!(
            "{on}.updateOne({{ _id: {{ $eq: 1 }}, $expr: {{ $and: [{{ $and: [{{ $eq: [{{ $type: {field} }}, \"string\"] }}, {{ $eq: [{field}, {{ $literal: \"open\" }}] }}] }}] }} }}, {{ $set: {{ status: \"paid\" }} }}, {{ collation: {{ locale: \"simple\" }} }})"
        ),
        format!(
            "{on}.deleteOne({{ _id: {{ $eq: 1 }} }}, {{ collation: {{ locale: \"simple\" }} }})"
        ),
        format!("{on}.insertOne({{ a: NumberLong(\"5\") }})"),
    ];
    let planned = plan(&edits, "shop").unwrap();
    let sources: Vec<_> = planned.into_iter().map(|edit| edit.source).collect();
    assert_eq!(sources, expected);

    for edit in &edits {
        let operation = Statement::of(edit, "other").unwrap().operation;
        assert_eq!((operation.risk, operation.traits.len()), (Risk::Change, 0));
        assert_eq!(operation.objects, std::slice::from_ref(&edit.object));
        assert!(operation.source.starts_with("db.getSiblingDB(\"shop\")"));
    }
}

#[test]
fn edits_that_cannot_be_checked_are_refused() {
    let collection = ObjectKind::Collection;
    for edit in [
        on(ObjectKind::View, RowChange::Delete { key: key("_id") }),
        on(collection, RowChange::Delete { key: key("id") }),
        on(collection, RowChange::Delete { key: vec![] }),
        on(
            collection,
            RowChange::Delete {
                key: [key("_id"), key("_id")].concat(),
            },
        ),
        on(collection, update(&[])),
        on(collection, update(&[&[]])),
        on(collection, update(&[&["_id"]])),
        on(collection, update(&[&["_id", "a"]])),
        on(collection, update(&[&["a.b"]])),
        on(collection, update(&[&["$a"]])),
        on(collection, update(&[&["a", ""]])),
        on(collection, update(&[&["a"], &["a"]])),
    ] {
        let refused = plan(std::slice::from_ref(&edit), "shop");
        assert!(
            matches!(refused, Err(EngineError::Unsupported(_))),
            "{edit:?}"
        );
    }
}
