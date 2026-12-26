use std::sync::Arc;

use datawicket_core::{
    browse::{BrowseRequest, PageKey, Sort},
    engine::Session,
    value::Value,
};
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
};

use super::{
    browse::{MIXED, ascending, descending, documents, id, sorted},
    catalog::collection,
    on_each_version,
    server::{Access, Server, ready},
};
use crate::support::{direct, target};

use Index::{Ignored, Used};

on_each_version!(
    an_index_does_not_change_the_pages,
    an_index_that_changes_between_pages,
    a_filter_and_an_index,
    a_page_reads_little,
    only_a_refusal_leads_to_a_full_sort,
);

/// What starts with `plain` has no arrays, and every value several times, in another order than
/// the ids. What starts with `bare` has the same documents and never gets an index.
const COPIES: &str = r#"
const isArray = (path) => ({ $expr: { $isArray: [path] } });
for (const from of ["mixed", "nested"]) {
  for (const offset of [2000, 0, 1000]) {
    db[from].aggregate([
      { $match: { $nor: [isArray("$v"), isArray("$v.n")] } },
      { $set: { _id: { $add: ["$_id", offset] }, odd: { $mod: ["$_id", 2] } } },
      { $merge: "plain_" + from },
    ]);
  }
}
const numbered = [{ a: [5] }, { a: { 0: 3 } }, { a: 1 }, {}, { a: [1, 2] }, { a: { 0: 9 } }];
db.numbered.insertMany(numbered.map((it, _id) => ({ _id, ...it })));
db.createCollection("bare_names", { collation: { locale: "en", strength: 1 } });
for (const name of ["mixed", "nested", "plain_mixed", "plain_nested", "numbered", "names"]) {
  db[name].aggregate([{ $merge: "bare_" + name }]);
}
"#;

const PARTIAL: &str = "{ v: 1 }, { partialFilterExpression: { odd: 1 } }";
const OTHER_COLLATION: &str = "{ name: 1 }, { collation: { locale: 'simple' } }";

