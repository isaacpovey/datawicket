use std::num::NonZeroU32;

use datawicket_core::{
    browse::{BrowseRequest, Page, PageContent, PageKey, Sort},
    catalog::{ObjectKind, ObjectRef},
    engine::{EngineError, Session},
    value::Value,
};
use datawicket_mongo::to_value;
use mongodb::{
    Client,
    bson::{Document, RawDocumentBuf, doc},
};

use super::{
    catalog::{collection, object},
    on_each_version,
    server::{Access, Server, ready},
};
use crate::support::{direct, target};

on_each_version!(
    pages_hold_every_document_once,
    documents_that_come_and_go,
    filters_only_read,
    views_have_one_page,
    odd_documents,
    large_values_to_sort_by,
);

/// The documents of `mixed` have a value of every kind, most of them twice, and ids of several
/// kinds.
pub const MIXED: &str = r#"
const values = [
  MinKey(), null, undefined, NaN, -Infinity, -1.5, 0, NumberLong("9007199254740993"),
  Double(9007199254740992), NumberDecimal("0.1"), NumberDecimal("NaN"), Infinity, "", "a", "B", "é",
  {}, { a: 1 }, { $literal: 1 }, "$a", "$$ROOT", BinData(0, "AAEC"), ObjectId("64b1f09a7c3d5e001f8822e7"),
  true, false, new Date(0), new Date(-1), Timestamp(1, 2), /a/i, MaxKey(),
  [3, 1], [[2]], [null, 5], ["a", 0],
];
const documents = values.concat(values).map((v, index) => ({ _id: index, v }));
db.mixed.insertMany(documents.concat([{ _id: 100 }, { _id: 101 }, { _id: 102, v: { n: 1 } }]));
db.mixed.insertOne({ _id: 103, v: [] });
const shapes = [
  ...values, [], [[]], [[], 1], [[[2]]], { n: [] }, { n: [2, 1] }, { n: [[1]] }, { n: null }, { n: undefined },
  { n: { m: 1 } }, { n: [{ m: 2 }, { m: 0 }] }, { n: [{}, 3] }, { n: { m: [] } }, { n: { m: [4, null] } },
  [{ n: 1 }, { n: 3 }], [{ n: 2 }, {}], [{ n: [] }, { n: 9 }], [{ n: [5, 0] }, 7], [[{ n: 1 }]], [{ n: { m: 1 } }, null],
];
db.nested.insertMany(shapes.concat(shapes).map((v, index) => ({ _id: index, v })).concat([{ _id: -1 }]));
db.ids.insertMany([1, 2.5, NaN, "a", "b", { a: 1 }, true, null, new Date(5), ObjectId(), UUID(), NumberLong(7), MinKey(), MaxKey()]
  .map((_id) => ({ _id })));
db.createCollection("names", { collation: { locale: "en", strength: 1 } });
db.names.insertMany(["a", "A", "b", "B", "á", "c", "C"].map((name, _id) => ({ _id, name })));
db.names.insertMany(["x", "Y", "z"].map((_id) => ({ _id })));
"#;

struct Pages<'a> {
    session: &'a dyn Session,
    request: BrowseRequest,
}

