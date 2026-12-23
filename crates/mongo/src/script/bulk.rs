//! Many writes in one call. They go in as few commands as the server's limits allow.

use datawicket_core::value::Value;
use datawicket_js::{HostError, Reply};
use mongodb::bson::{Bson, Document, RawDocumentBuf, doc};

use super::{
    arguments::{Options, wrong},
    perform::{Answer, write_error},
    run::OnError,
    target::{Call, Target, document},
    writes::{
        ID, OF_DELETE, OF_REPLACEMENT, OF_UPDATE, Reach, Written, is_replacement, length, number,
        operators, sent_value, with_id,
    },
};

const BULK_WRITE: &str = "bulkWrite";
/// The server takes 16 MB in one command, and some of that goes to the command itself.
const COMMAND_BYTES: usize = 15 * 1024 * 1024;
const COMMAND_STATEMENTS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Insert,
    Update,
    Delete,
}

struct Statement {
    kind: Kind,
    document: Document,
}

/// The writes of one call, in order.
struct Writes {
    call: Call,
    statements: Vec<Statement>,
}

/// Statements that go in one command.
struct Batch {
    kind: Kind,
    /// The position of its first statement in the whole call.
    start: usize,
    bytes: usize,
    documents: Vec<Document>,
}

/// What a whole call did.
#[derive(Default)]
struct Totals {
    inserted: u64,
    matched: u64,
    modified: u64,
    deleted: u64,
    /// By the position of the statement in the whole call.
    upserted: Vec<(String, Value)>,
}

impl Target {
    pub(super) async fn insert_many(&self, mut call: Call) -> Result<Reply, HostError> {
        let new = call.arguments.array("an array of documents")?;
        let statements = new
            .into_iter()
            .map(|new| {
                let Bson::Document(new) = new else {
                    return None;
                };
                Some(insert(new))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| call.arguments.wrong("needs an array of documents"))?;
        self.write_all(Writes { call, statements }, |ids, _| {
            document([("acknowledged", Value::Bool(true)), ("insertedIds", ids)])
        })
        .await
    }

    pub(super) async fn bulk_write(&self, mut call: Call) -> Result<Reply, HostError> {
        let operations = call.arguments.array("an array of operations")?;
        let statements = operations
            .into_iter()
            .map(statement)
            .collect::<Result<Vec<_>, _>>()?;
        self.write_all(Writes { call, statements }, |ids, totals| {
            document([
                ("acknowledged", Value::Bool(true)),
                ("insertedCount", number(totals.inserted)),
                ("insertedIds", ids),
                ("matchedCount", number(totals.matched)),
                ("modifiedCount", number(totals.modified)),
                ("deletedCount", number(totals.deleted)),
                ("upsertedCount", number(length(&totals.upserted))),
                ("upsertedIds", Value::Document(totals.upserted)),
            ])
        })
        .await
    }

    async fn write_all(
        &self,
        writes: Writes,
        shape: impl FnOnce(Value, Totals) -> Value + Send + 'static,
    ) -> Result<Reply, HostError> {
        let Writes {
            mut call,
            statements,
        } = writes;
        if statements.is_empty() {
            return Err(call.arguments.wrong("needs at least one write"));
        }
        let mut options = call.arguments.options()?;
        let on_error = match options.flag("ordered")? {
            Some(false) => OnError::GoOn,
            Some(true) | None => OnError::Stop,
        };
        let concern = self.write_concern(&mut options)?;
        options.end()?;

        let ids = inserted_ids(&statements)?;
        let batches = batches(call.method, statements)?;
        let sent: Vec<_> = batches
            .iter()
            .map(|batch| (batch.kind, batch.start))
            .collect();
        let commands = batches.into_iter().map(|batch| {
            let mut command = self.command(batch);
            command.insert("ordered", on_error == OnError::Stop);
            command.extend(concern.clone());
            command
        });
        let mut request = self.request(&call, commands.collect());
        request.on_error = on_error;
        let read = move |replies: &[RawDocumentBuf]| {
            let mut totals = Totals::default();
            for ((kind, start), reply) in sent.into_iter().zip(replies) {
                totals.add((kind, start), Written::of(reply)?);
            }
            Ok(Answer {
                affected: Some(totals.affected()),
                value: Some(shape(ids, totals)),
                failure: replies.iter().find_map(|reply| write_error(reply)),
            })
        };
        self.run.perform(request, read).await
    }

    fn command(&self, batch: Batch) -> Document {
        let (name, statements) = match batch.kind {
            Kind::Insert => ("insert", "documents"),
            Kind::Update => ("update", "updates"),
            Kind::Delete => ("delete", "deletes"),
        };
        doc! { name: self.collection(), statements: batch.documents }
    }
}

impl Totals {
    fn add(&mut self, (kind, start): (Kind, usize), written: Written) {
        match kind {
            Kind::Insert => self.inserted += written.count,
            Kind::Delete => self.deleted += written.count,
            Kind::Update => {
                self.matched += written.count;
                self.modified += written.modified;
                let start = u64::try_from(start).unwrap_or(u64::MAX);
                let upserted = written.upserted.into_iter();
                self.upserted.extend(
                    upserted.map(|(index, id)| (start.saturating_add(index).to_string(), id)),
                );
            }
        }
    }

