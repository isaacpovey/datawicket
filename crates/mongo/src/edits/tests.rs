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

fn delete(name: &str) -> RowChange {
    let paid = ("paid".to_owned(), Value::Double(1.0));
    RowChange::Delete {
        key: key(name),
        before: [key("_id"), vec![paid]].concat(),
    }
}

fn replace(after: Vec<(String, Value)>) -> RowChange {
    RowChange::Replace {
        key: key("_id"),
        before: key("_id"),
        after,
    }
}

fn delete_with((id, before): (Value, Vec<(String, Value)>)) -> RowChange {
    let key = vec![("_id".to_owned(), id)];
    RowChange::Delete { key, before }
}

fn replace_id((before, after): (f64, f64)) -> RowChange {
    let document = |id| vec![("_id".to_owned(), Value::Double(id))];
    RowChange::Replace {
        key: document(before),
        before: document(before),
        after: document(after),
    }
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
        delete("_id"),
        replace([vec![("a".to_owned(), text("x"))], key("_id")].concat()),
        RowChange::Insert {
            fields: vec![("a".to_owned(), Value::Int64(5))],
        },
    ]
    .map(|change| on(ObjectKind::Collection, change));
    let on = "db.getCollection(\"orders\")";
    let whole = |document: &str, types_and_size: &str| {
        let (types, size) = types_and_size.rsplit_once(", ").unwrap();
        format!(
            "{{ _id: {{ $eq: 1 }}, $expr: {{ $and: [{{ $eq: [\"$$ROOT\", {{ $literal: {document} }}] }}, {{ $eq: [{{ $map: {{ input: {{ $objectToArray: \"$$ROOT\" }}, in: {{ $type: \"$$this.v\" }} }} }}, {types}] }}, {{ $eq: [{{ $bsonSize: \"$$ROOT\" }}, {size}] }}] }} }}"
        )
    };
    let field = "{ $getField: { field: \"status\", input: \"$$ROOT\" } }";
    let expected = [
        format!(
            "{on}.updateOne({{ _id: {{ $eq: 1 }}, $expr: {{ $and: [{{ $and: [{{ $eq: [{{ $type: {field} }}, \"string\"] }}, {{ $eq: [{field}, {{ $literal: \"open\" }}] }}] }}] }} }}, {{ $set: {{ status: \"paid\" }} }}, {{ collation: {{ locale: \"simple\" }} }})"
        ),
        format!(
            "{on}.deleteOne({}, {{ collation: {{ locale: \"simple\" }} }})",
            whole("{ _id: 1, paid: Double(1.0) }", "[\"int\", \"double\"], 28")
        ),
        format!(
            "{on}.replaceOne({}, {{ _id: 1, a: \"x\" }}, {{ collation: {{ locale: \"simple\" }} }})",
            whole("{ _id: 1 }", "[\"int\"], 14")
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
fn an_id_that_does_not_equal_itself_can_stay() {
    let same = on(ObjectKind::Collection, replace_id((f64::NAN, f64::NAN)));
    assert!(plan(std::slice::from_ref(&same), "shop").is_ok());
}

#[test]
fn edits_that_cannot_be_checked_are_refused() {
    let collection = ObjectKind::Collection;
    for edit in [
        on(ObjectKind::View, delete("_id")),
        on(collection, delete("id")),
        on(
            collection,
            RowChange::Delete {
                key: vec![],
                before: key("_id"),
            },
        ),
        on(
            collection,
            RowChange::Delete {
                key: [key("_id"), key("_id")].concat(),
                before: key("_id"),
            },
        ),
        on(collection, replace(vec![])),
        on(collection, replace(vec![("a".to_owned(), text("x"))])),
        on(collection, replace([key("_id"), key("_id")].concat())),
        on(
            collection,
            replace(vec![("_id".to_owned(), Value::Double(1.0))]),
        ),
        on(collection, delete_with((Value::Int32(1), vec![]))),
        on(collection, delete_with((Value::Int32(1), key("a")))),
        on(collection, delete_with((Value::Int32(2), key("_id")))),
        on(collection, replace_id((0.0, -0.0))),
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
