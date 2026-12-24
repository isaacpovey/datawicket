use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::value::Value;
use datawicket_js::{HostCall, HostClass, HostError, HostObject, Reply};
use mongodb::bson::{Bson, Document, RawBsonRef, RawDocument, doc};

use super::{
    arguments::{Given, Options},
    cursor::Cursor,
    ids::add_ids,
    label::is_collection_name,
    methods::{On, method},
    perform::{Answer, count, script_value},
    query::Query,
    run::{Run, stop},
    statements::Reach,
    target::{Call, Target},
    writes::{Change, number},
};
use crate::{catalog::Namespace, error::malformed_answer};

const MEMBER: &str = "member";
/// Options that go into a `find` command as they are.
const OF_FIND: [&str; 13] = [
    "allowDiskUse",
    "batchSize",
    "collation",
    "hint",
    "let",
    "max",
    "maxTimeMS",
    "min",
    "readConcern",
    "returnKey",
    "showRecordId",
    "skip",
    "sort",
];
const OF_AGGREGATE: [&str; 8] = [
    "allowDiskUse",
    "bypassDocumentValidation",
    "collation",
    "hint",
    "let",
    "maxTimeMS",
    "readConcern",
    "writeConcern",
];

pub(super) static COLLECTION: HostClass = HostClass {
    name: "Collection",
    methods: &[
        method("find", &["filter", "projection", "options"]),
        method("findOne", &["filter", "projection", "options"]),
        method("aggregate", &["pipeline", "options"]),
        method("countDocuments", &["filter", "options"]),
        method("estimatedDocumentCount", &["options"]),
        method("distinct", &["field", "filter", "options"]),
        method("getIndexes", &[]),
        method("insertOne", &["document", "options"]),
        method("insertMany", &["documents", "options"]),
        method("updateOne", &["filter", "update", "options"]),
        method("updateMany", &["filter", "update", "options"]),
        method("replaceOne", &["filter", "replacement", "options"]),
        method("deleteOne", &["filter", "options"]),
        method("deleteMany", &["filter", "options"]),
        method("findOneAndUpdate", &["filter", "update", "options"]),
        method("findOneAndReplace", &["filter", "replacement", "options"]),
        method("findOneAndDelete", &["filter", "options"]),
        method("bulkWrite", &["operations", "options"]),
        method("createIndex", &["keys", "options"]),
        method("createIndexes", &["keys", "options"]),
        method("dropIndex", &["index"]),
        method("dropIndexes", &["indexes"]),
        method("drop", &[]),
        method("renameCollection", &["name", "dropTarget"]),
        method("getName", &[]),
        method("getFullName", &[]),
        method("getCollection", &["name"]),
        method("count", &[]),
        method("ensureIndex", &[]),
        method("explain", &[]),
        method("findAndModify", &[]),
        method("getIndices", &[]),
        method("hideIndex", &[]),
        method("initializeOrderedBulkOp", &[]),
        method("initializeUnorderedBulkOp", &[]),
        method("insert", &[]),
        method("mapReduce", &[]),
        method("remove", &[]),
        method("save", &[]),
        method("stats", &[]),
        method("unhideIndex", &[]),
        method("update", &[]),
        method("validate", &[]),
        method("watch", &[]),
    ],
    member: Some(MEMBER),
    next_item: None,
    result: None,
};

/// What to use for a method that mongosh has and a script here does not. `None` for the others.
pub(super) fn instead_of(method: &str) -> Option<&'static str> {
    Some(match method {
        "count" => "Use countDocuments",
        "ensureIndex" => "Use createIndex",
        "explain" => "Use explain() on the cursor, as in find().explain()",
        "findAndModify" => "Use findOneAndUpdate, findOneAndReplace or findOneAndDelete",
        "getIndices" => "Use getIndexes",
        "hideIndex" | "unhideIndex" => "Use db.runCommand({ collMod: … })",
        "initializeOrderedBulkOp" | "initializeUnorderedBulkOp" => "Use bulkWrite",
        "insert" => "Use insertOne or insertMany",
        "mapReduce" => "Use aggregate",
        "remove" => "Use deleteOne or deleteMany",
        "save" => "Use replaceOne with { upsert: true }",
        "stats" => "Use db.runCommand({ collStats: … })",
        "update" => "Use updateOne, updateMany or replaceOne",
        "validate" => "Use db.runCommand({ validate: … })",
        "watch" => "",
        _ => return None,
    })
}

pub(super) struct Collection(pub Target);

pub(super) fn checked_name(name: String) -> Result<String, HostError> {
    match is_collection_name(&name) {
        true => Ok(name),
        false => Err(On("a collection").wrong("cannot have this name")),
    }
}

