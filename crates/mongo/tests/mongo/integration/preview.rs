use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use datawicket_core::{
    engine::{Before, EngineError, Gate, Matched, Preview, PreviewRequest, Refusal, RunRequest},
    operation::{Operation, Risk},
    value::Value,
};
use tokio::time::Instant;

use super::{
    on_each_version,
    script::{Playground, UpTo, request},
};

on_each_version!(previews_change_nothing);

impl Playground {
    async fn preview(&self, source: &str) -> Result<Preview, EngineError> {
        self.preview_with(source, UpTo::new(Risk::Read)).await
    }

    async fn preview_with(
        &self,
        source: &str,
        gate: Arc<dyn Gate>,
    ) -> Result<Preview, EngineError> {
        let request = PreviewRequest {
            operation: self.operation(source).await,
            database: None,
            before: Before::OnlyReads,
            gate,
        };
        self.session.preview(request).await
    }

    /// The one that a script asks for, which is what a request for approval holds.
    async fn operation(&self, source: &str) -> Operation {
        let gate = UpTo::new(Risk::Read);
        let run = RunRequest {
            gate: gate.clone(),
            ..request(source)
        };
        self.run_with(run).await;
        gate.asked().remove(0)
    }
}

async fn previews_change_nothing(version: &str) {
    let playground = Playground::start(version).await;
    let fill = "
        db.carts.insertMany(Array.from({ length: 50 }, (_, _id) => ({ _id, n: _id % 2, total: Double(5) })));
        db.getSiblingDB('other').carts.insertOne({ _id: 'x', big: NumberLong('9007199254740993') });
    ";
    playground.run(fill).await.outcome.unwrap();
    let before = playground.fingerprint().await;

    changed_fields(&playground).await;
    counts(&playground).await;
    counts_that_may_not_hold(&playground).await;
    let refused = playground.preview_with("db.carts.deleteMany({})", Arc::new(Refusing));
    assert_eq!(
        refused.await.unwrap_err(),
        EngineError::Refused(Refusal::Denied)
    );
    assert_eq!(playground.fingerprint().await, before);
    as_the_server_does(&playground).await;
    a_slow_count(&playground).await;
}

/// The document, the update, and whether the server refuses it.
const UPDATES: [(&str, &str, bool); 25] = [
    ("n: NumberLong('5')", "$inc: { n: 0.5 }", false),
    ("n: 0.5", "$inc: { n: NumberLong('5') }", false),
    (
        "n: NumberLong('9007199254740993')",
        "$inc: { n: 0.5 }",
        false,
    ),
    ("n: 2147483647", "$inc: { n: 1 }", false),
    ("n: { a: 1 }", "$inc: { 'n.b': 1 }", false),
    ("n: [1]", "$set: { 'n.2': 1 }", false),
    ("n: { b: { c: 3 } }", "$set: { 'n.b': 1 }", false),
    ("n: 3", "$unset: { 'n.b': '' }", false),
    ("n: 3", "$inc: { 'n.b': 1 }", true),
    ("n: 3", "$set: { 'n.b': 1 }", true),
    ("n: null", "$set: { 'n.b': 1 }", true),
    ("n: [1]", "$set: { 'n.b': 1 }", true),
    ("n: [1]", "$set: { 'n.01': 1 }", false),
    ("n: [1]", "$set: { 'n.+1': 1 }", true),
    ("n: 1", "$set: { _id: 2 }", true),
    ("n: 1", "$set: { _id: 1 }", false),
    ("n: 1", "$inc: { _id: 1 }", true),
    ("n: 1", "$inc: { _id: 0 }", false),
    ("n: 1", "$unset: { _id: '' }", true),
    ("_id: { b: 1 }", "$set: { '_id.b': 2 }", true),
    ("_id: { b: 1 }", "$set: { '_id.b': 1 }", false),
    ("_id: { b: 1 }", "$set: { '_id.c': 1 }", true),
    ("_id: { b: 1 }", "$unset: { '_id.b': '' }", true),
    ("_id: { b: 1 }", "$unset: { '_id.c': '' }", false),
    ("_id: { b: null }", "$unset: { '_id.b': '' }", true),
];

/// What a preview says about a field is what the server then does with it. It shows the update
/// itself when the server refuses that.
async fn as_the_server_does(playground: &Playground) {
    for (document, update, is_refused) in UPDATES {
        let source = format!("db.one.updateOne({{}}, {{ {update} }})");
        let fill = format!("db.one.deleteMany({{}}); db.one.insertOne({{ _id: 1, {document} }})");
        playground.run(&fill).await.outcome.unwrap();
        let mut preview = playground.preview(&source).await.unwrap();
        let after = preview.sample.remove(0).after.unwrap().remove(1);
        let is_update =
            matches!(&after, Value::Tagged { type_name, .. } if type_name == "expression");
        assert_eq!(is_update, is_refused, "{document} {update}: {after:?}");

        let updated = playground.run(&source).await.outcome;
        assert_eq!(updated.is_err(), is_refused, "{document} {update}");
        // The same change once more would start from what is there now
        let mut now = playground.preview(&source).await.unwrap();
        let now = now.sample.remove(0).before.remove(1);
        assert!(is_refused || now == after, "{document} {update}: {now:?}");
    }
}

