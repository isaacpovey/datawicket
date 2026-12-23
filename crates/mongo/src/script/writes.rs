//! Methods that change documents. Each builds the command that the server gets, and turns its
//! reply into what mongosh returns.

use datawicket_core::value::Value;
use datawicket_js::{HostError, Reply};
use mongodb::bson::{Bson, Document, RawBson, RawDocument, doc, oid::ObjectId};

use super::{
    arguments::{Arguments, Options},
    perform::{Answer, count, script_value, write_error},
    run::stop,
    target::{Call, Target, document},
};
use crate::error::malformed_answer;

pub(super) const ID: &str = "_id";
/// Options that belong to one statement of an `update` or `delete` command.
pub(super) const OF_UPDATE: [&str; 5] = ["arrayFilters", "collation", "hint", "sort", "upsert"];
pub(super) const OF_REPLACEMENT: [&str; 4] = ["collation", "hint", "sort", "upsert"];
pub(super) const OF_DELETE: [&str; 2] = ["collation", "hint"];

/// How many documents a statement may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    One,
    Many,
}

/// What a `findOneAnd…` method does with the document it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Update,
    Replace,
    Delete,
}

/// What one reply to an `insert`, `update` or `delete` command says.
pub(super) struct Written {
    /// Inserted, matched or deleted.
    pub count: u64,
    pub modified: u64,
    /// The position of each statement that made a new document, and its id.
    pub upserted: Vec<(u64, Value)>,
}

impl Written {
    pub(super) fn of(reply: &RawDocument) -> Result<Self, HostError> {
        let upserted = reply.get_array("upserted").into_iter().flatten();
        let upserted = upserted
            .map(|upsert| {
                let upsert = upsert.ok()?.as_document()?;
                let id = script_value(upsert.get(ID).ok()??).ok()?;
                Some((count(upsert, "index"), id))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| stop(malformed_answer()))?;
        // The server counts a new document as a match
        let matched = count(reply, "n").saturating_sub(length(&upserted));
        Ok(Self {
            count: matched,
            modified: count(reply, "nModified"),
            upserted,
        })
    }

    pub(super) fn updated(&self) -> u64 {
        self.modified + length(&self.upserted)
    }

    fn after_update(self) -> Value {
        let new_documents = length(&self.upserted);
        let new_id = self.upserted.into_iter().next().map(|(_, id)| id);
        document([
            ("acknowledged", Value::Bool(true)),
            ("insertedId", new_id.unwrap_or(Value::Null)),
            ("matchedCount", number(self.count)),
            ("modifiedCount", number(self.modified)),
            ("upsertedCount", number(new_documents)),
        ])
    }
}

impl Target {
    pub(super) async fn insert_one(&self, mut call: Call) -> Result<Reply, HostError> {
        let new = with_id(call.arguments.document("a document")?);
        let id = new.get(ID).map(sent_value).transpose()?;
        let mut options = call.arguments.options()?;
        let mut command = self.write("insert", &mut options)?;
        options.end()?;
        command.insert("documents", vec![new]);
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                Ok(Answer {
                    value: Some(document([
                        ("acknowledged", Value::Bool(true)),
                        ("insertedId", id.unwrap_or(Value::Null)),
                    ])),
                    affected: Some(count(reply, "n")),
                    failure: write_error(reply),
                })
            })
            .await
    }

    pub(super) async fn update(&self, mut call: Call, reach: Reach) -> Result<Reply, HostError> {
        let arguments = &mut call.arguments;
        let filter = arguments.document("filter")?;
        let update = operators(arguments.required("update")?).ok_or_else(|| {
            arguments.wrong("needs operators such as $set, or replaceOne for a whole document")
        })?;
        let mut options = arguments.options()?;
        let mut statement = options.take(&OF_UPDATE);
        statement.extend(doc! { "q": filter, "u": update, "multi": reach == Reach::Many });
        let command = self.update_command(statement, options)?;
        self.run
            .ask(self.request(&call, vec![command]), updated)
            .await
    }

    pub(super) async fn replace_one(&self, mut call: Call) -> Result<Reply, HostError> {
        let arguments = &mut call.arguments;
        let filter = arguments.document("filter")?;
        let new = replacement(arguments)?;
        let mut options = arguments.options()?;
        let mut statement = options.take(&OF_REPLACEMENT);
        statement.extend(doc! { "q": filter, "u": new, "multi": false });
        let command = self.update_command(statement, options)?;
        self.run
            .ask(self.request(&call, vec![command]), updated)
            .await
    }

    fn update_command(
        &self,
        statement: Document,
        mut options: Options,
    ) -> Result<Document, HostError> {
        let mut command = self.write("update", &mut options)?;
        command.extend(options.take(&["let"]));
        options.end()?;
        command.insert("updates", vec![statement]);
        Ok(command)
    }

    pub(super) async fn delete(&self, mut call: Call, reach: Reach) -> Result<Reply, HostError> {
        let filter = call.arguments.document("filter")?;
        let mut options = call.arguments.options()?;
        let mut statement = options.take(&OF_DELETE);
        statement.extend(doc! { "q": filter, "limit": reach.limit() });
        let mut command = self.write("delete", &mut options)?;
        command.extend(options.take(&["let"]));
        options.end()?;
        command.insert("deletes", vec![statement]);
        self.run
            .ask(self.request(&call, vec![command]), |reply| {
                let deleted = count(reply, "n");
                Ok(Answer {
                    value: Some(document([
                        ("acknowledged", Value::Bool(true)),
                        ("deletedCount", number(deleted)),
                    ])),
                    affected: Some(deleted),
                    failure: write_error(reply),
                })
            })
            .await
    }

    pub(super) async fn find_one_and(
        &self,
        mut call: Call,
        change: Change,
    ) -> Result<Reply, HostError> {
        let arguments = &mut call.arguments;
        let filter = arguments.document("filter")?;
        let update = match change {
            Change::Update => operators(arguments.required("update")?)
                .ok_or_else(|| arguments.wrong("needs operators such as $set"))?,
            Change::Replace => replacement(arguments)?.into(),
            Change::Delete => Bson::Null,
        };
        let mut options = arguments.options()?;
        let mut command = self.write("findAndModify", &mut options)?;
        command.insert("query", filter);
        command.extend(options.take(&["collation", "hint", "let", "maxTimeMS", "sort"]));
        if let Some(projection) = options.take(&["projection"]).remove("projection") {
            command.insert("fields", projection);
        }
        match change {
            Change::Delete => {
                command.insert("remove", true);
            }
            Change::Update | Change::Replace => {
                command.insert("update", update);
                command.insert("new", wants_new(&mut options)?);
                command.extend(options.take(&["upsert"]));
            }
        }
        if change == Change::Update {
            command.extend(options.take(&["arrayFilters"]));
        }
        options.end()?;
        self.run
            .ask(self.request(&call, vec![command]), found_and_changed)
            .await
    }

    /// The start of a command that writes.
    fn write(&self, name: &str, options: &mut Options) -> Result<Document, HostError> {
        let mut command = doc! { name: self.collection() };
        command.extend(self.write_concern(options)?);
        Ok(command)
    }

    /// What the script asks of a write, or else what the connection asks of every write.
    pub(super) fn write_concern(&self, options: &mut Options) -> Result<Document, HostError> {
        let asked = options.take(&["writeConcern"]);
        if !asked.is_empty() {
            return Ok(asked);
        }
        let usual = self.run.write_concern()?;
        Ok(usual
            .map(|concern| doc! { "writeConcern": concern })
            .unwrap_or_default())
    }
}

