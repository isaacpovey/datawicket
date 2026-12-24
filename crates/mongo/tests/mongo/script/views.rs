//! The server runs a view's own pipeline for whoever reads it, so that counts as part of the
//! command.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use datawicket_core::{
    engine::{Before, EngineError, Matched, Preview, PreviewRequest, Refusal},
    operation::{
        Risk::{self, Change, High, Read},
        Trait::{self, HiddenEffects, NoFilter},
    },
};
use mongodb::bson::{Document, RawDocument, doc};

use super::{Allowing, attempt_on, on_server};
use crate::hostile_server::{documents, name_of};

/// In every database, `runs` has JavaScript, `over` reads it and `plain` reads `carts`.
fn listed(name: &str) -> Option<Document> {
    let run = doc! { "$function": { "body": "function() {}", "args": [], "lang": "js" } };
    let options = match name {
        "runs" => doc! { "viewOn": "carts", "pipeline": [{ "$set": { "a": run } }] },
        "over" => doc! { "viewOn": "runs", "pipeline": [] },
        "plain" => doc! { "viewOn": "carts", "pipeline": [{ "$match": { "a": 1 } }] },
        "carts" | "users" => return Some(doc! { "name": name, "type": "collection" }),
        _ => return None,
    };
    Some(doc! { "name": name, "type": "view", "options": options })
}

fn views(command: &RawDocument) -> Document {
    assert_eq!(name_of(command), "listCollections");
    let filter = command.get_document("filter").unwrap();
    let names = filter.get_document("name").unwrap().get_array("$in");
    let names = names.unwrap().into_iter().map(|name| name.unwrap());
    documents(
        names
            .filter_map(|name| listed(name.as_str().unwrap()))
            .collect(),
    )
}

/// How often the server is asked before the gate is.
type Trips = usize;

const OPERATIONS: &[(Risk, &[Trait], Trips, &[&str])] = &[
    (
        Read,
        &[],
        0,
        &["db.carts.getIndexes()", "db.runCommand({ ping: 1 })"],
    ),
    (
        Change,
        &[],
        0,
        &[
            "db.carts.insertOne({ a: 1 })",
            "db.carts.updateMany({ a: 1 }, { $set: { a: 2 } })",
            "db.carts.deleteOne({ a: 1 })",
        ],
    ),
    (
        Read,
        &[],
        1,
        &[
            "db.carts.findOne()",
            "db.missing.countDocuments()",
            "db.carts.aggregate([{ $lookup: { from: 'users', as: 'u' } }, { $unionWith: 'missing' }])",
        ],
    ),
    (
        Read,
        &[],
        2,
        &["db.carts.aggregate([{ $unionWith: { db: 'other', coll: 'carts' } }])"],
    ),
    // Whether it is a view, its pipeline, and the same for what it reads
    (Read, &[], 3, &["db.plain.find()"]),
    (
        Change,
        &[HiddenEffects],
        2,
        &[
            "db.runs.find()",
            "db.runs.find({ a: 1 }).count()",
            "db.runs.find().explain()",
            "db.runs.findOne()",
            "db.runs.countDocuments()",
            "db.runs.estimatedDocumentCount()",
            "db.runs.distinct('a')",
            "db.runs.aggregate([])",
            "db.runs.aggregate([{ $merge: 'copy' }])",
            "db.getSiblingDB('other').runs.findOne()",
            "db.carts.aggregate([{ $lookup: { from: 'runs', as: 'r' } }])",
            "db.carts.aggregate([{ $graphLookup: { from: 'runs', as: 'r' } }])",
            "db.carts.aggregate([{ $facet: { a: [{ $unionWith: 'runs' }] } }])",
            "db.carts.aggregate([{ $lookup: { from: 'users', pipeline: [{ $unionWith: { coll: 'runs' } }], as: 'r' } }])",
            "db.runCommand({ find: 'runs' })",
            "db.runCommand({ aggregate: 'runs', pipeline: [], cursor: {} })",
            "db.runCommand({ count: 'runs' })",
            "db.runCommand({ distinct: 'runs', key: 'a' })",
            "db.runCommand({ explain: { find: 'runs' } })",
        ],
    ),
    (
        Change,
        &[HiddenEffects],
        3,
        &[
            "db.over.find()",
            "db.getSiblingDB('a').x.aggregate([{ $unionWith: { db: 'other', coll: 'runs' } }])",
        ],
    ),
    (
        High,
        &[HiddenEffects, NoFilter],
        2,
        &["db.runs.aggregate([{ $out: 'copy' }])"],
    ),
];

#[tokio::test]
async fn javascript_in_a_view_counts() {
    let sent = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&sent);
    let session = on_server(move |command| {
        count.fetch_add(1, Ordering::Relaxed);
        views(command)
    })
    .await;
    for (risk, traits, trips, sources) in OPERATIONS {
        let expected = (*risk, BTreeSet::from_iter(traits.iter().copied()), *trips);
        for source in *sources {
            let asked = attempt_on(&*session, source).await.asked;
            assert_eq!(asked.len(), 1, "{source}");
            let found = (
                asked[0].risk,
                asked[0].traits.clone(),
                sent.swap(0, Ordering::Relaxed),
            );
            assert_eq!(found, expected, "{source}");
        }
    }
}

#[tokio::test]
async fn a_view_that_cannot_be_checked_counts_too() {
    let refused = || doc! { "ok": 0, "code": 13, "codeName": "Unauthorized", "errmsg": "no" };
    let only_names = move |command: &RawDocument| match command.get_bool("nameOnly") {
        Ok(true) => views(command),
        _ => refused(),
    };
    for (session, name) in [
        (on_server(only_names).await, "plain"),
        (on_server(move |_| refused()).await, "carts"),
    ] {
        let source = format!("db.{name}.findOne()");
        let asked = attempt_on(&*session, &source).await.asked;
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].risk, Change);
        assert_eq!(asked[0].traits, BTreeSet::from([HiddenEffects]));
    }
}

/// Its reads run the JavaScript of a view, which could write.
#[tokio::test]
async fn a_preview_only_reads_whatever_the_gate_allows() {
    let session = on_server(views).await;
    let change = attempt_on(&*session, "db.runs.deleteMany({ a: 1 })").await;
    let request = PreviewRequest {
        operation: change.asked.into_iter().next().unwrap(),
        database: None,
        before: Before::OnlyReads,
        gate: Arc::new(Allowing::default()),
    };
    let refused = session.preview(request).await;
    assert_eq!(refused.unwrap_err(), EngineError::Refused(Refusal::Denied));
}

#[tokio::test]
async fn a_preview_of_what_comes_after_a_change_asks_the_server_nothing() {
    let session = on_server(views).await;
    let change = attempt_on(&*session, "db.carts.deleteMany({ a: 1 })").await;
    let gate = Arc::new(Allowing::default());
    let request = PreviewRequest {
        operation: change.asked.into_iter().next().unwrap(),
        database: None,
        before: Before::MayChange,
        gate: gate.clone(),
    };
    let preview = session.preview(request).await.unwrap();
    assert_eq!(preview, Preview::without_rows(Matched::DependsOnEarlier));
    assert_eq!(*gate.0.lock().unwrap(), Vec::<String>::new());
}
