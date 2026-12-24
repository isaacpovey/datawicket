use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

use datawicket_core::{
    catalog::{
        CatalogObject, CompletionObject, Enforces, Field, IndexKey, ObjectDetail, ObjectKind,
        ObjectRef, RelationSource, ValueRange,
    },
    engine::{EngineError, Session},
    value::Value,
};

use datawicket_mongo::to_value;
use mongodb::bson::{Bson, Document, RawDocument, bson, doc};

use super::{
    on_each_version,
    server::{Access, Server, ready},
    views::view,
};
use crate::support::{direct, target};

on_each_version!(
    the_seed_looks_like_the_mock_up,
    every_kind_of_collection,
    guesses_need_eight_of_ten,
    ranges_are_in_the_order_of_the_server,
    a_million_documents,
);

pub fn object(kind: ObjectKind, path: [&str; 2]) -> ObjectRef {
    ObjectRef {
        kind,
        path: path.map(str::to_owned).to_vec(),
    }
}

pub fn collection(name: &str) -> ObjectRef {
    object(ObjectKind::Collection, ["activity", name])
}

pub fn field<'a>(detail: &'a ObjectDetail, path: &[&str]) -> &'a Field {
    let mut fields = detail.fields.iter();
    fields.find(|field| field.path == path).unwrap()
}

fn types(field: &Field) -> Vec<&str> {
    field.types.iter().map(|it| it.name.as_str()).collect()
}

fn paths(detail: &ObjectDetail) -> Vec<String> {
    detail.fields.iter().map(|it| it.path.join(".")).collect()
}

#[track_caller]
fn assert_near(share: f64, expected: f64) {
    // Five times how far a sample of 1,000 usually is from the truth, or more
    let is_near = (share - expected).abs() < 0.03 + expected * (1.0 - expected) * 0.3;
    assert!(is_near, "{share} is not about {expected}");
}

const CART_FIELDS: [&str; 13] = [
    "_id",
    "userId",
    "status",
    "total",
    "items",
    "items.sku",
    "items.qty",
    "items.price",
    "shipping",
    "shipping.country",
    "shipping.method",
    "coupon",
    "updatedAt",
];

async fn the_seed_looks_like_the_mock_up(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.seed().await;
    let session = ready(direct(target(vec![server.address().await])), None).await;

    let carts = session.describe(&collection("carts")).await.unwrap();
    assert_eq!(carts.sampled_documents, Some(1000));
    // Which optional field comes first depends on the documents in the sample
    let found = BTreeSet::from_iter(paths(&carts));
    assert_eq!(found, CART_FIELDS.map(str::to_owned).into());
    let total = field(&carts, &["total"]);
    assert_eq!(types(total), ["double", "string"]);
    assert_near(total.types[0].share, 0.97);
    assert_near(total.types[1].share, 0.03);
    assert_eq!(carts.estimated_rows, Some(21_000));
    assert!(carts.size_bytes > Some(0));
    let presence = |path: &[&str]| field(&carts, path).presence;
    for path in [&["_id"][..], &["total"], &["items", "sku"]] {
        assert!((presence(path) - 1.0).abs() < f64::EPSILON);
    }
    let country = presence(&["shipping", "country"]);
    assert!((country - presence(&["shipping"])).abs() < f64::EPSILON);
    let mixed = total.mixed.as_ref().unwrap();
    assert_eq!(
        (&*mixed.usual, &*mixed.others),
        ("number", &["string".to_owned()][..])
    );
    assert_near(mixed.missed, 0.03);
    assert_near(presence(&["coupon"]), 0.12);
    assert_near(presence(&["shipping"]), 0.84);
    assert_near(presence(&["shipping", "method"]), 0.71);
    assert_eq!(types(field(&carts, &["items"])), ["array of object"]);
    let coupon = &field(&carts, &["coupon"]).examples;
    assert_eq!(coupon, &[Value::Text("WINTER10".to_owned())]);

    indexes_and_relations(&carts);
    listed_with_storage(&server, &*session).await;
    completes(&*session).await;
    smallest_and_largest(&server, &*session).await;
}

/// The mock-up shows the range of the whole collection, so this reads the few carts around it.
async fn smallest_and_largest(server: &Server, session: &dyn Session) {
    server
        .script(
            "db.createView('around', 'carts', [{ $match: { $or: [
               { total: { $lt: 10 } }, { total: { $gt: 5000 } },
             ] } }])",
        )
        .await;
    let around = session.describe(&view("around")).await.unwrap();
    assert!(around.sampled_documents < Some(1000));
    let range = |path: &[&str]| field(&around, path).range.clone();
    assert_eq!(
        range(&["total"]),
        Some(ValueRange {
            smallest: Value::Double(0.0),
            largest: Value::Double(18420.0),
        })
    );
    assert!(matches!(
        range(&["updatedAt"]),
        Some(ValueRange {
            smallest: Value::TimestampTz(first),
            largest: Value::TimestampTz(last),
        }) if first < last
    ));
    assert_eq!(range(&["status"]), None);
    assert_eq!(range(&["shipping"]), None);
}

