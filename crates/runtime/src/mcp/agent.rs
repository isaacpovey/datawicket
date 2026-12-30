use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::{
    agent::Caller,
    catalog::CatalogObject,
    connection::{Connection, RequestId},
    engine::{DatabaseChoice, Limits},
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
};

use super::{
    McpServer,
    answer::Answer,
    asking::Asking,
    listing,
    names::{self, Choice, closest, find, labels, named_in},
    outcome::{self, Hints},
    tools::{self, Call, DescribeObject, GetResult, INSTRUCTIONS, ListObjects, Reason, RunQuery},
    transport::HangUp,
    unknown::name_at,
};
use crate::{
    EngineRegistry,
    broker::{AgentClient, AgentFailure, AgentRequest, BrokerError, MOST_ROWS, ObjectOf, Outcome},
};

/// As many as the broker lets one agent have unfinished.
const MOST_REMEMBERED: usize = 10;
const SUGGESTS_WITHIN: Duration = Duration::from_secs(5);
const MOST_TABLES_SEARCHED: usize = 5;

/// What Postgres and SQL Server say about a name that they do not know.
const UNKNOWN_TABLE: [&str; 2] = ["42P01", "208"];
const UNKNOWN_COLUMN: [&str; 2] = ["42703", "207"];

/// One agent, for as long as it is connected.
pub(super) struct ConnectedAgent {
    client: AgentClient,
    engines: EngineRegistry,
    /// What it sent and has no result of, to say where in it something went wrong.
    sent: Mutex<VecDeque<Sent>>,
    hang_up: HangUp,
}

#[derive(Clone)]
struct Sent {
    id: RequestId,
    query: Query,
}

#[derive(Clone)]
struct Query {
    connection: Connection,
    source: Arc<str>,
}

/// Why an agent gets no more than an answer in words.
enum Refused {
    With(Answer),
    By(BrokerError),
    Json(serde_json::Error),
}

type Told<T = Answer> = Result<T, Refused>;

impl From<BrokerError> for Refused {
    fn from(error: BrokerError) -> Self {
        Self::By(error)
    }
}

impl From<serde_json::Error> for Refused {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl ConnectedAgent {
    pub(super) fn new((server, caller, hang_up): (&McpServer, Caller, HangUp)) -> Self {
        Self {
            client: server.broker.client(caller),
            engines: server.engines.clone(),
            sent: Mutex::default(),
            hang_up,
        }
    }

    async fn answer(&self, call: CallToolRequestParams) -> Result<Answer, serde_json::Error> {
        let answer = match Call::try_from(call) {
            Ok(call) => self.call(call).await,
            Err(answer) => return Ok(answer),
        };
        match answer {
            Ok(answer) | Err(Refused::With(answer)) => Ok(answer),
            Err(Refused::By(error)) => {
                if matches!(error, BrokerError::Blocked) {
                    self.hang_up.after_an_answer.cancel();
                }
                outcome::refused(error)
            }
            Err(Refused::Json(error)) => Err(error),
        }
    }

    async fn call(&self, call: Call) -> Told {
        let asking = Asking::starts_now(&self.client);
        match call {
            Call::ListConnections => {
                let choices = names::connections(asking.connections().await?);
                Ok(listing::connections((&choices, &self.engines))?)
            }
            Call::ListObjects(asked) => self.list_objects((asking, asked)).await,
            Call::DescribeObject(asked) => self.describe_object((asking, asked)).await,
            Call::RunQuery(asked) => self.run_query((asking, asked)).await,
            Call::GetResult(asked) => self.result((asking, asked)).await,
        }
    }

