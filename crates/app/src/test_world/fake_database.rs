use std::{
    collections::BTreeSet,
    iter,
    ops::Range,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, CompletionObject, ObjectDetail, ObjectRef},
    connection::{Connection, EngineId, ServerConnectionId, TabId},
    edit::{PlannedEdit, RowEdit},
    engine::{
        Column, ConnectRequest, DatabaseChoice, EditRequest, Engine, EngineDescriptor, EngineError,
        IamRegion, Language, ParsedUrl, PrepareRequest, Prepared, Preview, PreviewRequest,
        Returned, Returns, RunEvent, RunHandle, RunRequest, RunSummary, SchemaChoice, ServerInfo,
        Session, SpecError, Stop,
    },
    operation::{Operation, Risk, Trait},
    value::Value,
};
use tokio::sync::{mpsc, watch};

use super::fake_rows::FakeRows;

#[derive(Default)]
pub struct FakeDatabase {
    /// Everything that got past the gate, and whether it was sent read only.
    pub ran: Mutex<Vec<(String, bool)>>,
    /// The one each run asked for.
    pub databases: Mutex<Vec<Option<String>>>,
    /// Of every run and every look at a source before one.
    pub schemas: Mutex<Vec<Option<String>>>,
    /// The one that every tab is on.
    connection: Mutex<Option<ServerConnectionId>>,
    pub closed_tabs: Mutex<Vec<TabId>>,
    pub cancelled: Mutex<usize>,
    /// While it is set, no connection opens, `hold` does not end, and `linger` does not stop after
    /// it was cancelled.
    pub is_slow: watch::Sender<bool>,
    pub catalog: Mutex<Vec<CatalogObject>>,
    /// How often it was asked for the catalog.
    pub catalogs_asked: Mutex<usize>,
    /// Why it does not answer about the catalog.
    pub catalog_fails: Mutex<Option<EngineError>>,
    /// While it is set, answers about the catalog stay on their way.
    pub holds_catalog: watch::Sender<bool>,
    /// What it answers about names. An error until there is something.
    pub names: Mutex<Option<CompletionData>>,
    pub names_asked: Mutex<usize>,
    /// While it is set, answers about names stay on their way.
    pub holds_names: watch::Sender<bool>,
    /// What it answers about fields. An error for what is not here.
    pub samples: Mutex<Vec<CompletionObject>>,
    /// While it is set, answers about fields stay on their way.
    pub holds_samples: watch::Sender<bool>,
    /// The collections that somebody asked the fields of.
    pub sampled: Mutex<Vec<ObjectRef>>,
    pub connects: Mutex<usize>,
    /// What it knows about its objects, and the source of each one it has that of.
    pub details: Mutex<Vec<ObjectDetail>>,
    pub sources_of: Mutex<Vec<(ObjectRef, String)>>,
    /// Everything it was asked to describe.
    pub described: Mutex<Vec<ObjectRef>>,
    /// While it is set, answers about one object stay on their way.
    pub holds_details: watch::Sender<bool>,
    pub rows: FakeRows,
    pub replica: Mutex<Option<Arc<FakeRows>>>,
    /// While it is set, nobody hears how much a change would reach.
    pub holds_previews: watch::Sender<bool>,
    /// Why connecting fails. Signing in to AWS puts it right.
    pub refuses: Mutex<Option<EngineError>>,
    /// AWS profiles.
    pub signed_in_to: Mutex<Vec<String>>,
    pub passwords: Mutex<Vec<String>>,
    /// Shared by everything that is being prepared and never gets done.
    preparing: Arc<()>,
    /// Shared by the sessions that are open.
    open: Arc<()>,
}

impl FakeDatabase {
    /// What was set on the connection before is gone.
    pub fn reconnect(&self) {
        *self.connection.lock().unwrap() = None;
    }

    fn started(&self, (index, operation): (usize, Operation)) -> RunEvent {
        RunEvent::Started {
            index,
            operation,
            on: Some(self.connection()),
        }
    }

    fn connection(&self) -> ServerConnectionId {
        let mut connection = self.connection.lock().unwrap();
        *connection.get_or_insert_with(ServerConnectionId::generate)
    }

    pub fn sources(&self) -> Vec<String> {
        let ran = self.ran.lock().unwrap();
        ran.iter().map(|(source, _)| source.clone()).collect()
    }

    async fn stop(&self, statement: &str) -> EngineError {
        if matches!(statement, "linger" | "dawdle") {
            self.while_slow().await;
        }
        *self.cancelled.lock().unwrap() += 1;
        EngineError::Cancelled
    }

