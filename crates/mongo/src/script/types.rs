use async_trait::async_trait;
use datawicket_core::value::Value;
use datawicket_js::{HostCall, HostClass, HostError, HostObject, Reply};
use mongodb::bson::{Bson, DateTime, JavaScriptCodeWithScope, doc};

use super::{
    arguments::{Arguments, Given},
    methods::{On, method},
    writes::returned,
};
use crate::{
    catalog::{Literal, literal},
    value::DOUBLE,
};

static TYPES: HostClass = HostClass {
    name: "Types",
    methods: &[
        method("BSONRegExp", &["pattern", "options"]),
        method("BSONSymbol", &["text"]),
        method("BinData", &["subtype", "base64"]),
        method("Code", &["code", "scope"]),
        method("DBRef", &["collection", "id", "database"]),
        method("Decimal128", &["number"]),
        method("Double", &["number"]),
        method("ISODate", &["date"]),
        method("Int32", &["number"]),
        method("Long", &["number"]),
        method("MaxKey", &[]),
        method("MinKey", &[]),
        method("NumberInt", &["number"]),
        method("Timestamp", &["time", "increment"]),
    ],
    member: None,
    next_item: None,
    result: None,
};

/// The types that JavaScript lacks, as global functions. The others come with `datawicket-js`.
pub(super) struct Types;

#[async_trait]
impl HostObject for Types {
    fn class(&self) -> &'static HostClass {
        &TYPES
    }

    async fn call(&self, HostCall { method, arguments }: HostCall) -> Result<Reply, HostError> {
        let mut given = Arguments::of(method, arguments);
        let mut arguments = Vec::new();
        while given.has_more() {
            arguments.push(given.required("a value")?);
        }
        let value = value_of(method, &arguments)
            .ok_or_else(|| On(method).wrong("does not take these arguments"))?;
        let Bson::Double(number) = value else {
            return returned(&value).map(Reply::Value);
        };
        // As a plain number, a whole one would reach the server as an integer
        Ok(Reply::Value(Value::Tagged {
            type_name: DOUBLE.to_owned(),
            text: number.to_string(),
        }))
    }
}

/// `None` when the function does not take these arguments.
fn value_of(name: &str, arguments: &[Bson]) -> Option<Bson> {
    Some(match (name, arguments) {
        ("ISODate", []) => Bson::DateTime(DateTime::now()),
        ("Code", [Bson::String(code)]) => Bson::JavaScriptCode(code.clone()),
        ("Code", [Bson::String(code), Bson::Document(scope)]) => {
            Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: code.clone(),
                scope: scope.clone(),
            })
        }
        ("DBRef", [Bson::String(collection), id]) => doc! { "$ref": collection, "$id": id }.into(),
        ("DBRef", [Bson::String(collection), id, Bson::String(database)]) => {
            doc! { "$ref": collection, "$id": id, "$db": database }.into()
        }
        (name, arguments) => {
            let is_new = false;
            literal(Literal { name, is_new }, arguments)?
        }
    })
}