    async fn list_objects(&self, (asking, asked): (Asking<'_>, ListObjects)) -> Told {
        let connection = connection((asking, &asked.connection)).await?;
        let objects = self.objects((asking, &connection)).await?;
        let listed = move || listing::objects((&objects, asked.search.as_deref()));
        Ok(asking.works_out(listed).await??)
    }

    async fn describe_object(&self, (asking, asked): (Asking<'_>, DescribeObject)) -> Told {
        let connection = connection((asking, &asked.connection)).await?;
        let objects = self.objects((asking, &connection)).await?;
        let found = asking.works_out(move || find((&objects, &asked.object)));
        let object = match found.await? {
            Ok(object) => object.item.object,
            Err(why) => return Ok(listing::no_such_object(why)?),
        };
        let of = ObjectOf {
            connection: connection.id,
            object,
        };
        let described = asking.describe(of).await?;
        Ok(listing::detail((&described, self.databases(&connection)?))?)
    }

    async fn run_query(&self, (asking, asked): (Asking<'_>, RunQuery)) -> Told {
        let RunQuery {
            connection: name,
            query,
            reason: Reason(reason),
            max_rows,
        } = asked;
        let connection = connection((asking, &name)).await?;
        let request = AgentRequest {
            connection: connection.id,
            source: query.clone(),
            reason,
            // The broker lowers what is left open.
            limits: Limits {
                rows: max_rows.unwrap_or(MOST_ROWS),
                bytes: None,
                time: Duration::MAX,
            },
            answer_by: asking.answer_by,
        };
        let outcome = asking.submit(request).await?;
        let query = Query {
            connection,
            source: query.into(),
        };
        self.tell((asking, outcome, Some(query))).await
    }

    async fn result(&self, (asking, asked): (Asking<'_>, GetResult)) -> Told {
        let id = asked.request_id;
        let outcome = asking.result(id).await?;
        let query = self.sent().iter().find(|sent| sent.id == id).cloned();
        self.tell((asking, outcome, query.map(|sent| sent.query)))
            .await
    }

    async fn tell(
        &self,
        (asking, outcome, query): (Asking<'_>, Outcome<AgentFailure>, Option<Query>),
    ) -> Told {
        let Some(query) = query else {
            return Ok(outcome::outcome((outcome, Hints::default()))?);
        };
        if let Outcome::Pending { request: id, .. } | Outcome::Running { request: id } = outcome {
            self.remember(Sent { id, query });
            return Ok(outcome::outcome((outcome, Hints::default()))?);
        }
        let closest = match &outcome {
            Outcome::Failed { error, .. } => self.suggest((asking, error, &query)).await,
            Outcome::Done(_)
            | Outcome::Pending { .. }
            | Outcome::Running { .. }
            | Outcome::Denied { .. }
            | Outcome::Rejected { .. }
            | Outcome::Expired { .. }
            | Outcome::StoppedPartWay { .. } => None,
        };
        let hints = Hints {
            source: Some(query.source),
            closest,
        };
        Ok(outcome::outcome((outcome, hints))?)
    }

    fn remember(&self, new: Sent) {
        let mut sent = self.sent();
        sent.retain(|old| old.id != new.id);
        if sent.len() == MOST_REMEMBERED {
            sent.pop_front();
        }
        sent.push_back(new);
    }

    /// Nothing in here can be left half changed by a panic.
    fn sent(&self) -> MutexGuard<'_, VecDeque<Sent>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn objects(
        &self,
        (asking, connection): (Asking<'_>, &Connection),
    ) -> Result<Vec<Choice<CatalogObject>>, BrokerError> {
        let databases = self.databases(connection)?;
        let catalog = asking.catalog(connection.id).await?;
        let named = move || names::objects((catalog, databases));
        asking.works_out(named).await
    }

    /// The broker cannot connect to a type that is not there either.
    fn databases(&self, connection: &Connection) -> Result<DatabaseChoice, BrokerError> {
        let engine = self.engines.find(&connection.engine);
        let engine = engine.ok_or(BrokerError::Failed(AgentFailure::CannotConnect))?;
        Ok(engine.descriptor().databases)
    }

    /// The nearest real name, for a table or column that the database did not know. It is looked
    /// up like anything else, so there is none where the agent may not look.
    async fn suggest(
        &self,
        (asking, error, query): (Asking<'_>, &AgentFailure, &Query),
    ) -> Option<String> {
        let AgentFailure::Statement {
            code: Some(code),
            position: Some(position),
            ..
        } = error
        else {
            return None;
        };
        let asking = asking.for_at_most(SUGGESTS_WITHIN);
        let mut name = name_at((&query.source, *position));
        match code.as_str() {
            code if UNKNOWN_TABLE.contains(&code) => {
                let objects = self.objects((asking, &query.connection)).await.ok()?;
                let closest = move || closest((labels(&objects), &name.join(".")));
                asking.works_out(closest).await.ok()?
            }
            code if UNKNOWN_COLUMN.contains(&code) => {
                self.nearest_column((asking, query, name.pop()?)).await
            }
            _ => None,
        }
    }

    /// Among the columns of the tables that the query names.
    async fn nearest_column(
        &self,
        (asking, query, wanted): (Asking<'_>, &Query, String),
    ) -> Option<String> {
        let objects = self.objects((asking, &query.connection)).await.ok()?;
        let source = Arc::clone(&query.source);
        let named = asking.works_out(move || named_in((objects, &source)));
        let mut columns = vec![];
        for table in named.await.ok()?.into_iter().take(MOST_TABLES_SEARCHED) {
            let of = ObjectOf {
                connection: query.connection.id,
                object: table.item.object,
            };
            let fields = asking.describe(of).await.ok()?.detail.fields;
            columns.extend(fields.into_iter().filter_map(|mut field| field.path.pop()));
        }
        let closest = move || {
            let columns = columns.iter().map(|name| (name.as_str(), name.as_str()));
            closest((columns, &wanted))
        };
        asking.works_out(closest).await.ok()?
    }
}

/// The same for a name that is hidden and for one that does not exist, because all of it comes
/// from what the agent may see.
async fn connection((asking, name): (Asking<'_>, &str)) -> Told<Connection> {
    let visible = names::connections(asking.connections().await?);
    match find((&visible, name)) {
        Ok(found) => Ok(found.item.connection),
        Err(why) => Err(Refused::With(listing::no_such_connection(why)?)),
    }
}

impl ServerHandler for ConnectedAgent {
    fn get_info(&self) -> ServerConfig {
        let tools = ServerCapabilities::builder().enable_tools().build();
        ServerConfig::new(tools)
            .with_server_info(Implementation::new("datawicket", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools::all()))
    }

    /// Stops what it began when the agent leaves or takes the call back.
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let answer = tokio::select! {
            biased;
            () = self.hang_up.now.cancelled() => return Err(nobody_reads_this()),
            () = context.ct.cancelled() => return Err(nobody_reads_this()),
            answer = self.answer(call) => answer,
        };
        // What the app writes itself always becomes JSON.
        let answer = answer.map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
        Ok(CallToolResult::from(answer).into())
    }
}

fn nobody_reads_this() -> ErrorData {
    ErrorData::internal_error("cancelled", None)
}