fn indexes_and_relations(carts: &ObjectDetail) {
    let indexes = carts.indexes.as_ref().unwrap();
    let names: Vec<_> = indexes.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names, ["_id_", "userId_1", "status_1_updatedAt_-1"]);
    let by_status = &indexes[2];
    assert_eq!(by_status.summary, "{ status: 1, updatedAt: -1 }");
    let on = ["status", "updatedAt"].map(|field| IndexKey::Field(field.to_owned()));
    assert_eq!(by_status.keys, on);
    let [relation] = carts.relations.as_slice() else {
        panic!("{:?}", carts.relations);
    };
    assert_eq!(relation.from_fields, ["userId"]);
    assert_eq!(relation.to, collection("users"));
    assert_eq!(relation.source, RelationSource::Guessed);
}

async fn listed_with_storage(server: &Server, session: &dyn Session) {
    // Otherwise the sizes still change
    server.script("db.adminCommand({ fsync: 1 })").await;
    let catalog = session.catalog().await.unwrap();
    let listed: Vec<_> = catalog
        .iter()
        .map(|it| (it.object.path.join("."), it.estimated_rows))
        .collect();
    let expected = [
        ("activity", None),
        ("activity.carts", Some(21_000)),
        ("activity.events", Some(60_000)),
        ("activity.sessions", Some(18_000)),
        ("activity.users", Some(8_400)),
    ];
    assert_eq!(listed, expected.map(|(name, rows)| (name.to_owned(), rows)));
    let activity = server.driver().await.database("activity");
    for listed in &catalog[1..] {
        let command = doc! { "collStats": &listed.object.path[1] };
        let stats = activity.run_command(command).await.unwrap();
        let size = stats.get("totalSize").unwrap();
        let size = size.as_i64().or(size.as_i32().map(i64::from));
        assert_eq!(listed.size_bytes, size.map(i64::cast_unsigned));
        assert!(listed.size_bytes > Some(4096));
    }
}

async fn completes(session: &dyn Session) {
    let names = session.completion_data(None).await.unwrap();
    assert_eq!(names.objects.len(), 4);
    assert!(names.objects.iter().all(|it| it.fields.is_empty()));

    let asked = [collection("events"), collection("users")];
    let asked = session.completion_data(Some(&asked)).await.unwrap();
    let fields: Vec<_> = asked.objects.iter().map(|it| it.fields.len()).collect();
    // Of `events`, one for each property that any type of event has
    assert_eq!(fields, [14, 9]);
    let is_sampled = |it: &CompletionObject| it.sampled_documents == Some(1_000);
    assert!(asked.objects.iter().all(is_sampled));
    let from: Vec<_> = asked
        .relations
        .iter()
        .map(|it| it.from_fields.concat())
        .collect();
    assert_eq!(from, ["sessionId", "userId"]);
}

const EVERY_KIND: &str = r#"
const ids = Array.from({ length: 500 }, () => ObjectId());
db.owners.insertMany(ids.map((_id) => ({ _id })));
db.maps.insertMany(ids.map((id, index) => ({
  ownerId: id,
  otherId: ObjectId(),
  "owner.id": id,
  seen: { [`user${index}`]: { at: new Date(index), count: index } },
})));
db.createCollection("rules", {
  validator: { total: { $type: ["double", "string"] } },
  validationLevel: "moderate",
});
db.rules.createIndex({ email: 1 }, { unique: true, partialFilterExpression: { email: { $gt: "" } } });
db.rules.insertOne({ email: "a", total: 1.5 });
for (let run = 0; run < 3; run++) db.rules.find({ email: "a" }).hint("email_1").toArray();
db.createView("open_maps", "maps", [{ $match: { "seen.a": /^b$/i } }, { $limit: NumberLong("5") }]);
db.createView("sorted", "rules", [], { collation: { locale: "en", strength: 2 } });
db.createCollection("readings", { timeseries: { timeField: "at", metaField: "sensor" } });
db.readings.insertMany(ids.map((_, index) => ({ at: new Date(index * 1000), sensor: "a", value: index })));
for (const name of ["a.b", "a b", "it's \"é\"", "stats"]) {
  db.getCollection(name).insertOne({ name });
}
db.getSiblingDB("other").things.insertOne({});
"#;

