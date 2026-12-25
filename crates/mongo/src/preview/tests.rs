use std::collections::BTreeSet;

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    operation::{Operation, Risk},
    value::Value,
};
use mongodb::bson::{Bson, DateTime, Document, doc};

use super::{
    change::WrittenChange,
    script,
    shown::{Effect, FieldUpdate, field_updates, sample},
};
use crate::script::{Reach, may_match_others};

fn operation(source: &str) -> Operation {
    Operation {
        summary: String::new(),
        source: source.to_owned(),
        risk: Risk::Change,
        objects: vec![],
        traits: BTreeSet::new(),
    }
}

fn change(source: &str) -> Option<WrittenChange> {
    WrittenChange::of(&operation(source), "shop")
}

#[test]
fn a_written_change_is_read_without_running_it() {
    let cases = [
        (
            "db.carts.deleteMany({ a: 1 });",
            ("shop", "carts"),
            Reach::Many,
            None,
        ),
        (
            "db[\"carts\"].deleteOne({ a: 1 })",
            ("shop", "carts"),
            Reach::One,
            None,
        ),
        (
            "db.fs.files\n  .deleteOne({ a: 1 })",
            ("shop", "fs.files"),
            Reach::One,
            None,
        ),
        (
            "db.getSiblingDB(\"other\").getCollection(\"odd name\").updateMany({ a: 1 }, { $set: { b: 2 } })",
            ("other", "odd name"),
            Reach::Many,
            Some(doc! { "$set": { "b": 2 } }),
        ),
    ];
    for (source, (database, collection), reach, update) in cases {
        let change = change(source).unwrap();
        let found = (change.namespace.database, change.namespace.collection);
        assert_eq!(found, (database.to_owned(), collection.to_owned()));
        assert_eq!((change.reach, change.filter), (reach, doc! { "a": 1 }));
        assert_eq!(change.update, update.map(Bson::from));
    }
}

#[test]
fn anything_else_is_not_read() {
    for source in [
        "db.carts.deleteMany({ a: name })",
        "db.carts.deleteMany({ a: ObjectId() })",
        "db.carts.deleteMany({ a: 1 }); db.carts.drop()",
        "db.carts.deleteMany({ a: 1 }) // all",
        "db.carts.deleteMany({ a: 1 }, {}, {})",
        "db.carts.deleteMany()",
        "db.carts.deleteMany(null)",
        "db.carts.updateMany({ a: 1 })",
        "db.carts.replaceOne({ a: 1 }, { b: 1 })",
        "db.carts.find({ a: 1 })",
        "db.deleteMany({ a: 1 })",
        "db.carts.getSiblingDB('other').deleteMany({ a: 1 })",
        "const db = other; db.carts.deleteMany({ a: 1 })",
        "database.carts.deleteMany({ a: 1 })",
        // A script rounds the number
        "db.carts.deleteMany({ a: 9007199254740993 })",
        // A script goes on after these, where the comment ends
        "db.carts.deleteMany({ a: 1 //\r, b: 2\n })",
        "db.carts.deleteMany({ a: 1 //\u{2028}, b: 2\n })",
        // Cut for the approval sheet
        "db.carts.deleteMany({ a: \"aaa … and 5 bytes more",
    ] {
        assert_eq!(change(source), None, "{source}");
    }
    let quoted = change("db.carts.deleteMany({ a: NumberLong(\"9007199254740993\") })");
    let filter = doc! { "a": 9_007_199_254_740_993_i64 };
    assert_eq!(quoted.unwrap().filter, filter);
}

#[test]
fn the_source_has_to_be_about_the_same_collection() {
    let on = |name: &str| Operation {
        objects: vec![ObjectRef {
            kind: ObjectKind::Collection,
            path: vec!["shop".to_owned(), name.to_owned()],
        }],
        ..operation("db.carts.deleteMany({ a: 1 })")
    };
    assert!(WrittenChange::of(&on("carts"), "shop").is_some());
    assert_eq!(WrittenChange::of(&on("carts"), "other"), None);
    assert_eq!(WrittenChange::of(&on("users"), "shop"), None);
}

#[test]
fn options_that_choose_documents_are_kept() {
    let source = |options: &str| format!("db.a.updateOne({{}}, {{ $set: {{ b: 1 }} }}, {options})");
    let read = |options: &str| script(&change(&source(options)).unwrap(), "shop");
    let on = "db.getCollection(\"a\")";
    assert_eq!(
        read("{ sort: { a: 1 }, hint: 'a_1', upsert: true }")
            .unwrap()
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>(),
        [
            format!(
                "for (const _ of {on}.find({{}}, null, {{ hint: \"a_1\", sort: {{ a: 1 }}, limit: 1 }})) {{}}"
            ),
            format!("{on}.countDocuments({{}}, {{ hint: \"a_1\", limit: 1 }})"),
        ]
    );
    assert_eq!(read("{ let: { a: 1 } }"), None);
    assert_eq!(read("{ unknown: 1 }"), None);
}

