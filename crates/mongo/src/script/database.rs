use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::value::Value;
use datawicket_js::{HostCall, HostClass, HostError, HostObject, Reply};
use mongodb::bson::{Bson, Document, RawDocument, doc};

use super::{
    arguments::Given,
    collection::{
        Collection, aggregate_command, checked_name, first_batch, start_aggregate, text,
        whole_answer,
    },
    label::is_database_name,
    methods::{On, method},
    perform::{Answer, count, script_value},
    query::Query,
    raw_cursors::ReadsOn,
    run::{OnError, Request, Run, stop},
    schema::ok,
    target::{Call, Target, document},
    writes::Written,
};
use crate::{
    catalog::{Namespace, ShellDatabase, can_be_a_database},
    error::malformed_answer,
    value::plain_name,
};

const MEMBER: &str = "member";
const TOO_MANY_CURSORS: &str = "runCommand opens too many cursors at once. Close some first";
const OF_COLLECTION: [&str; 17] = [
    "capped",
    "changeStreamPreAndPostImages",
    "clusteredIndex",
    "collation",
    "expireAfterSeconds",
    "indexOptionDefaults",
    "max",
    "pipeline",
    "size",
    "storageEngine",
    "timeseries",
    "validationAction",
    "validationLevel",
    "validator",
    "viewOn",
    "writeConcern",
    "encryptedFields",
];
/// These put a command in a session or transaction, which is the driver's business.
const OF_THE_DRIVER: [&str; 4] = ["autocommit", "lsid", "startTransaction", "txnNumber"];

pub(super) static DATABASE: HostClass = HostClass {
    name: "Database",
    methods: &[
        method("getCollection", &["name"]),
        method("getSiblingDB", &["name"]),
        method("getName", &[]),
        method("getCollectionNames", &[]),
        method("aggregate", &["pipeline", "options"]),
        method("runCommand", &["command"]),
        method("adminCommand", &["command"]),
        method("createCollection", &["name", "options"]),
        method("dropDatabase", &[]),
        method("createUser", &[]),
        method("createView", &[]),
        method("currentOp", &[]),
        method("getCollectionInfos", &[]),
        method("getMongo", &[]),
        method("getUsers", &[]),
        method("hello", &[]),
        method("killOp", &[]),
        method("serverStatus", &[]),
        method("stats", &[]),
        method("version", &[]),
        method("watch", &[]),
    ],
    member: Some(MEMBER),
    next_item: None,
    result: None,
};

/// What to use for a method that mongosh has and a script here does not. `None` for the others.
pub(super) fn instead_of(method: &str) -> Option<&'static str> {
    Some(match method {
        "createUser" => "Use db.runCommand({ createUser: … })",
        "createView" => "Use db.createCollection(name, { viewOn: …, pipeline: … })",
        "currentOp" => "Use db.getSiblingDB(\"admin\").aggregate([{ $currentOp: {} }])",
        "getCollectionInfos" => "Use db.runCommand({ listCollections: 1 })",
        "getUsers" => "Use db.runCommand({ usersInfo: 1 })",
        "hello" => "Use db.runCommand({ hello: 1 })",
        "killOp" => "Use db.adminCommand({ killOp: 1, op: … })",
        "serverStatus" => "Use db.adminCommand({ serverStatus: 1 })",
        "stats" => "Use db.runCommand({ dbStats: 1 })",
        "version" => "Use db.runCommand({ buildInfo: 1 })",
        "getMongo" | "watch" => "",
        _ => return None,
    })
}

pub(super) struct Database {
    pub run: Arc<Run>,
    pub name: String,
}

#[async_trait]
impl HostObject for Database {
    fn class(&self) -> &'static HostClass {
        &DATABASE
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        let mut call = Call::of(call)?;
        match call.method {
            MEMBER | "getCollection" => {
                let name = checked_name(call.arguments.text("a name")?)?;
                call.arguments.end()?;
                Ok(Reply::Object(Arc::new(Collection(self.target(name)?))))
            }
            "getSiblingDB" => {
                let name = checked_database(call.arguments.text("a name")?)?;
                call.arguments.end()?;
                let run = Arc::clone(&self.run);
                Ok(Reply::Object(Arc::new(Self { run, name })))
            }
            "getName" => {
                call.arguments.end()?;
                Ok(text(self.name.clone()))
            }
            "getCollectionNames" => Box::pin(self.collection_names(call)).await,
            "aggregate" => {
                let command = aggregate_command(Bson::Int32(1), &mut call)?;
                let request = self.request(&call, vec![]);
                let query = Query {
                    on: self.name.clone(),
                    method: call.method,
                    source: request.source,
                    database: request.database,
                    command,
                    room: self.run.room_for_cursor(&call)?,
                };
                Box::pin(start_aggregate(&self.run, query)).await
            }
            "runCommand" => Box::pin(self.run_command(call, &self.name)).await,
            "adminCommand" => Box::pin(self.run_command(call, "admin")).await,
            "createCollection" => Box::pin(self.create_collection(call)).await,
            "dropDatabase" => Box::pin(self.drop_database(call)).await,
            method => Err(On(method).unsupported(instead_of(method).unwrap_or_default())),
        }
    }
}