    async fn sample(&self, objects: &[ObjectRef]) -> Result<CompletionData, EngineError> {
        self.sampled.lock().unwrap().extend_from_slice(objects);
        let mut holds_samples = self.holds_samples.subscribe();
        holds_samples.wait_for(|holds| !holds).await.unwrap();
        let samples = self.samples.lock().unwrap().clone();
        let of = |object: &ObjectRef| samples.iter().find(|it| it.object == *object).cloned();
        match objects.iter().map(of).collect() {
            Some(objects) => Ok(CompletionData {
                objects,
                ..CompletionData::default()
            }),
            None => unsupported(),
        }
    }

    pub async fn while_slow(&self) {
        let mut is_slow = self.is_slow.subscribe();
        is_slow.wait_for(|is_slow| !is_slow).await.unwrap();
    }

    pub fn is_preparing(&self) -> bool {
        Arc::strong_count(&self.preparing) > 1
    }

    pub fn open_sessions(&self) -> usize {
        Arc::strong_count(&self.open) - 1
    }
}

pub struct FakeEngine {
    database: Arc<FakeDatabase>,
    descriptor: EngineDescriptor,
}

impl FakeEngine {
    pub const SCRIPTS: &str = "scripts";

    pub fn new(database: Arc<FakeDatabase>) -> Self {
        Self {
            database,
            descriptor: EngineDescriptor {
                id: EngineId("fake".to_owned()),
                name: "Fake",
                logo: "postgres",
                routing: datawicket_core::engine::Routing::Replica,
                language: Language::Sql,
                url_schemes: &[],
                default_port: 1,
                sign_ins: &[],
                routes: &[],
                iam_region: IamRegion::Used,
                returns: Returns::Rows,
                databases: DatabaseChoice::OnePerConnection,
                schemas: SchemaChoice::OnePerTab,
            },
        }
    }

    pub fn for_scripts(database: Arc<FakeDatabase>) -> Self {
        let engine = Self::new(database);
        Self {
            descriptor: EngineDescriptor {
                id: EngineId(Self::SCRIPTS.to_owned()),
                routing: datawicket_core::engine::Routing::ReadPreference,
                language: Language::JavaScript,
                returns: Returns::Documents,
                databases: DatabaseChoice::OnePerRun { default: "test" },
                schemas: SchemaChoice::None,
                ..engine.descriptor
            },
            ..engine
        }
    }
}

const SCRIPT: &str = "script";
const SURPRISE: &str = "surprise ";

fn split(source: &str) -> Vec<Range<usize>> {
    let mut end = 0;
    source
        .split_inclusive(';')
        .map(|part| {
            let start = end + part.len() - part.trim_start().len();
            end += part.len();
            start..start + part.trim_matches([' ', '\n', ';']).len()
        })
        .filter(|range| !range.is_empty())
        .collect()
}

/// A `surprise` only shows when it runs.
fn operation(source: &str) -> Operation {
    let source = source.strip_prefix(SURPRISE).unwrap_or(source);
    Operation {
        summary: source.to_owned(),
        source: source.to_owned(),
        risk: match source.split(' ').next() {
            Some("drop") => Risk::High,
            Some("update" | "linger" | "call" | "insist" | "ignore" | "spoil") => Risk::Change,
            _ => Risk::Read,
        },
        objects: vec![],
        traits: match source.starts_with("call ") || source.starts_with(SCRIPT) {
            true => BTreeSet::from([Trait::HiddenEffects]),
            false => BTreeSet::new(),
        },
    }
}

#[async_trait]
impl Engine for FakeEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, _: &str) -> Result<ParsedUrl, SpecError> {
        Err(SpecError::UnknownUrl)
    }

    fn validate(&self, _: &Connection) -> Result<(), SpecError> {
        Ok(())
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        match self.descriptor.returns {
            Returns::Rows => split(source),
            Returns::Documents => iter::once(0..source.len()).collect(),
        }
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        let mut session = FakeSession::start(&self.database).await?;
        let target = request.connection.target;
        if target.hosts.iter().any(|host| host.host == "replica")
            || target.read_preference() == Some("secondary")
        {
            session.replica = self.database.replica.lock().unwrap().clone();
        }
        Ok(Arc::new(session))
    }
}

#[derive(Clone)]
pub struct FakeSession {
    replica: Option<Arc<FakeRows>>,
    database: Arc<FakeDatabase>,
    _open: Arc<()>,
}