#[test]
fn a_filter_that_asks_for_more_than_documents_may_match_others() {
    for (filter, may) in [
        (doc! { "$expr": { "$lt": ["$due", "$$NOW"] } }, true),
        (
            doc! { "$or": [{ "a": 1 }, { "$expr": { "$gt": ["$$CLUSTER_TIME", 1] } }] },
            true,
        ),
        (
            doc! { "$expr": { "$in": ["clerk", "$$USER_ROLES.role"] } },
            true,
        ),
        (doc! { "a": 1, "$sampleRate": 0.5 }, true),
        (doc! { "$expr": { "$lt": [{ "$rand": {} }, 0.5] } }, true),
        (
            doc! { "$expr": { "$let": { "vars": { "at": "$$NOW" }, "in": { "$gt": ["$$at", "$due"] } } } },
            true,
        ),
        (doc! { "status": "$$NOW" }, false),
        (
            doc! { "$or": [{ "status": { "$in": ["$$NOW"] } }, { "a": { "b": "$$CLUSTER_TIME" } }] },
            false,
        ),
        (
            doc! { "$expr": { "$eq": ["$status", { "$literal": "$$NOW" }] } },
            false,
        ),
        (
            doc! { "$expr": { "$eq": ["$a", { "$const": { "$rand": {} } }] } },
            false,
        ),
        (
            doc! { "a": { "$in": ["now", "$$"] }, "b": DateTime::MIN },
            false,
        ),
        (
            doc! { "$expr": { "$eq": ["$$ROOT.a", { "$toLower": "$$CURRENT.b" }] } },
            false,
        ),
        (
            doc! { "$expr": { "$filter": { "input": "$a", "cond": "$$this.NOW" } } },
            false,
        ),
    ] {
        assert_eq!(may_match_others(&filter), may, "{filter}");
    }
}

fn row(update: Document, document: Value) -> Vec<Value> {
    let change = WrittenChange {
        update: Some(update.into()),
        ..change("db.carts.updateOne({}, {})").unwrap()
    };
    let mut preview = sample(&change, &[document]);
    preview.sample.remove(0).after.unwrap().split_off(1)
}

fn cart(field: Value) -> Value {
    let items = Value::Array(vec![Value::Document(vec![(
        "qty".to_owned(),
        Value::Int32(2),
    )])]);
    let id = ("_id".to_owned(), Value::Int32(1));
    Value::Document(vec![
        id,
        ("n".to_owned(), field),
        ("items".to_owned(), items),
    ])
}

fn expression(text: &str) -> Value {
    Value::Tagged {
        type_name: "expression".to_owned(),
        text: text.to_owned(),
    }
}

#[test]
fn numbers_add_up_as_on_the_server() {
    let decimal = Value::Decimal("1.5".to_owned());
    for (before, by, after) in [
        (Value::Int32(1), Bson::Int32(2), Value::Int32(3)),
        (
            Value::Int32(i32::MAX),
            Bson::Int32(1),
            Value::Int64(2_147_483_648),
        ),
        (Value::Int32(1), Bson::Int64(2), Value::Int64(3)),
        (
            Value::Int64(i64::MAX),
            Bson::Int32(1),
            expression("$inc: 1"),
        ),
        (Value::Int32(1), Bson::Double(0.5), Value::Double(1.5)),
        (Value::Double(1.0), Bson::Int32(1), Value::Double(2.0)),
        (Value::Int64(5), Bson::Double(0.5), Value::Double(5.5)),
        (Value::Double(0.5), Bson::Int64(5), Value::Double(5.5)),
        (decimal, Bson::Int32(1), expression("$inc: 1")),
        (
            Value::Text("a".to_owned()),
            Bson::Int32(1),
            expression("$inc: 1"),
        ),
    ] {
        assert_eq!(row(doc! { "$inc": { "n": by } }, cart(before)), [after]);
    }
    let missing = row(doc! { "$inc": { "m": 5 } }, cart(Value::Null));
    assert_eq!(missing, [Value::Int32(5)]);
    let text = row(doc! { "$inc": { "m": "5" } }, cart(Value::Null));
    assert_eq!(text, [expression("$inc: { m: \"5\" }")]);
}

