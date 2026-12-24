use datawicket_core::{
    catalog::{Index, IndexKey, ObjectDetail},
    engine::EngineError,
};

use super::{
    catalog::{collection, field},
    on_each_version,
    server::{Access, Server, ready},
    views::view,
};
use crate::support::{direct, target};

on_each_version!(what_indexes_are_on, a_collection_that_became_a_view);

const INDEXES: &str = r#"
db.carts.insertOne({ total: 1, items: [{ sku: 1 }, { sku: 2 }] });
db.carts.insertOne({ items: [{}] });
db.carts.createIndex({ "shipping.country": 1 }, { name: "country", hidden: true });
db.carts.createIndex({ status: 1, subject: "text", "body.notes": "text", total: 1 }, { name: "words" });
db.carts.createIndex({ total: 1 }, { name: "some totals", partialFilterExpression: { total: { $gt: 9 } } });
db.carts.createIndex({ "shipping.$**": 1 }, { name: "inside" });
db.carts.createIndex({ "$**": 1 }, { name: "all" });
db.users.createIndex({ "$**": 1 }, { name: "some", wildcardProjection: { a: { b: 1 }, c: true, _id: 0 } });
db.events.createIndex({ "$**": 1 }, { name: "others", wildcardProjection: { "a.b": Double(0), c: 0, _id: 1 } });
db.events.createIndex({ "$**": "text" }, { name: "every word" });
"#;

fn named<'a>(detail: &'a ObjectDetail, name: &str) -> &'a Index {
    let mut indexes = detail.indexes.iter().flatten();
    indexes.find(|index| index.name == name).unwrap()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn wildcard(only: &[&str], except: &[&str]) -> [IndexKey; 1] {
    let (only, except) = (names(only), names(except));
    [IndexKey::Wildcard { only, except }]
}

async fn what_indexes_are_on(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(INDEXES).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let describe = async |name| session.describe(&collection(name)).await.unwrap();

    let carts = describe("carts").await;
    let sku = field(&carts, &["items", "sku"]);
    assert!((sku.presence - 0.5).abs() < f64::EPSILON);
    assert!(!named(&carts, "country").usable && named(&carts, "all").usable);
    assert!(named(&carts, "some totals").partial && !named(&carts, "all").partial);
    let on = |name: &str| IndexKey::Field(name.to_owned());
    let words = IndexKey::Text(names(&["body.notes", "subject"]));
    assert_eq!(
        named(&carts, "words").keys,
        [on("status"), words, on("total")]
    );
    assert_eq!(named(&carts, "inside").keys, wildcard(&["shipping"], &[]));
    assert_eq!(named(&carts, "all").keys, wildcard(&[], &[]));

    let users = describe("users").await;
    assert_eq!(named(&users, "some").keys, wildcard(&["c", "a.b"], &[]));
    let events = describe("events").await;
    assert_eq!(named(&events, "others").keys, wildcard(&[], &["a.b", "c"]));
    let every_word = [IndexKey::Text(vec![])];
    assert_eq!(named(&events, "every word").keys, every_word);
}

async fn a_collection_that_became_a_view(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let replace = r#"db.carts.insertOne({}); db.createView("totals", "carts", [])"#;
    server.script(replace).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let gone = session.describe(&collection("totals")).await;
    assert!(matches!(gone, Err(EngineError::Query { .. })), "{gone:?}");
    assert!(session.describe(&view("totals")).await.is_ok());
}