impl FakeSession {
    pub async fn open(database: &Arc<FakeDatabase>) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(Self::start(database).await?))
    }

    async fn start(database: &Arc<FakeDatabase>) -> Result<Self, EngineError> {
        database.while_slow().await;
        *database.connects.lock().unwrap() += 1;
        match database.refuses.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(Self {
                replica: None,
                database: Arc::clone(database),
                _open: Arc::clone(&database.open),
            }),
        }
    }
}

async fn released(holds: &watch::Sender<bool>) {
    let mut holds = holds.subscribe();
    holds.wait_for(|holds| !holds).await.unwrap();
}

fn unsupported<T>() -> Result<T, EngineError> {
    Err(EngineError::Unsupported("fake".to_owned()))
}

async fn perform(
    database: &FakeDatabase,
    request: &RunRequest,
    events: &mpsc::Sender<RunEvent>,
) -> Result<u64, EngineError> {
    if request.source.starts_with("refuse") {
        return unsupported();
    }
    let mut returned = 0;
    for (index, range) in split(&request.source).into_iter().enumerate() {
        let start = range.start;
        if let Some(said) = said_by_script(&request.source[range.clone()]) {
            for event in said {
                events.send(event).await.ok();
            }
            continue;
        }
        let operation = operation(&request.source[range]);
        if request.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        request.gate.admit(&operation).await?;
        let source = operation.source.clone();
        let sent = (source.clone(), request.read_only);
        database.ran.lock().unwrap().push(sent);
        let (mut affected, mut found) = (None, None);
        let started = database.started((index, operation));
        events.send(started).await.unwrap();
        end_early(database, request, (&source, start)).await?;
        match source.split(' ').next() {
            Some("select") => {
                let has_limit = request.limits.rows.get() <= 1_000;
                let rows = if has_limit { 3 } else { 5_000 };
                returned += rows;
                for event in answer(rows) {
                    events.send(event).await.ok();
                }
            }
            Some("find") => found = Some(one_document()),
            Some("say") => events.send(RunEvent::Notice(source)).await.unwrap(),
            _ => affected = Some(5),
        }
        let done = RunEvent::OperationDone {
            index,
            affected,
            returned: found,
            took: Duration::from_millis(1),
        };
        events.send(done).await.ok();
    }
    Ok(returned)
}

async fn end_early(
    database: &FakeDatabase,
    request: &RunRequest,
    (source, start): (&str, usize),
) -> Result<(), EngineError> {
    match source.split(' ').next() {
        Some(word @ ("fail" | "spoil")) => {
            if word == "spoil" {
                request.cancel.cancelled().await;
            }
            Err(EngineError::Query {
                message: "no such column".to_owned(),
                code: Some("42703".to_owned()),
                position: Some(start + "fail ".len()),
            })
        }
        Some("hold") => {
            database.while_slow().await;
            Ok(())
        }
        Some(word @ ("wait" | "linger" | "dawdle")) => {
            request.cancel.cancelled().await;
            Err(database.stop(word).await)
        }
        // Too late to stop it.
        Some("insist") => {
            request.cancel.cancelled().await;
            Ok(())
        }
        // One of them reads.
        Some("ignore" | "ignored") => {
            request.cancel.cancelled().await;
            Err(EngineError::StopUnconfirmed(Stop::Cancelled))
        }
        _ => Ok(()),
    }
}

/// What a script does without asking the database.
fn said_by_script(words: &str) -> Option<Vec<RunEvent>> {
    let left = |label: &str, value| {
        let label = label.to_owned();
        Some(vec![RunEvent::Result { label, value }])
    };
    let words: Vec<_> = words.split(' ').collect();
    match words[..] {
        ["print", text] => Some(vec![RunEvent::Print(text.to_owned())]),
        ["print", text, times] => {
            let print = RunEvent::Print(text.to_owned());
            Some(vec![print; times.parse().unwrap()])
        }
        ["leave", label] => left(label, Value::Int32(7)),
        ["leave", label, count] => left(label, documents(count.parse().unwrap())),
        _ => None,
    }
}

fn document(id: i32) -> Value {
    Value::Document(vec![("_id".to_owned(), Value::Int32(id))])
}

fn one_document() -> Returned {
    Returned {
        count: 1,
        values: vec![document(0)],
    }
}

fn documents(count: i32) -> Value {
    Value::Array((0..count).map(document).collect())
}

