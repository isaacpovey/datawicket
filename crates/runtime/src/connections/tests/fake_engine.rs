use std::{
    collections::BTreeSet,
    iter,
    net::SocketAddr,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::{Connection, EngineId, RouteKind, ServerConnectionId, SignIn, SignInKind, TabId},
    edit::{PlannedEdit, RowEdit},
    engine::{
        ConnectRequest, DatabaseChoice, EditRequest, Engine, EngineDescriptor, EngineError,
        IamRegion, Language, ParsedUrl, PrepareRequest, Prepared, Preview, PreviewRequest, Returns,
        RunEvent, RunHandle, RunRequest, RunSummary, SchemaChoice, ServerInfo, Session, SpecError,
        Stop,
    },
    operation::{Operation, Risk},
    value::Value,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::world::eventually;

pub const VERSION: &str = "Fake 1.0";

/// A database that does as it is told, and remembers what it was asked.
pub struct FakeServer {
    pub connects: AtomicUsize,
    pub given_up: AtomicUsize,
    /// Connecting, checking or closing a session and accepting a run wait while this is false.
    pub answers: watch::Sender<bool>,
    pub refusal: Mutex<Option<EngineError>>,
    pub sessions: Mutex<Vec<Arc<FakeSession>>>,
    /// Where each session was connected to, and through what.
    pub reached: Mutex<Vec<(Connection, Option<SocketAddr>)>>,
}

pub struct FakeSession {
    answers: watch::Receiver<bool>,
    pub alive: AtomicBool,
    pub checks: AtomicUsize,
    pub check_fails_with: Mutex<Option<EngineError>>,
    pub closed: CancellationToken,
    /// Everything that got past the gate.
    pub sent: Mutex<Vec<String>>,
}

impl FakeServer {
    pub fn new() -> Self {
        Self {
            connects: AtomicUsize::new(0),
            given_up: AtomicUsize::new(0),
            answers: watch::Sender::new(true),
            refusal: Mutex::default(),
            sessions: Mutex::default(),
            reached: Mutex::default(),
        }
    }

    pub fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }

    pub fn sessions(&self) -> Vec<Arc<FakeSession>> {
        self.sessions.lock().unwrap().clone()
    }

    pub fn open_sessions(&self) -> usize {
        let sessions = self.sessions();
        sessions
            .iter()
            .filter(|it| !it.closed.is_cancelled())
            .count()
    }

    /// In every session together.
    pub fn sent(&self) -> Vec<String> {
        let sessions = self.sessions();
        sessions
            .iter()
            .flat_map(|session| session.sent.lock().unwrap().clone())
            .collect()
    }

    pub fn dies(&self) {
        for session in self.sessions() {
            session.alive.store(false, Ordering::SeqCst);
        }
    }

    pub async fn sees_connects(&self, expected: usize) {
        eventually(|| self.connects() >= expected).await;
    }

    pub async fn sees_given_up(&self, expected: usize) {
        eventually(|| self.given_up.load(Ordering::SeqCst) >= expected).await;
    }
}

pub struct FakeEngine {
    pub server: Arc<FakeServer>,
    pub descriptor: EngineDescriptor,
}

impl FakeEngine {
    pub fn new(server: Arc<FakeServer>) -> Self {
        Self {
            server,
            descriptor: EngineDescriptor {
                id: EngineId("fake".to_owned()),
                name: "Fake",
                logo: "fake",
                routing: datawicket_core::engine::Routing::Replica,
                language: Language::Sql,
                url_schemes: &[],
                default_port: 1,
                sign_ins: &[SignInKind::None, SignInKind::Password, SignInKind::AwsIam],
                routes: &[RouteKind::Direct, RouteKind::Ssh],
                iam_region: IamRegion::Used,
                returns: Returns::Rows,
                databases: DatabaseChoice::OnePerConnection,
                schemas: SchemaChoice::None,
            },
        }
    }
}

struct GivenUp<'a>(&'a FakeServer);

impl Drop for GivenUp<'_> {
    fn drop(&mut self) {
        self.0.given_up.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl Engine for FakeEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, _url: &str) -> Result<ParsedUrl, SpecError> {
        Err(SpecError::UnknownUrl)
    }

    fn validate(&self, connection: &Connection) -> Result<(), SpecError> {
        match connection.target.hosts.is_empty() {
            true => Err(SpecError::UnknownUrl),
            false => Ok(()),
        }
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        iter::once(0..source.len()).collect()
    }

    async fn connect(&self, request: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        let server = &self.server;
        server.connects.fetch_add(1, Ordering::SeqCst);
        let waiting = GivenUp(server);
        server
            .answers
            .subscribe()
            .wait_for(|yes| *yes)
            .await
            .unwrap();
        std::mem::forget(waiting);
        match request.connection.sign_in {
            SignIn::None => {}
            SignIn::Password | SignIn::AwsIam { .. } => {
                request.credentials.password().await?;
            }
        }
        if let Some(refusal) = server.refusal.lock().unwrap().clone() {
            return Err(refusal);
        }
        let session = Arc::new(FakeSession {
            answers: server.answers.subscribe(),
            alive: AtomicBool::new(true),
            checks: AtomicUsize::new(0),
            check_fails_with: Mutex::default(),
            closed: CancellationToken::new(),
            sent: Mutex::default(),
        });
        server.sessions.lock().unwrap().push(Arc::clone(&session));
        let reached = (request.connection, request.dial);
        server.reached.lock().unwrap().push(reached);
        Ok(Arc::new(Client(session)))
    }
}