#[async_trait]
impl HostObject for Collection {
    fn class(&self) -> &'static HostClass {
        &COLLECTION
    }

    async fn call(&self, mut call: HostCall) -> Result<Reply, HostError> {
        let target = &self.0;
        add_ids(&mut call);
        let call = Call::of(call)?;
        // Each future is large, so only the one that runs is kept
        match call.method {
            "insertOne" => Box::pin(target.insert_one(call)).await,
            "insertMany" => Box::pin(target.insert_many(call)).await,
            "updateOne" => Box::pin(target.update(call, Reach::One)).await,
            "updateMany" => Box::pin(target.update(call, Reach::Many)).await,
            "replaceOne" => Box::pin(target.replace_one(call)).await,
            "deleteOne" => Box::pin(target.delete(call, Reach::One)).await,
            "deleteMany" => Box::pin(target.delete(call, Reach::Many)).await,
            "findOneAndUpdate" => Box::pin(target.find_one_and(call, Change::Update)).await,
            "findOneAndReplace" => Box::pin(target.find_one_and(call, Change::Replace)).await,
            "findOneAndDelete" => Box::pin(target.find_one_and(call, Change::Delete)).await,
            "bulkWrite" => Box::pin(target.bulk_write(call)).await,
            "createIndex" => Box::pin(target.create_index(call)).await,
            "createIndexes" => Box::pin(target.create_indexes(call)).await,
            "dropIndex" => Box::pin(target.drop_index(call)).await,
            "dropIndexes" => Box::pin(target.drop_indexes(call)).await,
            "drop" => Box::pin(target.drop_collection(call)).await,
            "renameCollection" => Box::pin(target.rename_collection(call)).await,
            _ => Box::pin(target.read(call)).await,
        }
    }
}

impl Target {
    async fn read(&self, mut call: Call) -> Result<Reply, HostError> {
        match call.method {
            "find" => self.find(&mut call),
            "findOne" => self.find_one(call).await,
            "aggregate" => self.aggregate(call).await,
            "countDocuments" => self.count_documents(call).await,
            "estimatedDocumentCount" => self.estimated_count(call).await,
            "distinct" => self.distinct(call).await,
            "getIndexes" => self.indexes(call).await,
            "getName" => {
                call.arguments.end()?;
                Ok(text(self.collection().to_owned()))
            }
            "getFullName" => {
                call.arguments.end()?;
                let Namespace {
                    database,
                    collection,
                } = &self.namespace;
                Ok(text(format!("{database}.{collection}")))
            }
            // `db.fs.files` is a collection too
            MEMBER | "getCollection" => {
                let name = checked_name(call.arguments.text("a name")?)?;
                call.arguments.end()?;
                let namespace = Namespace {
                    database: self.namespace.database.clone(),
                    collection: format!("{}.{name}", self.collection()),
                };
                let collection = Collection(Self::on(&self.run, namespace)?);
                Ok(Reply::Object(Arc::new(collection)))
            }
            method => Err(On(method).unsupported(instead_of(method).unwrap_or_default())),
        }
    }

    fn find(&self, call: &mut Call) -> Result<Reply, HostError> {
        let (mut command, mut options) = self.find_command(call)?;
        command.extend(options.take(&["limit"]));
        options.end()?;
        let cursor = Cursor::new(Arc::clone(&self.run), self.query(call, command)?);
        Ok(Reply::Object(Arc::new(cursor)))
    }

    fn find_command(&self, call: &mut Call) -> Result<(Document, Options), HostError> {
        let arguments = &mut call.arguments;
        let filter = arguments.filter_or_all()?;
        let projection = arguments.optional()?;
        let mut options = arguments.options()?;
        let mut command = doc! { "find": self.collection(), "filter": filter };
        command.extend(options.take(&["projection"]));
        if let Some(projection) = projection {
            command.insert("projection", projection);
        }
        command.extend(options.take(&OF_FIND));
        Ok((command, options))
    }