fn answer(rows: u64) -> [RunEvent; 2] {
    let columns = ["id", "name"].map(|name| Column {
        name: name.to_owned(),
        type_name: "text".to_owned(),
    });
    let rows = (0..rows)
        .map(|row| vec![Value::Text(row.to_string()), Value::Null])
        .collect();
    [RunEvent::Columns(columns.to_vec()), RunEvent::Rows(rows)]
}

#[async_trait]
impl Session for FakeSession {
    fn writer(&self) -> Option<Arc<dyn Session>> {
        self.replica.as_ref()?;
        Some(Arc::new(Self {
            replica: None,
            ..self.clone()
        }))
    }

    async fn server(&self) -> Result<ServerInfo, EngineError> {
        Ok(ServerInfo {
            version: "Fake 1.0".to_owned(),
            signed_in_as: Some("app_readonly".to_owned()),
        })
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        *self.database.catalogs_asked.lock().unwrap() += 1;
        let catalog = self.database.catalog.lock().unwrap().clone();
        released(&self.database.holds_catalog).await;
        match self.database.catalog_fails.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(catalog),
        }
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.database.described.lock().unwrap().push(object.clone());
        let details = self.database.details.lock().unwrap().clone();
        released(&self.database.holds_details).await;
        let detail = details.into_iter().find(|it| it.object == *object);
        detail.map_or_else(unsupported, Ok)
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        if let Some(objects) = objects {
            return self.database.sample(objects).await;
        }
        *self.database.names_asked.lock().unwrap() += 1;
        let names = self.database.names.lock().unwrap().clone();
        released(&self.database.holds_names).await;
        names.map_or_else(unsupported, Ok)
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        let sources = self.database.sources_of.lock().unwrap().clone();
        released(&self.database.holds_details).await;
        let source = sources.into_iter().find(|(of, _)| of == object);
        Ok(source.map(|(_, source)| source))
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        self.replica
            .as_deref()
            .unwrap_or(&self.database.rows)
            .browse(request)
            .await
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        let filter = request.filter.as_ref();
        let filter = filter.map(|it| format!(" where {it}"));
        let object = request.object.path.join(".");
        let sort = request.sort.as_ref();
        let sort = sort.map(|it| format!(" order by {}", it.path.join(".")));
        Ok(format!(
            "select * from {object}{}{}",
            filter.unwrap_or_default(),
            sort.unwrap_or_default()
        ))
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        self.database.rows.count(request.filter.clone()).await
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        Ok(FakeRows::filter(request))
    }

    async fn prepare(
        &self,
        PrepareRequest { source, place }: PrepareRequest<'_>,
    ) -> Result<Prepared, EngineError> {
        let schema = place.and_then(|place| place.schema).map(str::to_owned);
        self.database.schemas.lock().unwrap().push(schema);
        if source.contains("slow") {
            let _preparing = Arc::clone(&self.database.preparing);
            std::future::pending::<()>().await;
        }
        let operations = split(source)
            .into_iter()
            .map(|range| &source[range])
            .filter(|written| !written.starts_with(SURPRISE))
            .map(operation)
            .collect();
        Ok(Prepared {
            operations,
            complete: !source.starts_with(SCRIPT),
            on: Some(self.database.connection()),
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let (sender, events) = mpsc::channel(8);
        let database = Arc::clone(&self.database);
        tokio::spawn(async move {
            let asked = request.database.clone();
            database.databases.lock().unwrap().push(asked);
            let asked = request.schema.clone();
            database.schemas.lock().unwrap().push(asked);
            let is_lost = request.on.is_some_and(|on| on != database.connection());
            let performed = match is_lost {
                true => Err(EngineError::Reconnected),
                false => perform(&database, &request, &sender).await,
            };
            let finished = performed.map(|returned| RunSummary {
                returned,
                truncated: false,
                took: Duration::from_millis(1),
            });
            sender.send(RunEvent::Finished(finished)).await.ok();
        });
        Ok(RunHandle { events })
    }

    async fn preview(&self, _: PreviewRequest) -> Result<Preview, EngineError> {
        released(&self.database.holds_previews).await;
        unsupported()
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        if let Some(error) = self.database.rows.refuses_plan.lock().unwrap().take() {
            return Err(error);
        }
        let planned = edits.iter().map(FakeRows::plan);
        Ok(planned.map(|source| PlannedEdit { source }).collect())
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        self.database.rows.save(request).await
    }

    async fn close_tab(&self, tab: TabId) {
        self.database.closed_tabs.lock().unwrap().push(tab);
    }

    async fn close(&self) {}
}