/// Dropping the last one closes the socket, as with a real driver.
struct Client(Arc<FakeSession>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.closed.cancel();
    }
}

fn unsupported<T>() -> Result<T, EngineError> {
    Err(EngineError::Unsupported("fake".to_owned()))
}

fn operation(source: &str) -> Operation {
    Operation {
        summary: source.to_owned(),
        source: source.to_owned(),
        risk: match source {
            "begin" | "script" => Risk::High,
            "change" | "change and wait" => Risk::Change,
            _ => Risk::Read,
        },
        objects: vec![],
        traits: BTreeSet::new(),
    }
}

fn started((index, source): (usize, &str)) -> RunEvent {
    RunEvent::Started {
        index,
        operation: operation(source),
        // Engines without a server connection for each tab have no id for it.
        on: (source != "script").then(ServerConnectionId::generate),
    }
}

async fn send_forever(events: &mpsc::Sender<RunEvent>) {
    while events.send(RunEvent::Rows(vec![])).await.is_ok() {}
}

impl FakeSession {
    async fn stopped(&self, request: &RunRequest) {
        tokio::select! {
            () = request.cancel.cancelled() => {}
            () = self.closed.cancelled() => {}
        }
    }

    async fn flood(&self, request: &RunRequest, events: &mpsc::Sender<RunEvent>) {
        tokio::select! {
            () = self.stopped(request) => {}
            () = send_forever(events) => {}
        }
    }

    async fn answers(&self) -> Result<(), EngineError> {
        let mut answers = self.answers.clone();
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(EngineError::Lost),
            _ = answers.wait_for(|yes| *yes) => Ok(()),
        }
    }

    fn answer<T>(&self, answer: T) -> Result<T, EngineError> {
        match self.alive.load(Ordering::SeqCst) {
            true => Ok(answer),
            false => Err(EngineError::Lost),
        }
    }

    /// `None` ends the events without a word.
    async fn perform(
        &self,
        request: &RunRequest,
        events: &mpsc::Sender<RunEvent>,
    ) -> Option<Result<(), EngineError>> {
        let operation = operation(&request.source);
        if let Err(refusal) = request.gate.admit(&operation).await {
            return Some(Err(refusal.into()));
        }
        self.sent.lock().unwrap().push(request.source.clone());
        events.send(started((0, &request.source))).await.ok();
        match request.source.as_str() {
            "rows" => {
                let rows = vec![vec![Value::Text("secret".to_owned())]; 3];
                events.send(RunEvent::Rows(rows)).await.ok();
            }
            "wait" | "change and wait" => {
                self.stopped(request).await;
                return Some(Err(EngineError::Cancelled));
            }
            "wait and do not confirm" => {
                self.stopped(request).await;
                return Some(Err(EngineError::StopUnconfirmed(Stop::Cancelled)));
            }
            "flood" => {
                self.flood(request, events).await;
                return Some(Err(EngineError::Cancelled));
            }
            "flood until it is done" => {
                self.flood(request, events).await;
            }
            "flood and change" => {
                self.flood(request, events).await;
                events.send(started((1, "change"))).await.ok();
                return Some(Err(EngineError::StopUnconfirmed(Stop::Cancelled)));
            }
            "deaf" => std::future::pending().await,
            "fail" => {
                return Some(Err(EngineError::Query {
                    message: "no such table".to_owned(),
                    code: None,
                    position: None,
                }));
            }
            "vanish" => return None,
            _ => {}
        }
        Some(self.answer(()))
    }
}

#[async_trait]
impl Session for Client {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        self.0.checks.fetch_add(1, Ordering::SeqCst);
        self.0.answers().await?;
        if let Some(error) = self.0.check_fails_with.lock().unwrap().clone() {
            return Err(error);
        }
        self.0.answer(ServerInfo {
            version: VERSION.to_owned(),
            signed_in_as: None,
        })
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.0.answer(vec![])
    }

    async fn describe(&self, _object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        unsupported()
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

    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError> {
        self.0.answer(Prepared {
            operations: vec![operation(request.source)],
            complete: true,
            on: None,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        self.0.answers().await?;
        match request.source.as_str() {
            "unaccepted" => return unsupported(),
            "lost before it is accepted" => return Err(EngineError::Lost),
            _ => {}
        }
        let (sender, events) = mpsc::channel(8);
        let session = Arc::clone(&self.0);
        tokio::spawn(async move {
            let Some(outcome) = session.perform(&request, &sender).await else {
                return;
            };
            let summary = outcome.map(|()| RunSummary {
                returned: 0,
                truncated: false,
                took: Duration::ZERO,
            });
            sender.send(RunEvent::Finished(summary)).await.ok();
        });
        Ok(RunHandle { events })
    }

    async fn preview(&self, _request: PreviewRequest) -> Result<Preview, EngineError> {
        unsupported()
    }

    fn plan_edits(&self, _edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported()
    }

    async fn apply_edits(&self, _request: EditRequest) -> Result<(), EngineError> {
        unsupported()
    }

    async fn close_tab(&self, _tab: TabId) {}

    async fn close(&self) {
        self.0.closed.cancel();
        let mut answers = self.0.answers.clone();
        answers.wait_for(|yes| *yes).await.unwrap();
    }
}
