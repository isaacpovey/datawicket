use std::{
    collections::BTreeSet,
    iter,
    ops::{ControlFlow, Range},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, Field, ObjectDetail, ObjectKind, ObjectRef},
    connection::{Connection, EngineId, RouteKind, SignInKind, TabId},
    edit::{PlannedEdit, RowEdit},
    engine::{
        Before, Column, ConnectRequest, DatabaseChoice, EditRequest, Engine, EngineDescriptor,
        EngineError, IamRegion, Language, Limits, Matched, ParsedUrl, PrepareRequest, Prepared,
        Preview, PreviewRequest, PreviewRow, Returns, RunEvent, RunHandle, RunRequest, RunSummary,
        SchemaChoice, ServerInfo, Session, SpecError, Stop,
    },
    operation::{Operation, Risk, Trait},
    value::Value,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// A database whose sources are scripts, one step to a line. It is as unhelpful as an engine
/// can be: it never looks at `read_only`, and asks the gate even after it was cancelled.
///
/// - `read x`, `change x`, `high x`, `hidden x`, `drop x` are operations.
/// - `surprise` before one keeps it out of what is known beforehand.
/// - `stubborn` does so too, and goes on after a refusal.
/// - `silent` before one tells nobody about it.
/// - `broken` before one loses the connection after sending it.
/// - `slow` before one says that it is done once told to go on.
/// - `wait` goes on when told to, or ends when cancelled. `deaf` only does the first.
/// - `driver x` fails with something that only the person may read.
/// - `rows n`, `print x`, `notice x`, `value x`, `more x` and `fail` do as they say. `fail` takes
///   a code and a position.
pub struct Database {
    pub sent: Mutex<Vec<String>>,
    pub previewed: Mutex<Vec<String>>,
    pub runs: Mutex<Vec<Ran>>,
    /// Which one each run and each preview was for.
    pub databases: Mutex<Vec<Option<String>>>,
    pub closed_tabs: Mutex<Vec<TabId>>,
    /// How many said that they are over.
    ended: Mutex<usize>,
    pub connected_to: Mutex<Vec<Connection>>,
    pub looked_up: Mutex<usize>,
    pub goes_on: watch::Sender<bool>,
    /// Connecting, preparing and looking up wait while this is false.
    pub answers: watch::Sender<bool>,
    /// Describing something waits while this is false.
    pub describes: watch::Sender<bool>,
    /// How many previews it answers.
    pub shows: watch::Sender<usize>,
    /// What connecting fails with, also when it is for a lookup.
    pub refusal: Mutex<Option<EngineError>>,
    /// What the catalog lists, all of them tables.
    pub tables: Mutex<Vec<String>>,
    /// What every table has.
    pub fields: Mutex<Vec<Field>>,
    pub comment: Mutex<Option<String>>,
    descriptor: EngineDescriptor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub tab: TabId,
    pub source: String,
    pub read_only: bool,
    pub limits: Limits,
}

impl Database {
    pub fn new() -> Self {
        Self {
            sent: Mutex::default(),
            previewed: Mutex::default(),
            runs: Mutex::default(),
            databases: Mutex::default(),
            closed_tabs: Mutex::default(),
            ended: Mutex::default(),
            connected_to: Mutex::default(),
            looked_up: Mutex::default(),
            goes_on: watch::Sender::new(false),
            answers: watch::Sender::new(true),
            describes: watch::Sender::new(true),
            shows: watch::Sender::new(usize::MAX),
            refusal: Mutex::default(),
            tables: Mutex::new(vec!["orders".to_owned()]),
            fields: Mutex::default(),
            comment: Mutex::default(),
            descriptor: EngineDescriptor {
                id: EngineId("fake".to_owned()),
                name: "Fake",
                logo: "fake",
                routing: datawicket_core::engine::Routing::Replica,
                language: Language::JavaScript,
                url_schemes: &[],
                default_port: 1,
                sign_ins: &[SignInKind::None],
                routes: &[RouteKind::Direct],
                iam_region: IamRegion::Unused,
                returns: Returns::Documents,
                databases: DatabaseChoice::OnePerRun { default: "test" },
                schemas: SchemaChoice::None,
            },
        }
    }

