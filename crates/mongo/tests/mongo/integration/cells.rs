//! Counts, and the filters that are made from the value of a field.

use datawicket_core::{
    browse::{BrowseRequest, Condition, CountRequest, FilterRequest, PageContent, Test},
    engine::{EngineError, Session},
    value::Value,
};

use super::{
    browse::request,
    catalog::collection,
    on_each_version,
    server::{Access, Server, ready},
    views::{VIEWS, view},
};
use crate::support::{direct, target};

on_each_version!(exact_counts, the_value_of_a_field_as_a_filter);

async fn exact_counts(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(VIEWS).await;
    let session = ready(direct(target(vec![server.address().await])), None).await;
    let count = async |object, filter: Option<&str>| {
        let filter = filter.map(str::to_owned);
        session.count(&CountRequest { object, filter }).await
    };
    let carts = || collection("carts");
    for (object, filter, expected) in [
        (carts(), None, 2),
        (carts(), Some("{ total: { $gt: 5 } } // large"), 1),
        (carts(), Some("{ total: 6 }"), 0),
        (view("plain"), Some("{ _id: 1 }"), 1),
    ] {
        assert_eq!(count(object, filter).await, Ok(expected), "{filter:?}");
    }
    for (object, filter) in [
        (carts(), "{ $where: 'true' }"),
        (
            carts(),
            "{ $expr: { $function: { body: 'function() { return true }', args: [], lang: 'js' } } }",
        ),
        (view("runs"), "{}"),
        (view("over"), "{}"),
    ] {
        let refused = count(object, Some(filter)).await;
        assert!(matches!(refused, Err(EngineError::Refused(_))), "{filter}");
    }
    let unknown = count(carts(), Some("{ $nope: 1 }")).await;
    assert!(matches!(unknown, Err(EngineError::Query { .. })));
    let missing = count(collection("missing"), None).await;
    assert!(matches!(missing, Err(EngineError::Query { .. })));
}

/// Each `_id` has a value that is equal to none of the others, or none.
const VALUES: &str = r#"
const values = [
  null, NaN, Infinity, -Infinity, -1.5, Double(3), NumberLong("9007199254740993"), NumberInt(7),
  NumberDecimal("0.1"), NumberDecimal("1E+6000"), "it's \\ \"odd\"\n $1", "", "$a", ObjectId("64b1f09a7c3d5e001f8822e7"),
  true, false, new Date(-1), new Date(253402300800000), Timestamp(1, 2), /^a\/"b/i, MinKey(), MaxKey(),
  BinData(0, "AAEC"), UUID("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
  {}, { $gt: 1 }, { "a.b": [1], c: { d: null } }, [], ["b", { $in: [2] }], [[]], [/x/],
];
db.values.insertMany(values.map((value, _id) => ({ _id, inside: { "a b": value } })));
db.values.insertOne({ _id: 100 });
db.values.insertOne({ _id: 101, inside: 5 });
"#;

fn inside(test: Test) -> Condition {
    Condition {
        path: vec!["inside".to_owned(), "a b".to_owned()],
        test,
    }
}

fn all_of(conditions: Vec<Condition>) -> FilterRequest {
    FilterRequest {
        within: None,
        conditions,
    }
}

async fn found(session: &dyn Session, asked: &FilterRequest) -> Vec<Value> {
    let filter = Some(session.filter_source(asked).unwrap());
    let count = CountRequest {
        object: collection("values"),
        filter: filter.clone(),
    };
    let page = BrowseRequest {
        filter,
        ..request("values", 200)
    };
    let PageContent::Documents(documents) = session.browse(&page).await.unwrap().content else {
        panic!("not documents");
    };
    let counted = session.count(&count).await;
    assert_eq!(counted, Ok(documents.len().try_into().unwrap()));
    documents
}

fn field(document: &Value, name: &str) -> Option<Value> {
    let Value::Document(fields) = document else {
        return None;
    };
    let field = fields.iter().find(|(its, _)| its == name)?;
    Some(field.1.clone())
}

async fn the_value_of_a_field_as_a_filter(version: &str) {
    let server = Server::start(version, Access::Open).await;
    server.script(VALUES).await;
    let session = &*ready(direct(target(vec![server.address().await])), None).await;
    let everything = found(
        session,
        &all_of(vec![inside(Test::IsNot(Value::Text("no".to_owned())))]),
    )
    .await;
    assert_eq!(everything.len(), 33);
    for document in &everything {
        let Some(value) = field(document, "inside").and_then(|inside| field(&inside, "a b")) else {
            continue;
        };
        let same = found(session, &all_of(vec![inside(Test::Is(value.clone()))])).await;
        let expected = match (&value, field(document, "_id")) {
            // Also where there is no such field
            (Value::Null, _) => 3,
            // Also in the array that holds an empty one
            (Value::Array(items), _) if items.is_empty() => 2,
            _ => 1,
        };
        assert_eq!(same.len(), expected, "{value:?}");
        assert!(
            same.iter()
                .any(|it| field(it, "_id") == field(document, "_id")),
            "{value:?}"
        );
        let others = found(session, &all_of(vec![inside(Test::IsNot(value.clone()))])).await;
        assert_eq!(others.len(), 33 - expected, "{value:?}");
        assert!(!others.iter().any(|it| {
            same.iter()
                .any(|same| field(same, "_id") == field(it, "_id"))
        }));
    }
    let types =
        |names: &[&str]| Test::HasType(names.iter().map(|name| (*name).to_owned()).collect());
    let texts = found(session, &all_of(vec![inside(types(&["string", "symbol"]))])).await;
    // Three, and an array that holds one
    assert_eq!(texts.len(), 4);
    let request = FilterRequest {
        within: session
            .filter_source(&all_of(vec![inside(types(&["string"]))]))
            .ok(),
        conditions: vec![inside(Test::IsNot(Value::Text(String::new())))],
    };
    assert_eq!(found(session, &request).await.len(), 3);
}