/// The server refuses to make a field in anything but an object, or a place in an array.
#[test]
fn a_field_that_cannot_be_made_shows_the_update() {
    let object = Value::Document(vec![("0".to_owned(), Value::Null)]);
    for (n, path, can_be_made) in [
        (Value::Int32(3), "n.b", false),
        (Value::Null, "n.b", false),
        (Value::Null, "items.0.qty.b", false),
        (Value::Null, "items.b", false),
        (Value::Null, "items.+1", false),
        (Value::Null, "items.01", true),
        (Value::Null, "items.1", true),
        (Value::Null, "items.1.b", true),
        (Value::Null, "items.0.b", true),
        (Value::Null, "m.b", true),
        (object, "n.1.b", true),
    ] {
        for operator in ["$inc", "$set"] {
            let shown = match can_be_made {
                true => Value::Int32(5),
                false => expression(&format!("{operator}: 5")),
            };
            let update = doc! { operator: { path: 5 } };
            assert_eq!(row(update, cart(n.clone())), [shown], "{operator} {path}");
        }
    }
    let unset = row(doc! { "$unset": { "n.b": "" } }, cart(Value::Int32(3)));
    assert_eq!(unset, [Value::Null]);
}

/// The server refuses to change the id of a document.
#[test]
fn an_id_is_shown_only_as_it_was() {
    let id = |value: i32| Value::Document(vec![("b".to_owned(), Value::Int32(value))]);
    let document = Value::Document(vec![("_id".to_owned(), id(1))]);
    let the_same = [
        (doc! { "$set": { "_id": { "b": 1 } } }, id(1)),
        (doc! { "$set": { "_id.b": 1 } }, Value::Int32(1)),
        (doc! { "$inc": { "_id.b": 0 } }, Value::Int32(1)),
        (doc! { "$unset": { "_id.c": "" } }, Value::Null),
    ];
    for (update, after) in the_same {
        assert_eq!(row(update.clone(), document.clone()), [after], "{update}");
    }
    let refused = [
        (doc! { "$set": { "_id": 2 } }, "$set: 2"),
        (doc! { "$set": { "_id.b": 2 } }, "$set: 2"),
        (doc! { "$set": { "_id.c": 1 } }, "$set: 1"),
        (doc! { "$set": { "_id.c": null } }, "$set: null"),
        (doc! { "$inc": { "_id.b": 1 } }, "$inc: 1"),
        (doc! { "$unset": { "_id": "" } }, "$unset: \"\""),
        (doc! { "$unset": { "_id.b": "" } }, "$unset: \"\""),
    ];
    for (update, text) in refused {
        let shown = row(update.clone(), document.clone());
        assert_eq!(shown, [expression(text)], "{update}");
    }
    let null = Value::Document(vec![("_id".to_owned(), Value::Null)]);
    let gone = row(doc! { "$unset": { "_id": "" } }, null);
    assert_eq!(gone, [expression("$unset: \"\"")]);
    let other = row(doc! { "$set": { "_identity": 2 } }, document);
    assert_eq!(other, [Value::Int32(2)]);
}

#[test]
fn an_update_shows_what_is_known_of_it() {
    let update = doc! {
        "$set": { "n": "new", "items.0.qty": 3, "items.$[].qty": 4 },
        "$unset": { "gone": "" },
        "$push": { "tags": "x" },
    };
    assert_eq!(
        row(update, cart(Value::Null)),
        [
            Value::Text("new".to_owned()),
            Value::Int32(3),
            expression("$set: { \"items.$[].qty\": 4 }"),
            Value::Null,
            expression("$push: { tags: \"x\" }"),
        ]
    );
    let pipeline = Bson::Array(vec![doc! { "$set": { "a": "$b" } }.into()]);
    let whole = FieldUpdate {
        path: "update".to_owned(),
        effect: Effect::Other("[{ $set: { a: \"$b\" } }]".to_owned()),
    };
    assert_eq!(field_updates(&pipeline), [whole]);
}

#[test]
fn a_delete_shows_every_field() {
    let delete = change("db.carts.deleteMany({})").unwrap();
    let other = Value::Document(vec![("extra".to_owned(), Value::Bool(true))]);
    let preview = sample(&delete, &[cart(Value::Int32(5)), other]);
    let columns: Vec<_> = preview
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(columns, ["_id", "n", "items", "extra"]);
    assert_eq!(
        preview.sample[1].before,
        [Value::Null, Value::Null, Value::Null, Value::Bool(true)]
    );
    assert!(preview.sample.iter().all(|row| row.after.is_none()));
    let types: Vec<_> = preview.columns[1]
        .types
        .iter()
        .map(|it| (it.name.as_str(), it.share))
        .collect();
    assert_eq!(types, [("int", 0.5), ("null", 0.5)]);
}