    pub fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }

    pub fn runs(&self) -> Vec<Ran> {
        self.runs.lock().unwrap().clone()
    }

    pub fn runs_ended(&self) -> usize {
        *self.ended.lock().unwrap()
    }

    fn is_for(&self, database: Option<String>) {
        self.databases.lock().unwrap().push(database);
    }

    fn look_up(&self) -> Result<(), EngineError> {
        *self.looked_up.lock().unwrap() += 1;
        self.refusal.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    async fn is_asked(&self) {
        let mut answers = self.answers.subscribe();
        answers.wait_for(|yes| *yes).await.unwrap();
    }
}

pub struct FakeEngine(pub Arc<Database>);

impl FakeEngine {
    pub fn session(&self) -> Arc<dyn Session> {
        Arc::new(ClientSession(Arc::new(Client {
            database: Arc::clone(&self.0),
            closed: CancellationToken::new(),
        })))
    }
}

struct Client {
    database: Arc<Database>,
    closed: CancellationToken,
}

fn unsupported<T>() -> Result<T, EngineError> {
    Err(EngineError::Unsupported("fake".to_owned()))
}

pub fn operation(source: &str) -> Operation {
    let (kind, object) = source.split_once(' ').unwrap();
    let (risk, traits) = match kind {
        "read" => (Risk::Read, None),
        "hidden" => (Risk::Read, Some(Trait::HiddenEffects)),
        "change" => (Risk::Change, None),
        "high" => (Risk::High, Some(Trait::ChangesSchema)),
        "drop" => (Risk::High, Some(Trait::DropsDatabase)),
        _ => panic!("no such operation"),
    };
    Operation {
        summary: source.to_owned(),
        source: source.to_owned(),
        risk,
        objects: vec![ObjectRef {
            kind: ObjectKind::Table,
            path: vec!["shop".to_owned(), object.to_owned()],
        }],
        traits: traits.into_iter().collect::<BTreeSet<_>>(),
    }
}

fn foreseen(line: &str) -> Option<Operation> {
    let (word, rest) = line.split_once(' ')?;
    match word {
        "read" | "hidden" | "change" | "high" | "drop" => Some(operation(line)),
        "silent" | "slow" | "broken" | "unanswered" => Some(operation(rest)),
        _ => None,
    }
}

struct Script {
    client: Arc<Client>,
    request: RunRequest,
    events: mpsc::Sender<RunEvent>,
}

type Step = ControlFlow<EngineError>;

impl Script {
    async fn run(self) {
        let outcome = self.steps().await.map(|()| RunSummary {
            returned: 0,
            truncated: false,
            took: Duration::from_millis(7),
        });
        self.tell(RunEvent::Finished(outcome)).await;
        *self.client.database.ended.lock().unwrap() += 1;
    }

    async fn steps(&self) -> Result<(), EngineError> {
        for (index, line) in self.request.source.lines().enumerate() {
            if let ControlFlow::Break(error) = self.step((index, line)).await {
                return Err(error);
            }
        }
        Ok(())
    }