impl Reach {
    /// As a `delete` command has it.
    pub(super) fn limit(self) -> i32 {
        match self {
            Self::One => 1,
            Self::Many => 0,
        }
    }
}

fn updated(reply: &RawDocument) -> Result<Answer, HostError> {
    let written = Written::of(reply)?;
    Ok(Answer {
        affected: Some(written.updated()),
        value: Some(written.after_update()),
        failure: write_error(reply),
    })
}

fn found_and_changed(reply: &RawDocument) -> Result<Answer, HostError> {
    let found = reply.get("value").or(Err(stop(malformed_answer())))?;
    let value = found.filter(|found| found.as_null().is_none());
    let about = reply.get_document("lastErrorObject");
    Ok(Answer {
        value: value.map(script_value).transpose()?,
        affected: about.ok().map(|about| count(about, "n")),
        failure: write_error(reply),
    })
}

/// mongosh has two ways to ask for the document as it is after the change.
fn wants_new(options: &mut Options) -> Result<bool, HostError> {
    let returned = options.take(&["returnDocument"]);
    let is_new = match returned.get("returnDocument").map(Bson::as_str) {
        None | Some(Some("before")) => false,
        Some(Some("after")) => true,
        Some(_) => return Err(options.wrong("needs \"before\" or \"after\" as returnDocument")),
    };
    Ok(options.flag("returnNewDocument")?.unwrap_or(is_new))
}

/// `None` for a whole document, which would replace the one that is there.
pub(super) fn operators(update: Bson) -> Option<Bson> {
    let is_pipeline = update.as_array().is_some_and(|stages| !stages.is_empty());
    let is_operators = update.as_document().is_some_and(|update| {
        !update.is_empty() && update.keys().all(|name| name.starts_with('$'))
    });
    (is_pipeline || is_operators).then_some(update)
}

fn replacement(arguments: &mut Arguments) -> Result<Document, HostError> {
    let new = arguments.document("a document")?;
    match is_replacement(&new) {
        true => Ok(new),
        false => Err(arguments.wrong("needs a whole document, without operators such as $set")),
    }
}

pub(super) fn is_replacement(document: &Document) -> bool {
    !document.keys().any(|name| name.starts_with('$'))
}

/// The server would make an id too, but does not say which.
pub(super) fn with_id(document: Document) -> Document {
    if document.contains_key(ID) {
        return document;
    }
    let mut new = doc! { ID: ObjectId::new() };
    new.extend(document);
    new
}

/// A value on its way to the server, as the script gets it back.
pub(super) fn sent_value(sent: &Bson) -> Result<Value, HostError> {
    let sent = RawBson::try_from(sent.clone()).or(Err(stop(malformed_answer())))?;
    script_value(sent.as_raw_bson_ref())
}

pub(super) fn number(number: u64) -> Value {
    i32::try_from(number).map_or_else(
        |_| Value::Int64(i64::try_from(number).unwrap_or(i64::MAX)),
        Value::Int32,
    )
}

pub(super) fn length<T>(items: &[T]) -> u64 {
    u64::try_from(items.len()).unwrap_or(u64::MAX)
}
