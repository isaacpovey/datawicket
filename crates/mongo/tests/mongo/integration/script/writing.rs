use datawicket_core::{
    engine::{EngineError, Refusal, RunRequest},
    operation::Risk,
    value::Value,
};
use mongodb::bson::{Document, doc};

use super::{super::on_each_version, Playground, UpTo, request};

on_each_version!(
    writes_answer_like_mongosh,
    failed_writes,
    large_writes,
    a_made_id_is_stored_as_shown,
    values_keep_their_type
);

/// One after the other: a write, what it comes to as JSON, and how many documents it changed.
const WRITES: &[(&str, &str, Option<u64>)] = &[
    (
        "db.a.insertOne({ _id: 1, n: 1 })",
        r#"{"acknowledged":true,"insertedId":1}"#,
        Some(1),
    ),
    (
        "db.a.insertMany([{ _id: 2, n: 1 }, { _id: 3 }])",
        r#"{"acknowledged":true,"insertedIds":{"0":2,"1":3}}"#,
        Some(2),
    ),
    (
        "typeof db.a.insertOne({ made: 1 }).insertedId",
        r#""object""#,
        Some(1),
    ),
    (
        "db.a.updateOne({ made: 1 }, { $set: { made: 1 } })",
        r#"{"acknowledged":true,"insertedId":null,"matchedCount":1,"modifiedCount":0,"upsertedCount":0}"#,
        Some(0),
    ),
    (
        "db.a.updateMany({ n: 1 }, { $inc: { n: 1 } })",
        r#"{"acknowledged":true,"insertedId":null,"matchedCount":2,"modifiedCount":2,"upsertedCount":0}"#,
        Some(2),
    ),
    (
        "db.a.updateOne({ _id: 7 }, { $set: { n: 7 } }, { upsert: true })",
        r#"{"acknowledged":true,"insertedId":7,"matchedCount":0,"modifiedCount":0,"upsertedCount":1}"#,
        Some(1),
    ),
    (
        "db.a.replaceOne({ _id: 7 }, { n: 8 })",
        r#"{"acknowledged":true,"insertedId":null,"matchedCount":1,"modifiedCount":1,"upsertedCount":0}"#,
        Some(1),
    ),
    (
        "db.a.findOneAndUpdate({ _id: 7 }, { $inc: { n: 1 } })",
        r#"{"_id":7,"n":8}"#,
        Some(1),
    ),
    (
        "db.a.findOneAndUpdate({ _id: 7 }, { $inc: { n: 1 } }, { returnDocument: 'after', projection: { _id: 0 } })",
        r#"{"n":10}"#,
        Some(1),
    ),
    (
        "db.a.findOneAndUpdate({ _id: 70 }, { $inc: { n: 1 } })",
        "null",
        Some(0),
    ),
    (
        "db.a.findOneAndReplace({ _id: 7 }, { n: 1 }, { returnNewDocument: true })",
        r#"{"_id":7,"n":1}"#,
        Some(1),
    ),
    (
        "db.a.findOneAndDelete({ _id: 7 }, { sort: { _id: 1 } })",
        r#"{"_id":7,"n":1}"#,
        Some(1),
    ),
    (
        "db.a.deleteOne({ made: 1 })",
        r#"{"acknowledged":true,"deletedCount":1}"#,
        Some(1),
    ),
    (
        "db.a.deleteMany({ _id: { $gt: 1 } })",
        r#"{"acknowledged":true,"deletedCount":2}"#,
        Some(2),
    ),
    (
        "db.a.bulkWrite([{ insertOne: { document: { _id: 5 } } }, { updateOne: { filter: { _id: 5 }, update: { $set: { n: 5 } } } }, { replaceOne: { filter: { _id: 6 }, replacement: { n: 6 }, upsert: true } }, { updateMany: { filter: { n: { $gt: 0 } }, update: { $inc: { n: 1 } } } }, { deleteOne: { filter: { _id: 1 } } }, { insertOne: { document: { _id: 1 } } }])",
        r#"{"acknowledged":true,"insertedCount":2,"insertedIds":{"0":5,"5":1},"matchedCount":4,"modifiedCount":4,"deletedCount":1,"upsertedCount":1,"upsertedIds":{"2":6}}"#,
        Some(8),
    ),
    (
        "db.a.find().sort({ _id: 1 }).toArray()",
        r#"[{"_id":1},{"_id":5,"n":6},{"_id":6,"n":7}]"#,
        None,
    ),
    (
        "db.runCommand({ delete: 'a', deletes: [{ q: { _id: 5 }, limit: 1 }] }).n",
        "1",
        Some(1),
    ),
    (
        "db.runCommand({ update: 'a', updates: [{ q: { _id: 9 }, u: { n: 1 }, upsert: true }] }).n",
        "1",
        Some(1),
    ),
    ("db.a.createIndex({ n: 1, m: -1 })", r#""n_1_m_-1""#, None),
    (
        "db.a.createIndexes([{ k: 1 }, { h: 'hashed' }])",
        r#"["k_1","h_hashed"]"#,
        None,
    ),
    ("db.a.dropIndex('k_1')", r#"{"ok":1}"#, None),
    ("db.a.dropIndexes()", r#"{"ok":1}"#, None),
    ("db.a.renameCollection('b')", r#"{"ok":1}"#, None),
    ("db.createCollection('c')", r#"{"ok":1}"#, None),
    ("db.c.drop()", "true", None),
    ("db.getCollectionNames()", r#"["b"]"#, None),
    (
        "db.dropDatabase()",
        r#"{"ok":1,"dropped":"activity"}"#,
        None,
    ),
];

async fn writes_answer_like_mongosh(version: &str) {
    let playground = Playground::start(version).await;
    for (source, expected, affected) in WRITES {
        let ran = playground.run(&format!("JSON.stringify({source})")).await;
        assert_eq!(
            ran.value(),
            &Value::Text((*expected).to_owned()),
            "{source}"
        );
        assert_eq!(ran.done[&0].affected, *affected, "{source}");
        assert_eq!(ran.done.len(), 1, "{source}");
    }
}

async fn failed_writes(version: &str) {
    let playground = Playground::start(version).await;
    playground
        .run("db.a.insertOne({ _id: 1 })")
        .await
        .outcome
        .unwrap();
    let failed = |ran: &super::Ran| matches!(ran.outcome, Err(EngineError::Query { .. }));

    let ran = playground.run("db.a.insertOne({ _id: 1 })").await;
    assert!(failed(&ran));
    assert_eq!((ran.started.len(), ran.done.len()), (1, 0));

    // The script can go on from there
    let caught = "let caught; try { db.a.insertOne({ _id: 1 }) } catch (error) { caught = error } [caught instanceof Error, db.a.countDocuments()]";
    let expected = Value::Array(vec![Value::Bool(true), Value::Int32(1)]);
    assert_eq!(playground.value(caught).await, expected);

    // What was written before the failure is still told
    let ran = playground
        .run("db.a.insertMany([{ _id: 2 }, { _id: 1 }, { _id: 3 }])")
        .await;
    assert!(failed(&ran));
    assert_eq!(ran.done[&0].affected, Some(1));
    let unordered = "db.a.insertMany([{ _id: 4 }, { _id: 1 }, { _id: 5 }], { ordered: false })";
    let ran = playground.run(unordered).await;
    assert!(failed(&ran));
    assert_eq!(ran.done[&0].affected, Some(2));
    assert_eq!(playground.count("a").await, 4);

    // The error points into the script
    let ran = playground.run("1;\ndb.a.updateOne({}, { $nope: 1 })").await;
    let Err(EngineError::Query { position, .. }) = ran.outcome else {
        panic!("{:?}", ran.outcome);
    };
    assert_eq!(position, Some(8));

    let gate = UpTo::new(Risk::High);
    let read_only = RunRequest {
        read_only: true,
        gate: gate.clone(),
        ..request("db.a.deleteOne({ _id: 1 })")
    };
    let ran = playground.run_with(read_only).await;
    assert_eq!(ran.outcome, Err(EngineError::Refused(Refusal::Denied)));
    assert_eq!((gate.asked().len(), ran.started.len()), (1, 0));
    assert_eq!(playground.count("a").await, 4);
}

async fn large_writes(version: &str) {
    let playground = Playground::start(version).await;
    let many = "db.many.insertMany(Array.from({ length: 110_000 }, (_, _id) => ({ _id }))); 1";
    let ran = playground.run(many).await;
    ran.value();
    assert_eq!(
        (ran.started.len(), ran.done[&0].affected),
        (1, Some(110_000))
    );
    assert_eq!(playground.count("many").await, 110_000);

    let large = "const text = 'x'.repeat(1_000_000); db.large.insertMany(Array.from({ length: 40 }, (_, _id) => ({ _id, text }))); 1";
    let ran = playground.run(large).await;
    ran.value();
    assert_eq!((ran.started.len(), ran.done[&0].affected), (1, Some(40)));
    assert_eq!(playground.count("large").await, 40);

    // Stops at the first failure, which is in the first of three commands
    let source = "db.large.insertMany(Array.from({ length: 40 }, (_, i) => ({ _id: i === 5 ? 0 : 100 + i, text: 'x'.repeat(1_000_000) })))";
    let ran = playground.run(source).await;
    assert!(matches!(ran.outcome, Err(EngineError::Query { .. })));
    assert_eq!(ran.done[&0].affected, Some(5));
    assert_eq!(playground.count("large").await, 45);
}

/// The shown source leaves the same document as the script did, with its id and all else.
async fn a_made_id_is_stored_as_shown(version: &str) {
    let playground = Playground::start(version).await;
    let carts = playground.driver.database("activity");
    let carts = carts.collection::<Document>("carts");
    let cart = "{ name: 'cart', '10': 1, '0': 'first' }";
    for source in [
        format!("db.carts.insertOne({cart})"),
        format!("db.carts.insertMany([{cart}])"),
        format!("db.carts.bulkWrite([{{ insertOne: {{ document: {cart} }} }}])"),
    ] {
        let ran = playground.run(&source).await;
        ran.value();
        let stored = carts.find_one_and_delete(doc! {}).await.unwrap().unwrap();
        let names: Vec<_> = stored.keys().map(String::as_str).collect();
        assert_eq!(names, ["_id", "0", "10", "name"], "{source}");
        playground.run(&ran.started[0].source).await.value();
        let shown = carts.find_one_and_delete(doc! {}).await.unwrap().unwrap();
        assert_eq!(shown, stored, "{source}");
    }
}

const VALUES: &[(&str, &str)] = &[
    ("1", "int"),
    ("1.5", "double"),
    ("Double(1)", "double"),
    ("NumberInt(1)", "int"),
    ("NumberLong('9007199254740993')", "long"),
    ("NumberDecimal('0.10')", "decimal"),
    ("'text'", "string"),
    ("true", "bool"),
    ("null", "null"),
    ("new Date(0)", "date"),
    ("ISODate('2026-12-01T00:00:00Z')", "date"),
    ("ObjectId('64b1f09a7c3d5e001f8822e7')", "objectId"),
    ("UUID('0f0e0d0c-0b0a-4908-8706-050403020100')", "binData"),
    ("BinData(0, 'AAEC')", "binData"),
    ("Timestamp(1, 2)", "timestamp"),
    ("/a\\/b/i", "regex"),
    ("MinKey()", "minKey"),
    ("MaxKey()", "maxKey"),
    ("Code('f')", "javascript"),
    ("{ b: { c: [1, { d: null }] } }", "object"),
];

async fn values_keep_their_type(version: &str) {
    let playground = Playground::start(version).await;
    for (value, type_name) in VALUES {
        let source = format!(
            "db.values.deleteMany({{}});
            db.values.insertOne({{ _id: 1, value: {value} }});
            const {{ value }} = db.values.findOne({{ value: {{ $type: '{type_name}' }} }});
            db.values.countDocuments({{ $expr: {{ $eq: ['$value', {{ $literal: value }}] }} }})"
        );
        assert_eq!(playground.value(&source).await, Value::Int32(1), "{value}");
    }
}