    async fn step(&self, (index, line): (usize, &str)) -> Step {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "read" | "hidden" | "change" | "high" | "drop" => self.perform((index, line)).await,
            "surprise" => self.perform((index, rest)).await,
            "stubborn" => {
                let _refused = self.perform((index, rest)).await;
                Step::Continue(())
            }
            "silent" => self.send(rest).await,
            "slow" => {
                self.send(rest).await?;
                self.start((index, rest)).await;
                self.told_to_go_on().await;
                self.done(index).await;
                Step::Continue(())
            }
            "broken" => {
                self.send(rest).await?;
                self.start((index, rest)).await;
                Step::Break(EngineError::Lost)
            }
            "wait" => tokio::select! {
                biased;
                () = self.request.cancel.cancelled() => Step::Break(EngineError::Cancelled),
                () = self.client.closed.cancelled() => Step::Break(EngineError::Lost),
                () = self.told_to_go_on() => Step::Continue(()),
            },
            "unanswered" => self.stop_without_an_answer((index, rest)).await,
            "cut" => {
                self.request.cancel.cancelled().await;
                Step::Break(EngineError::Lost)
            }
            "deaf" => {
                self.told_to_go_on().await;
                Step::Continue(())
            }
            "driver" => Step::Break(EngineError::Driver(rest.to_owned())),
            "fail" => Step::Break(EngineError::Query {
                message: "no such table".to_owned(),
                code: rest.split_whitespace().next().map(str::to_owned),
                position: rest.split_whitespace().nth(1).map(|at| at.parse().unwrap()),
            }),
            _ => {
                self.show((word, rest)).await;
                Step::Continue(())
            }
        }
    }

    async fn stop_without_an_answer(&self, (index, source): (usize, &str)) -> Step {
        self.send(source).await?;
        self.start((index, source)).await;
        self.request.cancel.cancelled().await;
        Step::Break(EngineError::StopUnconfirmed(Stop::Cancelled))
    }

    async fn show(&self, (word, rest): (&str, &str)) {
        match word {
            "rows" => {
                let columns = vec![Column {
                    name: "id".to_owned(),
                    type_name: "int4".to_owned(),
                }];
                self.tell(RunEvent::Columns(columns)).await;
                let rows = (0..rest.parse().unwrap()).map(|id| vec![Value::Int32(id)]);
                self.tell(RunEvent::Rows(rows.collect())).await;
            }
            "print" => self.tell(RunEvent::Print(rest.to_owned())).await,
            "notice" => self.tell(RunEvent::Notice(rest.to_owned())).await,
            "value" => {
                let result = RunEvent::Result {
                    label: "result".to_owned(),
                    value: Value::Text(rest.to_owned()),
                };
                self.tell(result).await;
            }
            "more" => {
                let items = vec![Value::Text(rest.to_owned())];
                self.tell(RunEvent::MoreItems(items)).await;
            }
            _ => panic!("no such step"),
        }
    }

    async fn told_to_go_on(&self) {
        let mut goes_on = self.client.database.goes_on.subscribe();
        goes_on.wait_for(|yes| *yes).await.unwrap();
    }

    async fn send(&self, source: &str) -> Step {
        match self.request.gate.admit(&operation(source)).await {
            Ok(()) => {
                let mut sent = self.client.database.sent.lock().unwrap();
                sent.push(source.to_owned());
                Step::Continue(())
            }
            Err(refusal) => Step::Break(refusal.into()),
        }
    }

    async fn start(&self, (index, source): (usize, &str)) {
        let operation = operation(source);
        self.tell(RunEvent::Started {
            index,
            operation,
            on: None,
        })
        .await;
    }

    async fn perform(&self, (index, source): (usize, &str)) -> Step {
        self.send(source).await?;
        self.start((index, source)).await;
        self.done(index).await;
        Step::Continue(())
    }

    async fn done(&self, index: usize) {
        self.tell(RunEvent::OperationDone {
            index,
            affected: Some(3),
            took: Duration::ZERO,
            returned: None,
        })
        .await;
    }

    async fn tell(&self, event: RunEvent) {
        self.events.send(event).await.ok();
    }
}

#[async_trait]
impl Engine for FakeEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.0.descriptor
    }

    fn parse_url(&self, _url: &str) -> Result<ParsedUrl, SpecError> {
        Err(SpecError::UnknownUrl)
    }

    fn validate(&self, _connection: &Connection) -> Result<(), SpecError> {
        Ok(())
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        iter::once(0..source.len()).collect()
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        self.0.is_asked().await;
        if let Some(refusal) = self.0.refusal.lock().unwrap().clone() {
            return Err(refusal);
        }
        let mut connected_to = self.0.connected_to.lock().unwrap();
        connected_to.push(request.connection);
        Ok(self.session())
    }
}