async fn changed_fields(playground: &Playground) {
    let gate = UpTo::new(Risk::Read);
    let update = "db.carts.updateMany({ n: 1 }, { $inc: { total: 1 }, $set: { seen: true } })";
    let preview = playground.preview_with(update, gate.clone()).await.unwrap();
    assert_eq!(
        (preview.matched, preview.sample.len()),
        (Matched::Exact(25), 20)
    );
    let after = [Value::Int32(1), Value::Double(6.0), Value::Bool(true)];
    assert_eq!(preview.sample[0].before[1], Value::Double(5.0));
    assert_eq!(preview.sample[0].after.as_deref(), Some(after.as_slice()));
    let asked: Vec<_> = gate.asked().into_iter().map(|it| it.summary).collect();
    assert_eq!(asked, ["find carts", "countDocuments carts"]);

    let source =
        "db.getSiblingDB('other').carts.deleteMany({ big: NumberLong('9007199254740993') })";
    let preview = playground.preview(source).await.unwrap();
    assert_eq!(preview.matched, Matched::Exact(1));
    let row = [
        Value::Text("x".to_owned()),
        Value::Int64(9_007_199_254_740_993),
    ];
    assert_eq!(preview.sample[0].before, row);
}

async fn counts(playground: &Playground) {
    let cases = [
        ("db.carts.deleteMany({})", Matched::Exact(50), 20),
        ("db.carts.deleteOne({})", Matched::Exact(1), 1),
        (
            "db.carts.updateOne({ n: 1 }, { $set: { a: 1 } })",
            Matched::Exact(1),
            1,
        ),
        (
            "db.carts.updateOne({ n: 1 }, { $set: { a: 1 } }, { upsert: true })",
            Matched::Exact(1),
            1,
        ),
        ("db.carts.deleteMany({ n: 7 })", Matched::Exact(0), 0),
        (
            "db.carts.updateOne({ n: 7 }, { $set: { a: 1 } }, { upsert: true })",
            Matched::Unknown,
            0,
        ),
        (
            "db.carts.deleteMany({ $where: 'sleep(100) || true' })",
            Matched::Unknown,
            0,
        ),
        (
            "db.carts.deleteMany({ n: { $near: 1 } })",
            Matched::Unknown,
            0,
        ),
        ("db.carts.drop()", Matched::Unknown, 0),
        ("db.carts.insertOne({})", Matched::Unknown, 0),
    ];
    matches(playground, &cases).await;
}

async fn counts_that_may_not_hold(playground: &Playground) {
    let cases = [
        (
            "db.carts.deleteMany({ $or: [{ _id: 5 }, { status: '$$NOW' }] })",
            Matched::Exact(1),
            1,
        ),
        (
            "db.carts.deleteMany({ $expr: { $or: [{ $eq: ['$_id', 5] }, { $eq: ['$status', { $literal: '$$NOW' }] }] } })",
            Matched::Exact(1),
            1,
        ),
        (
            "db.carts.deleteMany({ $expr: { $or: [{ $eq: ['$_id', 5] }, { $gt: ['$$NOW', ISODate('2999-01-01')] }] } })",
            Matched::WhenCounted(1),
            1,
        ),
        (
            "db.carts.updateMany({ n: 1, $sampleRate: 1 }, { $set: { a: 1 } })",
            Matched::WhenCounted(25),
            20,
        ),
        (
            "db.carts.deleteMany({ $expr: { $lt: [{ $rand: {} }, 2] } })",
            Matched::WhenCounted(50),
            20,
        ),
        (
            "db.carts.updateMany({ $expr: { $eq: ['$n', 1] } }, [{ $set: { at: '$$NOW' } }])",
            Matched::Exact(25),
            20,
        ),
    ];
    matches(playground, &cases).await;
}

/// What each change reaches, and how many documents its preview shows.
async fn matches(playground: &Playground, cases: &[(&str, Matched, usize)]) {
    for (source, matched, rows) in cases {
        let preview = playground.preview(source).await.unwrap();
        assert_eq!(
            (preview.matched, preview.sample.len()),
            (*matched, *rows),
            "{source}"
        );
    }
}

struct Refusing;

#[async_trait]
impl Gate for Refusing {
    async fn admit(&self, _: &Operation) -> Result<(), Refusal> {
        Err(Refusal::Denied)
    }
}

/// The documents are shown even when counting them all takes too long.
async fn a_slow_count(playground: &Playground) {
    let fill = "db.many.insertMany(Array.from({ length: 50_000 }, (_, n) => ({ n })))";
    playground.run(fill).await.outcome.unwrap();
    let slow = "db.many.deleteMany({ $expr: { $gt: [{ $size: { $range: [0, { $add: ['$n', 200000] }] } }, '$n'] } })";
    let started = Instant::now();
    let preview = playground.preview(slow).await.unwrap();
    assert_eq!(
        (preview.matched, preview.sample.len()),
        (Matched::Unknown, 20)
    );
    assert!(started.elapsed() < Duration::from_secs(6));
    assert_eq!(playground.busy().await, 0);
}