async fn every_kind_of_collection(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(EVERY_KIND).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;

    let catalog = session.catalog().await.unwrap();
    kinds(&catalog);

    let maps = session.describe(&collection("maps")).await.unwrap();
    assert_eq!(
        paths(&maps),
        [
            "_id",
            "ownerId",
            "otherId",
            "owner.id",
            "seen",
            "seen.*",
            "seen.*.at",
            "seen.*.count"
        ]
    );
    assert_eq!(field(&maps, &["owner.id"]).path.len(), 1);
    let guesses: Vec<_> = maps
        .relations
        .iter()
        .map(|it| it.from_fields.concat())
        .collect();
    assert_eq!(guesses, ["ownerId"]);

    rules(&*session).await;
    views_and_time_series(&*session).await;
    for name in ["a.b", "a b", "it's \"é\"", "stats"] {
        let odd = session.describe(&collection(name)).await.unwrap();
        assert_eq!(
            field(&odd, &["name"]).examples,
            [Value::Text(name.to_owned())]
        );
    }
    let missing = session.describe(&collection("missing")).await;
    assert!(matches!(missing, Err(EngineError::Query { .. })));
    let database = object(ObjectKind::Database, ["activity", "maps"]);
    let refused = session.describe(&database).await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
}

fn kinds(catalog: &[CatalogObject]) {
    let kinds: HashMap<_, _> = catalog
        .iter()
        .map(|it| (it.object.path.join("/"), it))
        .collect();
    assert_eq!(kinds.len(), 2 + 10 + 1);
    let view_listed = kinds["activity/open_maps"];
    assert_eq!(view_listed.object, view("open_maps"));
    assert_eq!(
        (view_listed.estimated_rows, view_listed.size_bytes),
        (None, None)
    );
    let readings = kinds["activity/readings"];
    assert_eq!(readings.object, collection("readings"));
    assert_eq!(readings.estimated_rows, None);
    assert!(readings.size_bytes > Some(0));
}

/// Names say how many different ids there are, and how many of those are owners.
const OWNED: &str = r#"
const ids = Array.from({ length: 10 }, () => ObjectId());
db.owners.insertMany(ids.map((_id) => ({ _id })));
for (const [all, owners] of [[10, 8], [10, 7], [5, 4], [4, 3], [1, 1], [1, 0]]) {
  const documents = ids.slice(0, all).map((id, index) => ({ ownerId: index < owners ? id : ObjectId() }));
  db.getCollection(`owned_${all}_${owners}`).insertMany(documents);
}
"#;

async fn guesses_need_eight_of_ten(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(OWNED).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    for (name, expected) in [
        ("owned_10_8", 1),
        ("owned_10_7", 0),
        ("owned_5_4", 1),
        ("owned_4_3", 0),
        ("owned_1_1", 1),
        ("owned_1_0", 0),
    ] {
        let owned = session.describe(&collection(name)).await.unwrap();
        assert_eq!(owned.relations.len(), expected, "{name}");
    }
}

/// Two of these are in each field, so the server has to say which one is smaller.
const NUMBERS: &str = r#"
const values = [
  NumberDecimal("NaN"), NaN, -Infinity, NumberDecimal("-1E+6000"), NumberLong("-9007199254740993"),
  Double(-9007199254740992), NumberInt(-20), NumberDecimal("-3.5"), Double(-3.25), NumberDecimal("-1E-6000"),
  NumberLong(0), Double(5e-324), NumberDecimal("0.1"), Double(0.1), NumberInt(1),
  NumberDecimal("9007199254740991.5"), Double(9007199254740992), NumberLong("9007199254740993"), Double(1e300),
  NumberDecimal("1E+301"), Infinity, new Date(-1), new Date(5),
];
const fields = values.flatMap((left, first) => values.slice(first + 1).map((right, second) =>
  [`f${first}_${first + 1 + second}`, left, right]));
// NaN of either type is the same value
const pairs = fields.filter(([name]) => name !== "f0_1");
const document = (side) => Object.fromEntries(pairs.map((pair) => [pair[0], pair[side]]));
db.numbers.insertMany([document(1), document(2)]);
"#;