struct ClientSession(Arc<Client>);

#[async_trait]
impl Session for ClientSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        Ok(ServerInfo {
            version: "Fake 1.0".to_owned(),
            signed_in_as: None,
        })
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.0.database.look_up()?;
        self.0.database.is_asked().await;
        let tables = self.0.database.tables.lock().unwrap();
        let tables = tables.iter().map(|table| CatalogObject {
            object: operation(&format!("read {table}")).objects.remove(0),
            estimated_rows: Some(3),
            size_bytes: None,
        });
        Ok(tables.collect())
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.0.database.look_up()?;
        let mut describes = self.0.database.describes.subscribe();
        describes.wait_for(|yes| *yes).await.unwrap();
        Ok(ObjectDetail {
            object: object.clone(),
            estimated_rows: None,
            size_bytes: None,
            comment: self.0.database.comment.lock().unwrap().clone(),
            fields: self.0.database.fields.lock().unwrap().clone(),
            indexes: Some(vec![]),
            relations: vec![],
            constraints: vec![],
            sampled_documents: None,
        })
    }

    async fn completion_data(
        &self,
        _objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        unsupported()
    }

    async fn definition(&self, _object: &ObjectRef) -> Result<Option<String>, EngineError> {
        unsupported()
    }

    async fn browse(&self, _request: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported()
    }

    fn browse_source(&self, _request: &BrowseRequest) -> Result<String, EngineError> {
        unsupported()
    }

    async fn count(&self, _request: &CountRequest) -> Result<u64, EngineError> {
        unsupported()
    }

    fn filter_source(&self, _request: &FilterRequest) -> Result<String, EngineError> {
        unsupported()
    }

    async fn prepare(
        &self,
        PrepareRequest { source, .. }: PrepareRequest<'_>,
    ) -> Result<Prepared, EngineError> {
        self.0.database.is_asked().await;
        Ok(Prepared {
            operations: source.lines().filter_map(foreseen).collect(),
            complete: !source.contains("surprise"),
            on: None,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        self.0.database.is_for(request.database.clone());
        self.0.database.runs.lock().unwrap().push(Ran {
            tab: request.tab,
            source: request.source.clone(),
            read_only: request.read_only,
            limits: request.limits,
        });
        let (sender, events) = mpsc::channel(8);
        let script = Script {
            client: Arc::clone(&self.0),
            request,
            events: sender,
        };
        tokio::spawn(script.run());
        Ok(RunHandle { events })
    }

    /// Reads the rows first, and then tries to make the change.
    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        self.0.database.is_for(request.database.clone());
        let so_far = self.0.database.previewed.lock().unwrap().len();
        let mut shows = self.0.database.shows.subscribe();
        shows.wait_for(|most| *most > so_far).await.unwrap();
        if request.before == Before::MayChange {
            self.0
                .database
                .previewed
                .lock()
                .unwrap()
                .push(String::new());
            return Ok(Preview::without_rows(Matched::DependsOnEarlier));
        }
        request.gate.admit(&operation("read orders")).await?;
        let source = request.operation.source.clone();
        if request.operation.risk > Risk::Read
            && request.gate.admit(&request.operation).await.is_ok()
        {
            self.0.database.sent.lock().unwrap().push(source.clone());
        }
        self.0.database.previewed.lock().unwrap().push(source);
        Ok(Preview {
            matched: Matched::Exact(3),
            columns: vec![],
            sample: vec![PreviewRow {
                before: vec![Value::Text("x".repeat(400 * 1024))],
                after: None,
            }],
        })
    }

    fn plan_edits(&self, _edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported()
    }

    async fn apply_edits(&self, _request: EditRequest) -> Result<(), EngineError> {
        unsupported()
    }

    async fn close_tab(&self, tab: TabId) {
        self.0.database.closed_tabs.lock().unwrap().push(tab);
    }

    async fn close(&self) {
        self.0.closed.cancel();
    }
}