    fn affected(&self) -> u64 {
        self.inserted + self.modified + self.deleted + length(&self.upserted)
    }
}

fn insert(new: Document) -> Statement {
    Statement {
        kind: Kind::Insert,
        document: with_id(new),
    }
}

/// Reads one operation of a `bulkWrite`, such as `{ deleteOne: { filter: { a: 1 } } }`.
fn statement(operation: Bson) -> Result<Statement, HostError> {
    let malformed = || {
        let what = "needs operations such as { updateOne: { filter: …, update: … } }";
        wrong(BULK_WRITE, what)
    };
    let Bson::Document(operation) = operation else {
        return Err(malformed());
    };
    let mut fields = operation.into_iter();
    let (Some((name, Bson::Document(parts))), None) = (fields.next(), fields.next()) else {
        return Err(malformed());
    };
    let mut parts = Options::of(BULK_WRITE, parts);
    let statement = match name.as_str() {
        "insertOne" => insert(parts.document("document")?),
        "updateOne" => update(&mut parts, Reach::One)?,
        "updateMany" => update(&mut parts, Reach::Many)?,
        "replaceOne" => replace(&mut parts)?,
        "deleteOne" => delete(&mut parts, Reach::One)?,
        "deleteMany" => delete(&mut parts, Reach::Many)?,
        other => return Err(wrong(BULK_WRITE, &format!("has no operation {other}"))),
    };
    parts.end()?;
    Ok(statement)
}

fn update(parts: &mut Options, reach: Reach) -> Result<Statement, HostError> {
    let filter = parts.document("filter")?;
    let update = operators(parts.required("update")?)
        .ok_or_else(|| parts.wrong("needs operators such as $set in an update"))?;
    let mut document = parts.take(&OF_UPDATE);
    document.extend(doc! { "q": filter, "u": update, "multi": reach == Reach::Many });
    Ok(Statement {
        kind: Kind::Update,
        document,
    })
}

fn replace(parts: &mut Options) -> Result<Statement, HostError> {
    let filter = parts.document("filter")?;
    let new = parts.document("replacement")?;
    if !is_replacement(&new) {
        return Err(parts.wrong("needs a whole document as replacement"));
    }
    let mut document = parts.take(&OF_REPLACEMENT);
    document.extend(doc! { "q": filter, "u": new, "multi": false });
    Ok(Statement {
        kind: Kind::Update,
        document,
    })
}

fn delete(parts: &mut Options, reach: Reach) -> Result<Statement, HostError> {
    let filter = parts.document("filter")?;
    let mut document = parts.take(&OF_DELETE);
    document.extend(doc! { "q": filter, "limit": reach.limit() });
    Ok(Statement {
        kind: Kind::Delete,
        document,
    })
}

/// Ids by the position of the document in the call, as mongosh lists them.
fn inserted_ids(statements: &[Statement]) -> Result<Value, HostError> {
    let inserts = statements.iter().enumerate();
    inserts
        .filter(|(_, statement)| statement.kind == Kind::Insert)
        .filter_map(|(index, statement)| Some((index, statement.document.get(ID)?)))
        .map(|(index, id)| Ok((index.to_string(), sent_value(id)?)))
        .collect::<Result<_, _>>()
        .map(Value::Document)
}

/// Keeps the order, so a new command starts wherever the kind changes.
fn batches(method: &str, statements: Vec<Statement>) -> Result<Vec<Batch>, HostError> {
    let mut batches: Vec<Batch> = Vec::new();
    for (start, Statement { kind, document }) in statements.into_iter().enumerate() {
        let raw = RawDocumentBuf::try_from(&document)
            .or(Err(wrong(method, "has a document that cannot be stored")))?;
        let bytes = raw.as_bytes().len();
        let last = batches.last_mut().filter(|batch| {
            batch.kind == kind
                && batch.documents.len() < COMMAND_STATEMENTS
                && batch.bytes + bytes <= COMMAND_BYTES
        });
        match last {
            Some(batch) => {
                batch.bytes += bytes;
                batch.documents.push(document);
            }
            None => batches.push(Batch {
                kind,
                start,
                bytes,
                documents: vec![document],
            }),
        }
    }
    Ok(batches)
}