pub fn request(name: &str, limit: u32) -> BrowseRequest {
    BrowseRequest {
        object: collection(name),
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

pub fn ascending(path: &[&str]) -> Sort {
    Sort {
        path: path.iter().map(|name| (*name).to_owned()).collect(),
        descending: false,
    }
}

pub fn descending(path: &[&str]) -> Sort {
    Sort {
        descending: true,
        ..ascending(path)
    }
}

pub fn sorted(name: &str, sort: Sort) -> BrowseRequest {
    BrowseRequest {
        sort: Some(sort),
        ..request(name, 4)
    }
}

pub fn documents(page: &Page) -> &[Value] {
    match &page.content {
        PageContent::Documents(documents) => documents,
        PageContent::Rows { .. } => panic!("not documents"),
    }
}

pub fn id(document: &Value) -> Value {
    let Value::Document(fields) = document else {
        panic!("{document:?}");
    };
    fields
        .iter()
        .find(|(name, _)| name == "_id")
        .unwrap()
        .1
        .clone()
}

impl Pages<'_> {
    /// The ids on the next page.
    async fn next(&mut self) -> Vec<Value> {
        let page = self.session.browse(&self.request).await.unwrap();
        let ids: Vec<_> = documents(&page).iter().map(id).collect();
        assert!(ids.len() <= 4);
        self.request.after = page.next;
        ids
    }

    /// The ids on every page.
    async fn all(mut self) -> Vec<Value> {
        let mut ids = self.next().await;
        while self.request.after.is_some() {
            ids.extend(self.next().await);
        }
        ids
    }
}

async fn in_order(driver: &Client, (name, sort): (&str, Document)) -> Vec<Value> {
    let collection = driver
        .database("activity")
        .collection::<RawDocumentBuf>(name);
    let mut found = collection.find(doc! {}).sort(sort).await.unwrap();
    let mut ids = vec![];
    while found.advance().await.unwrap() {
        ids.push(id(&to_value(found.current().into()).unwrap()));
    }
    ids
}

fn text(ids: &[Value]) -> Vec<String> {
    ids.iter().map(|id| format!("{id:?}")).collect()
}

async fn pages_hold_every_document_once(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(MIXED).await;
    let driver = server.driver().await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let session = &*session;

    for (name, path) in [
        ("mixed", "v"),
        ("mixed", "v.n"),
        ("nested", "v"),
        ("nested", "v.n"),
        ("nested", "v.n.m"),
        ("ids", "_id"),
        ("ids", "_id.a"),
        ("names", "name"),
        ("names", "_id"),
    ] {
        let path: Vec<_> = path.split('.').collect();
        for (sort, sign) in [(ascending(&path), 1), (descending(&path), -1)] {
            let request = sorted(name, sort);
            let paged = Pages { session, request }.all().await;
            let sort = doc! { path.join("."): sign, "_id": sign };
            let expected = in_order(&driver, (name, sort)).await;
            assert_eq!(text(&paged), text(&expected), "{name} {path:?} {sign}");
        }
    }
    let request = request("ids", 4);
    let newest_first = Pages { session, request }.all().await;
    let expected = in_order(&driver, ("ids", doc! { "_id": -1 })).await;
    assert_eq!(text(&newest_first), text(&expected));
}

async fn documents_that_come_and_go(version: &str) {
    let server = Server::start(version, Access::Open).await;
    let driver = server.driver().await;
    let numbers = driver
        .database("activity")
        .collection::<Document>("numbers");
    let halves = (0..12).map(|number| doc! { "_id": number, "half": number / 2 });
    numbers.insert_many(halves).await.unwrap();
    let session = ready(direct(target(vec![server.address().await])), None).await;

    let mut pages = Pages {
        session: &*session,
        request: sorted("numbers", ascending(&["half"])),
    };
    let ids = |ids: [i32; 4]| ids.map(Value::Int32).to_vec();
    assert_eq!(pages.next().await, ids([0, 1, 2, 3]));
    // The document that the next page starts after, one before it and one behind it
    let gone = doc! { "_id": { "$in": [0, 3, 5] } };
    numbers.delete_many(gone).await.unwrap();
    let new = [doc! { "_id": -1, "half": 0 }, doc! { "_id": 20, "half": 1 }];
    numbers.insert_many(new).await.unwrap();
    assert_eq!(pages.next().await, ids([20, 4, 6, 7]));

    let foreign = |values: Vec<Value>| BrowseRequest {
        after: Some(PageKey(values)),
        ..sorted("numbers", ascending(&["half"]))
    };
    for key in [vec![], vec![Value::Int32(1)], vec![Value::Int32(1); 3]] {
        let refused = session.browse(&foreign(key)).await;
        assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    }
    // Like everything else in a key, this is a value and not something to work out
    let holding = |name: &str, value| Value::Document(vec![(name.to_owned(), value)]);
    let key = holding("value", holding("$add", Value::Int32(1)));
    let page = session.browse(&foreign(vec![key, Value::Int32(0)])).await;
    assert_eq!(documents(&page.unwrap()), []);
}

async fn filters_only_read(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script("db.carts.insertMany([{ _id: 1, total: 5, at: new Date(5) }, { _id: 2, total: '5' }, { _id: 3 }])")
        .await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let browse = async |filter: &str| {
        let request = BrowseRequest {
            filter: Some(filter.to_owned()),
            ..sorted("carts", ascending(&["_id"]))
        };
        let page = session.browse(&request).await?;
        Ok::<_, EngineError>(documents(&page).iter().map(id).collect::<Vec<_>>())
    };
    for (filter, ids) in [
        ("{}", vec![1, 2, 3]),
        ("{ total: { $type: 'string' } } // text", vec![2]),
        ("{ at: ISODate('1970-01-01T00:00:00.005Z') }", vec![1]),
        ("{ total: /^5$/ }", vec![2]),
        (
            "{ $expr: { $eq: [{ $type: '$total' }, 'missing'] } }",
            vec![3],
        ),
    ] {
        let ids: Vec<_> = ids.into_iter().map(Value::Int32).collect();
        assert_eq!(browse(filter).await, Ok(ids), "{filter}");
    }
    for filter in [
        "{ $where: 'true' }",
        "{ $or: [{ _id: 1 }, { $where: 'sleep(1)' }] }",
        "{ $expr: { $function: { body: 'function() { return true }', args: [], lang: 'js' } } }",
        "{ $expr: { $eq: [1, { $accumulator: {} }] } }",
    ] {
        let refused = browse(filter).await;
        assert!(matches!(refused, Err(EngineError::Refused(_))), "{filter}");
    }
    let position = |answer| match answer {
        Err(EngineError::Query { position, .. }) => position,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        position(browse("{ total: db.dropDatabase() }").await),
        Some(9)
    );
    assert_eq!(position(browse("{ total: { $nope: 1 } }").await), None);
}

async fn views_have_one_page(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script(
            "db.carts.insertMany(Array.from({ length: 9 }, (_, _id) => ({ _id })));
             db.createView('same', 'carts', [{ $set: { _id: 1 } }]);
             db.createCollection('readings', { timeseries: { timeField: 'at' } });
             db.readings.insertMany(Array.from({ length: 9 }, (_, n) => ({ _id: 1, n, at: new Date(n) })));",
        )
        .await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let same: ObjectRef = object(ObjectKind::View, ["activity", "same"]);
    for request in [
        request("readings", 4),
        sorted("readings", ascending(&["_id"])),
        BrowseRequest {
            object: same.clone(),
            ..request("", 4)
        },
        BrowseRequest {
            object: same,
            ..sorted("", descending(&["_id"]))
        },
    ] {
        let page = session.browse(&request).await.unwrap();
        assert_eq!(documents(&page).len(), 4);
        assert_eq!(page.next, Some(PageKey(vec![])));
        assert_eq!(page.order_at_first, None);
        let after = page.next;
        let refused = session.browse(&BrowseRequest { after, ..request }).await;
        assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    }
}

async fn odd_documents(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script(
            r#"db.getCollection("a.b c").insertOne({ _id: 1 });
               db.large.insertMany(Array.from({ length: 4 }, (_, _id) => ({ _id, text: "x".repeat(7e6) })));"#,
        )
        .await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let odd = session.browse(&request("a.b c", 4)).await.unwrap();
    assert_eq!((documents(&odd).len(), odd.next), (1, None));
    assert_eq!(odd.order_at_first, Some(descending(&["_id"])));

    // Two of these fit in a page
    let session = &*session;
    let large = || Pages {
        session,
        request: request("large", 4),
    };
    let first = session.browse(&large().request).await.unwrap();
    assert_eq!(documents(&first).len(), 2);
    assert_eq!(large().all().await.len(), 4);

    for path in [&[][..], &[""], &["a.b"], &["$a"], &["a", "\0"]] {
        let refused = session.browse(&sorted("large", ascending(path))).await;
        assert!(
            matches!(refused, Err(EngineError::Unsupported(_))),
            "{path:?}"
        );
    }
}

/// Each document is more than half as large as the server lets one be, and nearly all of it is
/// the value to sort by.
async fn large_values_to_sort_by(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server
        .script(
            r#"for (const [_id, size] of [9, 15.9, 9, 9, 15.9].entries())
                 db.large.insertOne({ _id, text: "x".repeat(size * 1024 * 1024) });
               for (const [n, size] of [9, 12, 9, 9, 12].entries())
                 db.large_ids.insertOne({ _id: { name: "x".repeat(size * 1024 * 1024), n } });"#,
        )
        .await;
    let session = &*ready(direct(target(vec![server.address().await])), None).await;
    for index in ["", "db.large.createIndex({ text: 1 })"] {
        server.script(index).await;
        for (sort, expected) in [
            (ascending(&["text"]), [0, 2, 3, 1, 4]),
            (descending(&["text"]), [4, 1, 3, 2, 0]),
        ] {
            let request = sorted("large", sort);
            let ids = Pages { session, request }.all().await;
            assert_eq!(ids, expected.map(Value::Int32));
        }
    }
    for (sort, expected) in [
        (ascending(&["_id", "name"]), [0, 2, 3, 1, 4]),
        (descending(&["_id", "name"]), [4, 1, 3, 2, 0]),
    ] {
        let request = sorted("large_ids", sort);
        let ids = Pages { session, request }.all().await;
        let numbers: Vec<_> = ids.iter().map(number_inside).collect();
        assert_eq!(numbers, expected.map(Value::Int32));
    }
}

fn number_inside(id: &Value) -> Value {
    let Value::Document(fields) = id else {
        panic!("{id:?}");
    };
    fields.last().unwrap().1.clone()
}