impl Database {
    fn target(&self, collection: String) -> Result<Target, HostError> {
        let namespace = Namespace {
            database: self.name.clone(),
            collection,
        };
        Target::on(&self.run, namespace)
    }

    fn request(&self, call: &Call, commands: Vec<Document>) -> Request {
        let on = ShellDatabase {
            name: &self.name,
            default: &self.run.default_database,
        };
        Request {
            summary: format!("{} {}", call.method, plain_name(&self.name)),
            source: format!("{on}.{}", call.text),
            database: self.name.clone(),
            commands,
            on_error: OnError::Stop,
        }
    }

    async fn collection_names(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let command = doc! { "listCollections": 1, "nameOnly": true, "cursor": whole_answer() };
        let request = self.request(&call, vec![command]);
        self.run
            .ask(request, |reply| {
                let malformed = || stop(malformed_answer());
                let batch = first_batch(reply)?.as_array().ok_or_else(malformed)?;
                let names = batch.into_iter().map(|listed| {
                    let name = listed.ok()?.as_document()?.get_str("name").ok()?;
                    Some(Value::Text(name.to_owned()))
                });
                let names = names.collect::<Option<_>>().ok_or_else(malformed)?;
                Ok(Answer::plain(Value::Array(names)))
            })
            .await
    }

    /// Whatever the command is, its label comes from the command itself. The script gets the
    /// server's reply as it is, with any write errors in it.
    async fn run_command(&self, mut call: Call, database: &str) -> Result<Reply, HostError> {
        let command = call.arguments.required("a command")?;
        call.arguments.end()?;
        let command = command
            .as_str()
            .map(|name| doc! { name: 1 })
            .or_else(|| command.as_document().cloned())
            .ok_or_else(|| call.arguments.wrong("needs a command as an object"))?;
        let is_drivers =
            |name: &&String| name.starts_with('$') || OF_THE_DRIVER.contains(&name.as_str());
        if let Some(name) = command.keys().find(is_drivers) {
            return Err(call
                .arguments
                .wrong(&format!("cannot send the field {name}")));
        }
        let writes = Writes::by(&command);
        let reads_on = ReadsOn::of(&command);
        let run = Arc::clone(&self.run);
        let mut request = self.request(&call, vec![command]);
        database.clone_into(&mut request.database);
        let answer = self.run.ask(request, move |reply| {
            let has_place = run.raw_cursors.follow(reads_on, reply)?;
            Ok(Answer {
                affected: writes.count(reply)?,
                failure: (!has_place).then(|| TOO_MANY_CURSORS.to_owned()),
                ..Answer::plain(script_value(reply.into())?)
            })
        });
        let answer = answer.await;
        if answer.is_err() {
            self.run.close_extra_cursors().await;
        }
        answer
    }

    async fn create_collection(&self, mut call: Call) -> Result<Reply, HostError> {
        let name = checked_name(call.arguments.text("a name")?)?;
        let mut options = call.arguments.options()?;
        let mut command = doc! { "create": name };
        command.extend(options.take(&OF_COLLECTION));
        options.end()?;
        let request = self.request(&call, vec![command]);
        self.run.ask(request, Answer::done(ok())).await
    }

    async fn drop_database(&self, call: Call) -> Result<Reply, HostError> {
        call.arguments.end()?;
        let dropped = document([
            ("ok", Value::Int32(1)),
            ("dropped", Value::Text(self.name.clone())),
        ]);
        let request = self.request(&call, vec![doc! { "dropDatabase": 1 }]);
        self.run.ask(request, Answer::done(dropped)).await
    }
}

/// How the reply to a command says how many documents it changed.
#[derive(Clone, Copy)]
enum Writes {
    Counted,
    Updated,
    FoundAndModified,
    Unknown,
}

impl Writes {
    fn by(command: &Document) -> Self {
        match command.keys().next().map(String::as_str) {
            Some("insert" | "delete") => Self::Counted,
            Some("update") => Self::Updated,
            Some("findAndModify" | "findandmodify") => Self::FoundAndModified,
            Some(_) | None => Self::Unknown,
        }
    }

    fn count(self, reply: &RawDocument) -> Result<Option<u64>, HostError> {
        Ok(match self {
            Self::Counted => Some(count(reply, "n")),
            Self::Updated => Some(Written::of(reply)?.updated()),
            Self::FoundAndModified => {
                let about = reply.get_document("lastErrorObject").ok();
                about.map(|about| count(about, "n"))
            }
            Self::Unknown => None,
        })
    }
}

/// Whether `db` can mean the database with this name.
pub(super) fn can_be_chosen(name: &str) -> bool {
    is_database_name(name) && can_be_a_database(name)
}

fn checked_database(name: String) -> Result<String, HostError> {
    match can_be_chosen(&name) {
        true => Ok(name),
        false => Err(On("a database").wrong("cannot have this name")),
    }
}
