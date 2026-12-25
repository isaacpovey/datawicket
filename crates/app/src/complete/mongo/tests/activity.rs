use std::sync::Arc;

use datawicket_core::{
    catalog::{
        CompletionData, CompletionObject, Field, ObjectKind, ObjectRef, PathKind, TypeShare,
    },
    value::Value,
};

use super::super::{Catalog, Samples, Shape};

/// The database that `db` means.
pub const DATABASE: &str = "activity";

/// The fields with their types, how often they are there, and the values of those with few.
/// `/` stands between the names of a path, because a name can hold a dot.
const COLLECTIONS: &[(&str, &str, &[&str])] = &[
    (
        "activity",
        "carts",
        &[
            "_id objectId 1",
            "userId objectId 1",
            "status string 1 open converted abandoned",
            "total double|string 1",
            "items array|of|object 1",
            "items/sku string 1",
            "items/qty int 1",
            "items/price double 1",
            "shipping object 0.84",
            "shipping/country string 1",
            "shipping/method string 0.85 standard express",
            "coupon string 0.004 it's\"5% it\\n5%",
            "tags array|of|string 0.5 gift new",
            "updatedAt date 1",
        ],
    ),
    (
        "activity",
        "users",
        &[
            "_id objectId 1",
            "email string 1",
            "name string 1",
            "country string 1",
            "plan object 0.98",
            "plan/tier string 1 free team business",
            "plan/seats int 0.622",
            "plan/renewsAt date 0.622",
            "createdAt date 1",
        ],
    ),
    (
        "activity",
        r#"the "5%" \ list"#,
        &["_id objectId 1", "greeting string 1"],
    ),
    (
        "activity",
        "odd names",
        &[
            "_id objectId 1",
            "first_name string 1",
            "first-name string 1",
            "a.b string 1",
            "$price int 1",
            "deep object 1",
            "deep/x.y int 1",
            "deep/z-z int 1",
            "byDay object 1",
            "byDay/* int 1",
            "__proto__ int 1",
            "isVip bool 1 true",
            "level int 1 1 2 3",
        ],
    ),
    ("activity", "fs.files", &["_id objectId 1", "length long 1"]),
    ("activity", "stats", &["_id objectId 1"]),
    ("archive", "orders", &["_id objectId 1", "paid bool 1"]),
];

pub fn collection(database: &str, name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Collection,
        path: vec![database.to_owned(), name.to_owned()],
    }
}

/// The names alone, as they are known before anything is sampled.
pub fn names() -> CompletionData {
    let objects = COLLECTIONS
        .iter()
        .map(|(database, name, _)| CompletionObject {
            object: collection(database, name),
            fields: vec![],
            sampled_documents: None,
        });
    CompletionData {
        objects: objects.collect(),
        ..CompletionData::default()
    }
}

pub fn catalog() -> Catalog {
    Catalog::new(names())
}

pub fn samples() -> Samples {
    samples_of(1_000)
}

pub fn samples_of(documents: u64) -> Samples {
    let samples = sampled(documents).into_iter();
    samples
        .map(|sampled| (sampled.object.clone(), Shape::of(&sampled).map(Arc::new)))
        .collect()
}

pub fn sampled(documents: u64) -> Vec<CompletionObject> {
    let sampled = COLLECTIONS
        .iter()
        .map(|(database, name, fields)| CompletionObject {
            object: collection(database, name),
            fields: fields.iter().map(|it| field(it)).collect(),
            sampled_documents: Some(documents),
        });
    sampled.collect()
}

pub fn field(words: &str) -> Field {
    let mut words = words.split(' ');
    let mut word = || words.next().unwrap();
    let (path, types, presence) = (word(), word(), word().parse().unwrap());
    let types = match types.strip_prefix("array|of|") {
        Some(items) => vec![format!("array of {items}")],
        None => types.split('|').map(str::to_owned).collect(),
    };
    let share = 1. / f64::from(u32::try_from(types.len()).unwrap());
    let is_text = types.iter().any(|it| it.contains("string"));
    let example = |value: &str| match value.parse() {
        _ if is_text => Value::Text(value.replace("\\n", "\n")),
        Ok(number) => Value::Int32(number),
        Err(_) => Value::Bool(value == "true"),
    };
    let examples: Vec<_> = words.map(example).collect();
    Field {
        path: path.split('/').map(str::to_owned).collect(),
        path_kind: PathKind::OneField,
        types: types
            .into_iter()
            .map(|name| TypeShare { name, share })
            .collect(),
        nullable: false,
        default: None,
        in_primary_key: path == "_id",
        presence,
        mixed: None,
        examples: match examples.is_empty() {
            // As many as the sample keeps, so there can be more
            true => (0..5).map(Value::Int32).collect(),
            false => examples,
        },
        range: None,
        allowed_values: vec![],
        comment: None,
    }
}