    async fn find_one(&self, mut call: Call) -> Result<Reply, HostError> {
        let (mut command, options) = self.find_command(&mut call)?;
        options.end()?;
        // An empty first batch would be the only one
        command.extend(doc! { "limit": 1, "batchSize": 1, "singleBatch": true });
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                let found = first_document(reply)?.map(|found| script_value(found.into()));
                Ok(Answer {
                    value: found.transpose()?,
                    affected: None,
                    failure: None,
                })
            })
            .await
    }

    async fn aggregate(&self, mut call: Call) -> Result<Reply, HostError> {
        let command = aggregate_command(self.collection().into(), &mut call)?;
        let query = self.query(&call, command)?;
        start_aggregate(&self.run, query).await
    }

    async fn count_documents(&self, mut call: Call) -> Result<Reply, HostError> {
        let filter = call.arguments.filter_or_all()?;
        let mut options = call.arguments.options()?;
        let mut pipeline = vec![doc! { "$match": filter }];
        for (option, stage) in [("skip", "$skip"), ("limit", "$limit")] {
            if let Some(value) = options.take(&[option]).remove(option) {
                pipeline.push(doc! { stage: value });
            }
        }
        pipeline.push(doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } });
        let mut command = doc! {
            "aggregate": self.collection(), "pipeline": pipeline, "cursor": {},
        };
        command.extend(options.take(&["collation", "hint", "maxTimeMS", "readConcern"]));
        options.end()?;
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                let counted = first_document(reply)?.map_or(0, |counted| count(counted, "n"));
                Ok(Answer::plain(number(counted)))
            })
            .await
    }

    async fn estimated_count(&self, mut call: Call) -> Result<Reply, HostError> {
        let mut options = call.arguments.options()?;
        let mut command = doc! { "count": self.collection() };
        command.extend(options.take(&["maxTimeMS", "readConcern"]));
        options.end()?;
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                Ok(Answer::plain(number(count(reply, "n"))))
            })
            .await
    }

    async fn distinct(&self, mut call: Call) -> Result<Reply, HostError> {
        let field = call.arguments.text("a field")?;
        let filter = call.arguments.filter_or_all()?;
        let mut options = call.arguments.options()?;
        let mut command = doc! { "distinct": self.collection(), "key": field, "query": filter };
        command.extend(options.take(&["collation", "hint", "maxTimeMS", "readConcern"]));
        options.end()?;
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                let values = reply.get("values").ok().flatten();
                let values = values.ok_or_else(|| stop(malformed_answer()))?;
                script_value(values).map(Answer::plain)
            })
            .await
    }

    async fn indexes(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let command = doc! { "listIndexes": self.collection(), "cursor": whole_answer() };
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                let indexes = first_batch(reply)?;
                script_value(indexes).map(Answer::plain)
            })
            .await
    }

    fn query(&self, call: &Call, command: Document) -> Result<Query, HostError> {
        let request = self.request(call, vec![]);
        Ok(Query {
            on: self.collection().to_owned(),
            method: call.method,
            source: request.source,
            database: request.database,
            command,
            room: self.run.room_for_cursor(call)?,
        })
    }
}

pub(super) fn aggregate_command(on: Bson, call: &mut Call) -> Result<Document, HostError> {
    let pipeline = call.arguments.array("an array of stages")?;
    let mut options = call.arguments.options()?;
    let cursor = match options.take(&["cursor"]).remove("cursor") {
        None => Document::new(),
        Some(Bson::Document(cursor)) if cursor.keys().all(|name| name == "batchSize") => cursor,
        Some(_) => return Err(options.wrong("needs { batchSize: … } as cursor")),
    };
    let mut command = doc! { "aggregate": on, "pipeline": pipeline, "cursor": cursor };
    command.extend(options.take(&OF_AGGREGATE));
    options.end()?;
    Ok(command)
}

/// A pipeline that writes runs at once, as in mongosh. Nobody reads what it returns.
pub(super) async fn start_aggregate(run: &Arc<Run>, query: Query) -> Result<Reply, HostError> {
    let stages = query.command.get_array("pipeline").into_iter().flatten();
    let last = stages.last().and_then(Bson::as_document);
    let writes =
        last.is_some_and(|stage| stage.contains_key("$out") || stage.contains_key("$merge"));
    let cursor = Cursor::new(Arc::clone(run), query);
    if writes {
        cursor.has_next().await?;
    }
    Ok(Reply::Object(Arc::new(cursor)))
}

/// For lists that are never long: everything in the first answer.
pub(super) fn whole_answer() -> Document {
    doc! { "batchSize": i32::MAX }
}

pub(super) fn first_batch(reply: &RawDocument) -> Result<RawBsonRef<'_>, HostError> {
    reply
        .get_document("cursor")
        .ok()
        .and_then(|cursor| cursor.get("firstBatch").ok()?)
        .ok_or_else(|| stop(malformed_answer()))
}

fn first_document(reply: &RawDocument) -> Result<Option<&RawDocument>, HostError> {
    let malformed = || stop(malformed_answer());
    let batch = first_batch(reply)?.as_array().ok_or_else(malformed)?;
    match batch.into_iter().next() {
        None => Ok(None),
        Some(first) => first
            .ok()
            .and_then(|first| first.as_document())
            .map(Some)
            .ok_or_else(malformed),
    }
}

pub(super) fn text(text: String) -> Reply {
    Reply::Value(Value::Text(text))
}
