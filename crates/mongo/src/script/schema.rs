//! Methods that change collections and indexes.

use datawicket_core::value::Value;
use datawicket_js::{HostError, Reply};
use mongodb::bson::{Bson, Document, doc};

use super::{
    arguments::{Given, Options},
    collection::checked_name,
    methods::On,
    perform::Answer,
    target::{Call, Target, document},
};

const OF_INDEX: [&str; 19] = [
    "2dsphereIndexVersion",
    "background",
    "bits",
    "collation",
    "default_language",
    "expireAfterSeconds",
    "hidden",
    "language_override",
    "max",
    "min",
    "name",
    "partialFilterExpression",
    "sparse",
    "storageEngine",
    "textIndexVersion",
    "unique",
    "v",
    "weights",
    "wildcardProjection",
];
const EVERY_INDEX: &str = "*";

impl Target {
    pub(super) async fn create_index(&self, mut call: Call) -> Result<Reply, HostError> {
        let keys = call.arguments.document("the fields to index")?;
        let mut options = call.arguments.options()?;
        let index = index(keys, &mut options);
        options.end()?;
        let name = name_of(&index);
        let request = self.request(&call, vec![self.index_command(vec![index])]);
        self.run.ask(request, Answer::done(name)).await
    }

    pub(super) async fn create_indexes(&self, mut call: Call) -> Result<Reply, HostError> {
        let keys = call.arguments.array("an array of the fields to index")?;
        let options = call.arguments.options()?;
        let indexes = keys
            .into_iter()
            .map(|keys| {
                let Bson::Document(keys) = keys else {
                    return Err(options.wrong("needs an array of objects"));
                };
                Ok(index(keys, &mut options.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut left = options;
        left.take(&OF_INDEX);
        left.end()?;
        let names = Value::Array(indexes.iter().map(name_of).collect());
        let request = self.request(&call, vec![self.index_command(indexes)]);
        self.run.ask(request, Answer::done(names)).await
    }

    fn index_command(&self, indexes: Vec<Document>) -> Document {
        doc! { "createIndexes": self.collection(), "indexes": indexes }
    }

    pub(super) async fn drop_index(&self, mut call: Call) -> Result<Reply, HostError> {
        let index = call
            .arguments
            .required("the name of an index, or its fields")?;
        call.arguments.end()?;
        if index.as_str() == Some(EVERY_INDEX) {
            return Err(On(call.method).wrong("drops one index. Use dropIndexes"));
        }
        self.send_drop(&call, index).await
    }

    pub(super) async fn drop_indexes(&self, mut call: Call) -> Result<Reply, HostError> {
        let indexes = call.arguments.optional()?;
        call.arguments.end()?;
        self.send_drop(&call, indexes.unwrap_or_else(|| EVERY_INDEX.into()))
            .await
    }

    async fn send_drop(&self, call: &Call, index: Bson) -> Result<Reply, HostError> {
        let command = doc! { "dropIndexes": self.collection(), "index": index };
        let request = self.request(call, vec![command]);
        self.run.ask(request, Answer::done(ok())).await
    }

    pub(super) async fn drop_collection(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let command = doc! { "drop": self.collection() };
        let request = self.request(&call, vec![command]);
        self.run.ask(request, Answer::done(Value::Bool(true))).await
    }

    pub(super) async fn rename_collection(&self, mut call: Call) -> Result<Reply, HostError> {
        let name = checked_name(call.arguments.text("a name")?)?;
        let drop_target = call.arguments.optional()?;
        call.arguments.end()?;
        let database = &self.namespace.database;
        let command = doc! {
            "renameCollection": format!("{database}.{}", self.collection()),
            "to": format!("{database}.{name}"),
            "dropTarget": drop_target.unwrap_or(Bson::Boolean(false)),
        };
        let mut request = self.request(&call, vec![command]);
        "admin".clone_into(&mut request.database);
        self.run.ask(request, Answer::done(ok())).await
    }
}

pub(super) fn ok() -> Value {
    document([("ok", Value::Int32(1))])
}

/// The server needs a name, and everyone makes it in the same way.
fn index(keys: Document, options: &mut Options) -> Document {
    let mut index = doc! { "name": usual_name(&keys), "key": keys };
    index.extend(options.take(&OF_INDEX));
    index
}

fn name_of(index: &Document) -> Value {
    Value::Text(index.get_str("name").unwrap_or_default().to_owned())
}

/// `created_-1_status_1` for `{ created: -1, status: 1 }`.
fn usual_name(keys: &Document) -> String {
    let parts = keys.iter().map(|(field, kind)| match kind.as_str() {
        Some(kind) => format!("{field}_{kind}"),
        None => format!("{field}_{kind}"),
    });
    parts.collect::<Vec<_>>().join("_")
}
