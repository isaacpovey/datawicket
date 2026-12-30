//! The five tools, as agents see them and call them.

use std::num::NonZeroU64;

use datawicket_core::connection::RequestId;
use rmcp::model::{CallToolRequestParams, JsonObject, Tool, ToolAnnotations};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::answer::{Answer, Kind};
use crate::broker::MOST_ROWS;

pub(super) const INSTRUCTIONS: &str = "DataWicket gives access to the user's Postgres, SQL Server and MongoDB databases. Start with list_connections. The user decides what you may do on each connection. An operation can need their approval, or be refused.";

const NO_SUCH_TOOL: &str = "There is no such tool. There are list_connections, list_objects, describe_object, run_query and get_result.";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Call {
    ListConnections,
    ListObjects(ListObjects),
    DescribeObject(DescribeObject),
    RunQuery(RunQuery),
    GetResult(GetResult),
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListObjects {
    pub connection: String,
    pub search: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DescribeObject {
    pub connection: String,
    pub object: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunQuery {
    pub connection: String,
    pub query: String,
    pub reason: Reason,
    pub max_rows: Option<NonZeroU64>,
}

/// Has something in it.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Reason(pub String);

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GetResult {
    pub request_id: RequestId,
}

#[derive(Debug, thiserror::Error)]
#[error("the reason is empty")]
pub(super) struct NoReason;

impl TryFrom<String> for Reason {
    type Error = NoReason;

    fn try_from(reason: String) -> Result<Self, NoReason> {
        match reason.trim() {
            "" => Err(NoReason),
            _ => Ok(Self(reason)),
        }
    }
}

impl TryFrom<CallToolRequestParams> for Call {
    type Error = Answer;

    fn try_from(call: CallToolRequestParams) -> Result<Self, Answer> {
        let arguments = call.arguments.unwrap_or_default();
        match &*call.name {
            "list_connections" => {
                let takes = "list_connections takes no arguments.";
                read((arguments, takes)).map(|NoArguments {}| Self::ListConnections)
            }
            "list_objects" => {
                let takes = "list_objects takes connection, and search if you want to filter by name. Both are texts.";
                read((arguments, takes)).map(Self::ListObjects)
            }
            "describe_object" => {
                let takes = "describe_object takes connection and object. Both are texts.";
                read((arguments, takes)).map(Self::DescribeObject)
            }
            "run_query" => {
                let takes = "run_query takes the texts connection, query and reason, and max_rows if you want fewer rows. The reason cannot be empty.";
                read((arguments, takes)).map(Self::RunQuery)
            }
            "get_result" => {
                let takes = "get_result takes request_id, exactly as run_query gave it.";
                read((arguments, takes)).map(Self::GetResult)
            }
            _ => Err(Answer::plain((Kind::Problem, NO_SUCH_TOOL))),
        }
    }
}

fn read<T: DeserializeOwned>((arguments, takes): (JsonObject, &str)) -> Result<T, Answer> {
    serde_json::from_value(Value::Object(arguments)).or(Err(Answer::plain((Kind::Problem, takes))))
}

pub(super) fn all() -> Vec<Tool> {
    vec![
        looks_around((
            "list_connections",
            "Lists the databases that the user lets you see in DataWicket. For each it gives the name, the database type, the environment and what you may do there: \"allow\" runs at once, \"ask\" waits for the user to approve it, and \"deny\" never runs. Start here.",
            schema((&[], json!({}))),
        )),
        looks_around((
            "list_objects",
            "Lists the tables and views, or collections, of a connection, with an estimate of how many rows each has, where available. It gives 100 at most, so use search when there are more.",
            schema((
                &["connection"],
                json!({
                    "connection": connection(),
                    "search": text("Only names that contain this. Upper and lower case are the same"),
                }),
            )),
        )),
        looks_around((
            "describe_object",
            "Describes one table, view or collection: its fields and their types, its indexes, and what it refers to. Look here before you write a query.",
            schema((
                &["connection", "object"],
                json!({
                    "connection": connection(),
                    "object": text("A name that list_objects gives, such as public.orders"),
                }),
            )),
        )),
        run_query(),
        looks_around((
            "get_result",
            "Waits up to 50 seconds for a query that run_query gave a request_id for, and gives its result. While the user has not answered, or the query still runs, call it again, as often as it takes. That can be ten minutes. A result is kept for ten minutes at most.",
            schema((
                &["request_id"],
                json!({
                    "request_id": text("The request_id that run_query gave"),
                }),
            )),
        )),
    ]
}

fn run_query() -> Tool {
    let description = format!(
        "Runs a query on a connection and gives its result. When the user has to approve it first, or it takes long, you get a request_id for get_result instead.\n\
        For Postgres, write SQL. For SQL Server, write T-SQL. For MongoDB, write JavaScript as in mongosh, such as db.orders.find({{ status: \"open\" }}).limit(20). It starts in the database of the connection, or in \"test\" when that has none. Use db.getSiblingDB(\"name\") for another one.\n\
        Always filter and limit: you get {MOST_ROWS} rows and 100 KB at most. Each query runs in a session of its own, so a transaction has to end in the query that began it, or it is rolled back."
    );
    let properties = json!({
        "connection": connection(),
        "query": text("SQL for Postgres and SQL Server, JavaScript for MongoDB"),
        "reason": text("Why you need this, in one sentence. The user reads it when they decide whether to allow the query"),
        "max_rows": {
            "type": "integer",
            "minimum": 1,
            "maximum": MOST_ROWS,
            "description": "How many rows you want at most",
        },
    });
    let schema = schema((&["connection", "query", "reason"], properties));
    let annotations = ToolAnnotations::new().destructive(true).open_world(false);
    Tool::new("run_query", description, schema).with_annotations(annotations)
}

fn looks_around((name, description, schema): (&'static str, &'static str, JsonObject)) -> Tool {
    let annotations = ToolAnnotations::new().read_only(true).open_world(false);
    Tool::new(name, description, schema).with_annotations(annotations)
}

fn schema((required, properties): (&[&str], Value)) -> JsonObject {
    JsonObject::from_iter([
        ("type".to_owned(), json!("object")),
        ("properties".to_owned(), properties),
        ("required".to_owned(), json!(required)),
        ("additionalProperties".to_owned(), json!(false)),
    ])
}

fn connection() -> Value {
    text("The name of a connection, as list_connections gives it")
}

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}