async fn ranges_are_in_the_order_of_the_server(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(NUMBERS).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let numbers = session.describe(&collection("numbers")).await.unwrap();
    let fields: Vec<_> = numbers
        .fields
        .iter()
        .filter(|it| it.path != ["_id"])
        .collect();
    assert_eq!(fields.len(), 23 * 22 / 2 - 1);

    let of_each = |operator: &str| -> Document {
        let one = |field: &&Field| {
            let name = field.path.concat();
            let path = format!("${name}");
            (name, bson!({ operator: path }))
        };
        fields
            .iter()
            .map(one)
            .chain([("_id".to_owned(), Bson::Null)])
            .collect()
    };
    let server_says = async |operator: &str| {
        let group = doc! { "$group": of_each(operator) };
        let activity = server.driver().await.database("activity");
        let numbers = activity.collection::<Document>("numbers");
        let mut answers = numbers.aggregate([group]).await.unwrap();
        assert!(answers.advance().await.unwrap());
        answers.current().to_owned()
    };
    let (smallest, largest) = (server_says("$min").await, server_says("$max").await);
    let value = |answer: &RawDocument, name: &str| to_value(answer.get(name).unwrap().unwrap());
    for field in fields {
        let name = field.path.concat();
        let expected = (
            value(&smallest, &name).unwrap(),
            value(&largest, &name).unwrap(),
        );
        let range = field.range.clone().unwrap();
        // As text, because not a number is not equal to itself
        let found = format!("{:?}", (range.smallest, range.largest));
        assert_eq!(found, format!("{expected:?}"), "{name}");
    }
}

async fn rules(session: &dyn Session) {
    let rules = session.describe(&collection("rules")).await.unwrap();
    let [validator] = rules.constraints.as_slice() else {
        panic!("{:?}", rules.constraints);
    };
    assert_eq!(
        validator.definition,
        "{ validator: { total: { $type: [\"double\", \"string\"] } }, \
         validationLevel: \"moderate\" }"
    );
    let indexes = rules.indexes.unwrap();
    let [id, email] = indexes.as_slice() else {
        panic!("{indexes:?}");
    };
    let unique = Some(Enforces::UniqueValues);
    assert_eq!((id.enforces, email.enforces), (unique, unique));
    let scans = email.scans.unwrap();
    assert_eq!(scans.count, 3);
    let counted_for = time::OffsetDateTime::now_utc() - scans.since.unwrap();
    assert!(counted_for.abs() < time::Duration::HOUR);
    assert_eq!(
        email.summary,
        "{ email: 1 } { partialFilterExpression: { email: { $gt: \"\" } } }"
    );
    assert!(email.size_bytes > Some(0));
    assert_eq!(
        email.definition,
        "db.getSiblingDB(\"activity\").getCollection(\"rules\").createIndex({ email: 1 }, \
         { name: \"email_1\", unique: true, partialFilterExpression: { email: { $gt: \"\" } } })"
    );
}

async fn views_and_time_series(session: &dyn Session) {
    let definition = async |name: &str| session.definition(&view(name)).await.unwrap();
    assert_eq!(
        definition("open_maps").await.unwrap(),
        "db.getSiblingDB(\"activity\").createView(\"open_maps\", \"maps\", [\n  \
         { $match: { \"seen.a\": BSONRegExp(\"^b$\", \"i\") } },\n  \
         { $limit: NumberLong(\"5\") },\n])"
    );
    assert!(
        definition("sorted")
            .await
            .unwrap()
            .contains(", [], { collation: { locale: \"en\"")
    );
    assert_eq!(session.definition(&collection("rules")).await, Ok(None));
    assert_eq!(session.definition(&collection("readings")).await, Ok(None));

    let sorted = session.describe(&view("sorted")).await.unwrap();
    assert_eq!(paths(&sorted), ["_id", "email", "total"]);
    assert_eq!(sorted.indexes, Some(vec![]));
    let readings = session.describe(&collection("readings")).await.unwrap();
    assert_eq!(paths(&readings).len(), 4);
    assert_eq!(readings.sampled_documents, Some(500));
}

/// Made on the server, by a pipeline that writes 1,000 documents for each it reads.
const MILLION: &str = r#"
db.thousand.insertMany(Array.from({ length: 1000 }, (_, first) => ({ first })));
db.thousand.aggregate([
  { $set: { second: { $range: [0, 1000] } } },
  { $unwind: "$second" },
  { $project: {
    _id: { $add: [{ $multiply: ["$first", 1000] }, "$second"] },
    status: "open",
    total: { $multiply: ["$second", 1.5] },
    items: [{ sku: "KT-2201-BLK", qty: "$first" }, { sku: "LM-1022-GRE", qty: "$second" }],
    shipping: { country: "DE", method: "express" },
    updatedAt: { $add: [new Date(0), "$first"] },
  } },
  { $out: "carts" },
], { allowDiskUse: true });
"#;

async fn a_million_documents(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(MILLION).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let carts = collection("carts");

    let mut slowest = Duration::ZERO;
    for _ in 0..5 {
        let started = Instant::now();
        let detail = session.describe(&carts).await.unwrap();
        slowest = slowest.max(started.elapsed());
        assert_eq!(detail.sampled_documents, Some(1000));
        assert_eq!(detail.fields.len(), 10);
    }
    let catalog = session.catalog().await.unwrap();
    assert_eq!(catalog[1].estimated_rows, Some(1_000_000));
    assert!(slowest < Duration::from_secs(2), "took {slowest:?}");
}