/// The collection, the field to sort by, and the index.
const INDEXES: [(&str, &str, &str, Index); 15] = [
    ("plain_mixed", "v", "{ v: 1 }", Used),
    ("plain_mixed", "v", "{ v: -1 }", Used),
    ("plain_mixed", "v", "{ v: 1, odd: 1 }", Used),
    ("plain_nested", "v", "{ v: 1 }", Used),
    ("plain_nested", "v.n", "{ 'v.n': 1 }", Used),
    ("names", "name", "{ name: 1 }", Used),
    ("names", "name", OTHER_COLLATION, Ignored),
    ("mixed", "v", "{ v: 1 }", Ignored),
    ("nested", "v.n", "{ 'v.n': 1 }", Ignored),
    ("numbered", "a.0", "{ 'a.0': 1 }", Ignored),
    ("plain_mixed", "v", "{ odd: 1, v: 1 }", Ignored),
    ("plain_mixed", "v", "{ v: 'hashed' }", Ignored),
    ("plain_mixed", "v", "{ v: 1 }, { sparse: true }", Ignored),
    ("plain_mixed", "v", "{ v: 1 }, { hidden: true }", Ignored),
    ("plain_mixed", "v", PARTIAL, Ignored),
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Index {
    Used,
    Ignored,
}

async fn start(version: &str) -> (Server, Arc<dyn Session>) {
    let server = Server::start(version, Access::Open).await;
    server.script(&format!("{MIXED}{COPIES}")).await;
    // mongosh would store null
    let undefined = (3000..3006).map(|id| doc! { "_id": id, "v": Bson::Undefined, "odd": 1 });
    let database = server.driver().await.database("activity");
    for name in ["plain_mixed", "bare_plain_mixed"] {
        let collection = database.collection::<Document>(name);
        collection.insert_many(undefined.clone()).await.unwrap();
    }
    let session = ready(direct(target(vec![server.address().await])), None).await;
    (server, session)
}

/// The ids on each page and the key of the next one, as text because `NaN` is not equal to
/// itself.
async fn pages(session: &dyn Session, mut request: BrowseRequest) -> Vec<String> {
    let mut pages = vec![];
    loop {
        let page = session.browse(&request).await.unwrap();
        let ids: Vec<_> = documents(&page).iter().map(id).collect();
        pages.push(format!("{ids:?} {:?}", page.next));
        match page.next {
            Some(next) => request.after = Some(next),
            None => return pages,
        }
    }
}

fn on_bare(request: &BrowseRequest) -> BrowseRequest {
    BrowseRequest {
        object: collection(&format!("bare_{}", request.object.path[1])),
        ..request.clone()
    }
}

async fn has_the_pages_of_bare(session: &dyn Session, request: BrowseRequest) {
    let expected = pages(session, on_bare(&request)).await;
    let what = format!("{request:?}");
    assert_eq!(pages(session, request).await, expected, "{what}");
}

fn both_ways(path: &str) -> [Sort; 2] {
    let path: Vec<_> = path.split('.').collect();
    [ascending(&path), descending(&path)]
}

/// What the server examines for one page.
#[derive(Debug, PartialEq)]
struct Examined {
    keys: i64,
    documents: i64,
}

async fn examined(driver: &Client, (session, request): (&dyn Session, &BrowseRequest)) -> Examined {
    let database = driver.database("activity");
    let profile = database.collection::<Document>("system.profile");
    profile.drop().await.unwrap();
    database.run_command(doc! { "profile": 2 }).await.unwrap();
    session.browse(request).await.unwrap();
    database.run_command(doc! { "profile": 0 }).await.unwrap();
    let sum = doc! {
        "_id": null,
        "keys": { "$sum": { "$toLong": "$keysExamined" } },
        "documents": { "$sum": { "$toLong": "$docsExamined" } },
    };
    let name = &request.object.path[1];
    let of_it = doc! { "$match": { "ns": format!("activity.{name}") } };
    let mut sums = profile
        .aggregate([of_it, doc! { "$group": sum }])
        .await
        .unwrap();
    assert!(sums.advance().await.unwrap());
    let sums = sums.deserialize_current().unwrap();
    Examined {
        keys: sums.get_i64("keys").unwrap(),
        documents: sums.get_i64("documents").unwrap(),
    }
}

async fn use_of_index(driver: &Client, page: (&dyn Session, &BrowseRequest)) -> Index {
    let name = &page.1.object.path[1];
    let collection = driver.database("activity").collection::<Document>(name);
    let all = collection.count_documents(doc! {}).await.unwrap();
    let examined = examined(driver, page).await;
    match u64::try_from(examined.documents).unwrap() < all {
        true => Used,
        false => Ignored,
    }
}

async fn an_index_does_not_change_the_pages(version: &str) {
    let (server, session) = start(version).await;
    let driver = server.driver().await;
    for (name, path, index, expected) in INDEXES {
        let create = format!("db.{name}.dropIndexes(); db.{name}.createIndex({index})");
        server.script(&create).await;
        for sort in both_ways(path) {
            let request = sorted(name, sort);
            let used = use_of_index(&driver, (&*session, &request)).await;
            assert_eq!(used, expected, "{create}");
            has_the_pages_of_bare(&*session, request).await;
        }
    }
}

async fn an_index_that_changes_between_pages(version: &str) {
    let (server, session) = start(version).await;
    let on_both = |change: &str| format!("db.plain_mixed.{change}; db.bare_plain_mixed.{change}");
    for sort in both_ways("v") {
        server.script("db.plain_mixed.createIndex({ v: 1 })").await;
        let mut request = sorted("plain_mixed", sort);
        for change in [
            "db.plain_mixed.dropIndexes()".to_owned(),
            "db.plain_mixed.createIndex({ v: 1 })".to_owned(),
            // The first of all in one order, and the last in the other
            on_both("insertOne({ _id: 5000, v: [MinKey(), MaxKey()] })"),
            on_both("deleteOne({ _id: 5000 })"),
        ] {
            let page = session.browse(&request).await.unwrap();
            let expected = session.browse(&on_bare(&request)).await.unwrap();
            assert_eq!(format!("{page:?}"), format!("{expected:?}"));
            request.after = page.next;
            server.script(&change).await;
        }
        has_the_pages_of_bare(&*session, request).await;
        server.script("db.plain_mixed.dropIndexes()").await;
    }
}

async fn a_filter_and_an_index(version: &str) {
    let (server, session) = start(version).await;
    server.script("db.plain_mixed.createIndex({ v: 1 })").await;
    let driver = server.driver().await;
    for sort in both_ways("v") {
        let request = BrowseRequest {
            filter: Some("{ odd: 1 }".to_owned()),
            ..sorted("plain_mixed", sort)
        };
        let used = use_of_index(&driver, (&*session, &request)).await;
        assert_eq!(used, Ignored);
        has_the_pages_of_bare(&*session, request).await;
    }
}

async fn a_page_reads_little(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script(
            r#"
            db.numbers.insertMany(Array.from({ length: 5000 }, (_, _id) => ({
              _id, mixed: (_id * 7919) % 5000, tens: Math.floor(_id / 10), half: _id < 2500 ? "a" : "b",
            })));
            db.numbers.createIndexes([{ mixed: 1 }, { tens: 1 }, { half: 1, _id: 1 }]);
            "#,
        )
        .await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let driver = server.driver().await;
    let half = |name: &str| Value::Text(name.to_owned());
    let [ascending, descending] = [0, 1];
    for (field, way, last) in [
        ("mixed", ascending, None),
        ("mixed", descending, None),
        ("mixed", ascending, Some((Value::Int32(2500), 2500))),
        ("mixed", descending, Some((Value::Int32(2500), 2500))),
        ("tens", ascending, Some((Value::Int32(250), 2508))),
        ("tens", descending, Some((Value::Int32(250), 2501))),
        ("half", ascending, Some((half("a"), 2498))),
        ("half", descending, Some((half("b"), 2501))),
    ] {
        let request = BrowseRequest {
            after: last.map(|(value, id)| PageKey(vec![value, Value::Int32(id)])),
            ..sorted("numbers", both_ways(field)[way].clone())
        };
        let page = session.browse(&request).await.unwrap();
        assert_eq!(documents(&page).len(), 4);
        let examined = examined(&driver, (&*session, &request)).await;
        let is_little = examined.keys <= 60 && examined.documents <= 60;
        assert!(is_little, "{examined:?} for {request:?}");
    }
}

async fn only_a_refusal_leads_to_a_full_sort(version: &str) {
    let server = Server::start(version, Access::FailPoints).await;
    server
        .script("db.carts.insertMany([{ n: 1 }, { n: 2 }]); db.carts.createIndex({ n: 1 })")
        .await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let admin = server.driver().await.database("admin");
    for command in ["explain", "aggregate"] {
        for (code, is_refusal) in [
            (13, true),
            (59, true),
            (115, true),
            (40324, true),
            (50, false),
            (175, false),
            (262, false),
            (11601, false),
        ] {
            // Only the first of the page
            let fail = doc! {
                "configureFailPoint": "failCommand",
                "mode": { "times": 1 },
                "data": { "failCommands": [command], "errorCode": code },
            };
            admin.run_command(fail).await.unwrap();
            let page = session.browse(&sorted("carts", ascending(&["n"]))).await;
            assert_eq!(page.is_ok(), is_refusal, "{command} {code}");
        }
    }
}
