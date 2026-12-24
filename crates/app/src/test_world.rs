pub mod with_postgres;

use std::{
    collections::BTreeSet,
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::{
        Connection, ConnectionId, EngineId, Environment, HostPort, Route, SignIn, TabId, Target,
        Tls,
    },
    edit::{PlannedEdit, RowEdit},
    engine::{
        Column, ConnectRequest, EditRequest, Engine, EngineDescriptor, EngineError, Language,
        ParsedUrl, Prepared, Preview, PreviewRequest, RunEvent, RunHandle, RunRequest, RunSummary,
        ServerInfo, Session, SpecError,
    },
    operation::{Operation, Risk},
    value::Value,
};
use datawicket_runtime::{ConnectionSetup, Connections, EngineRegistry, SystemClock};
use datawicket_secrets::{KeychainSealer, MemorySecrets};
use datawicket_store::{Connections as ConnectionStore, OpenStore, Store};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};
use gpui::{AppContext, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
use tempfile::TempDir;
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};

use crate::{
    bridge::Bridge,
    console::Workers,
    services::{ConnectionList, KnownConnections, Services},
};

/// Services around a database that does as it is told, with nothing outside a temporary folder.
pub struct World {
    pub database: Arc<FakeDatabase>,
    pub connections: Vec<Connection>,
    pub store: Store,
    list: ConnectionList,
    manager: Connections,
    runtime: Runtime,
    _folder: TempDir,
}

impl World {
    pub fn new(environments: &[Environment]) -> Self {
        let database = Arc::new(FakeDatabase::default());
        let engine = Arc::new(FakeEngine::new(Arc::clone(&database)));
        Self::with_engine(
            environments.iter().map(|it| connection(*it)).collect(),
            (database, engine),
        )
    }

    pub fn with_engine(
        connections: Vec<Connection>,
        (database, engine): (Arc<FakeDatabase>, Arc<dyn Engine>),
    ) -> Self {
        let runtime = Runtime::new().unwrap();
        let folder = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let store = runtime.block_on(async {
            let sealer = KeychainSealer::load(secrets.as_ref()).await.unwrap();
            let store = Store::open(OpenStore {
                path: folder.path().join("datawicket.db"),
                sealer: Arc::new(sealer),
            })
            .await
            .unwrap();
            let saved = ConnectionStore::new(store.clone());
            for connection in &connections {
                saved.create(connection.clone()).await.unwrap();
            }
            store
        });
        let engines = EngineRegistry::new(vec![engine]);
        let setup = ConnectionSetup {
            engines: engines.clone(),
            store: store.clone(),
            secrets,
            aws: AwsProfiles::in_files(AwsFiles {
                config: folder.path().join("config"),
                credentials: folder.path().join("credentials"),
            }),
            tunnels: Arc::new(Tunnels::new(TunnelSettings {
                home: folder.path().to_owned(),
                local_user: "nobody".to_owned(),
                ssh_agent: None,
                aws_tools: AwsTools {
                    aws: PathBuf::new(),
                    session_manager_plugin: PathBuf::new(),
                },
            })),
            clock: Arc::new(SystemClock),
        };
        let manager = runtime.block_on(async { Connections::new(setup) });
        Self {
            database,
            connections,
            list: ConnectionList {
                store: store.clone(),
                engines,
            },
            store,
            manager,
            runtime,
            _folder: folder,
        }
    }

    /// The world has to outlive them.
    pub fn services(&self, cx: &mut TestAppContext) -> Services {
        // The answers come from Tokio's threads.
        cx.executor().allow_parking();
        let bridge = Bridge::new(self.runtime.handle().clone());
        let loaded = self.runtime.block_on(self.list.load()).unwrap();
        let known = cx.new(|cx| KnownConnections::new(loaded, (self.list.clone(), &bridge), cx));
        Services {
            bridge,
            connections: self.manager.clone(),
            workers: Workers::default(),
            saved: ConnectionStore::new(self.store.clone()),
            known,
        }
    }

    /// Saves other settings for a connection, as its form does.
    pub fn save(&self, changed: Connection) {
        let saved = ConnectionStore::new(self.store.clone());
        self.block_on(saved.update(changed)).unwrap();
    }

    pub fn block_on<T>(&self, work: impl Future<Output = T>) -> T {
        self.runtime.block_on(work)
    }
}

/// Waits for something another thread does.
#[track_caller]
pub fn wait_until(
    cx: &mut VisualTestContext,
    mut is_true: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..1_000 {
        cx.run_until_parked();
        if is_true(cx) {
            return;
        }
        // Animations and timers in the window follow this clock instead of the real one.
        cx.executor().advance_clock(Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("it never happened");
}

/// Buttons act when the key goes up.
pub fn press_and_release(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    let keystroke = Keystroke::parse(key).unwrap();
    cx.simulate_event(KeyUpEvent { keystroke });
}

pub fn connection(environment: Environment) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "shop".to_owned(),
        engine: EngineId("fake".to_owned()),
        environment,
        target: Target {
            hosts: vec![HostPort {
                host: "localhost".to_owned(),
                port: 1,
            }],
            discover_hosts: false,
            user: None,
            database: None,
            options: vec![],
        },
        sign_in: SignIn::None,
        route: Route::Direct,
        tls: Tls::Off,
    }
}

#[derive(Default)]
pub struct FakeDatabase {
    /// Everything that got past the gate, and whether it was sent read only.
    pub ran: Mutex<Vec<(String, bool)>>,
    pub closed_tabs: Mutex<Vec<TabId>>,
    pub cancelled: Mutex<usize>,
    /// While it is set, no connection opens, and `linger` does not stop after it was cancelled.
    pub is_slow: watch::Sender<bool>,
    /// Shared by everything that is being prepared and never gets done.
    preparing: Arc<()>,
}

impl FakeDatabase {
    pub fn sources(&self) -> Vec<String> {
        let ran = self.ran.lock().unwrap();
        ran.iter().map(|(source, _)| source.clone()).collect()
    }

    async fn stop(&self, statement: &str) -> EngineError {
        if statement == "linger" {
            self.while_slow().await;
        }
        *self.cancelled.lock().unwrap() += 1;
        EngineError::Cancelled
    }

    async fn while_slow(&self) {
        let mut is_slow = self.is_slow.subscribe();
        is_slow.wait_for(|is_slow| !is_slow).await.unwrap();
    }

    pub fn is_preparing(&self) -> bool {
        Arc::strong_count(&self.preparing) > 1
    }
}

struct FakeEngine {
    database: Arc<FakeDatabase>,
    descriptor: EngineDescriptor,
}

impl FakeEngine {
    fn new(database: Arc<FakeDatabase>) -> Self {
        Self {
            database,
            descriptor: EngineDescriptor {
                id: EngineId("fake".to_owned()),
                name: "Fake",
                logo: "postgres",
                language: Language::Sql,
                url_schemes: &[],
                default_port: 1,
                sign_ins: &[],
                routes: &[],
            },
        }
    }
}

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

fn operation(source: &str) -> Operation {
    Operation {
        summary: source.to_owned(),
        source: source.to_owned(),
        risk: match source.split(' ').next() {
            Some("drop") => Risk::High,
            Some("update" | "linger") => Risk::Change,
            _ => Risk::Read,
        },
        objects: vec![],
        traits: BTreeSet::new(),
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
        split(source)
    }

    async fn connect(&self, _: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        self.database.while_slow().await;
        Ok(Arc::new(FakeSession(Arc::clone(&self.database))))
    }
}

struct FakeSession(Arc<FakeDatabase>);

fn unsupported<T>() -> Result<T, EngineError> {
    Err(EngineError::Unsupported("fake".to_owned()))
}

async fn perform(
    database: &FakeDatabase,
    request: &RunRequest,
    events: &mpsc::Sender<RunEvent>,
) -> Result<u64, EngineError> {
    let mut returned = 0;
    for (index, range) in split(&request.source).into_iter().enumerate() {
        let start = range.start;
        let operation = operation(&request.source[range]);
        if request.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        request.gate.admit(&operation).await?;
        let source = operation.source.clone();
        let sent = (source.clone(), request.read_only);
        database.ran.lock().unwrap().push(sent);
        let mut affected = None;
        events
            .send(RunEvent::Started { index, operation })
            .await
            .unwrap();
        match source.split(' ').next() {
            Some("select") => {
                let has_limit = request.limits.rows.get() <= 1_000;
                let rows = if has_limit { 3 } else { 5_000 };
                returned += rows;
                for event in answer(rows) {
                    events.send(event).await.ok();
                }
            }
            Some("say") => events.send(RunEvent::Notice(source)).await.unwrap(),
            Some("fail") => {
                return Err(EngineError::Query {
                    message: "no such column".to_owned(),
                    code: Some("42703".to_owned()),
                    position: Some(start + "fail ".len()),
                });
            }
            Some(word @ ("wait" | "linger")) => {
                request.cancel.cancelled().await;
                return Err(database.stop(word).await);
            }
            _ => affected = Some(5),
        }
        let done = RunEvent::OperationDone {
            index,
            affected,
            took: Duration::from_millis(1),
        };
        events.send(done).await.ok();
    }
    Ok(returned)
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
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        Ok(ServerInfo {
            version: "Fake 1.0".to_owned(),
            signed_in_as: Some("app_readonly".to_owned()),
        })
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        unsupported()
    }

    async fn describe(&self, _: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        unsupported()
    }

    async fn completion_data(
        &self,
        _: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        unsupported()
    }

    async fn definition(&self, _: &ObjectRef) -> Result<Option<String>, EngineError> {
        unsupported()
    }

    async fn browse(&self, _: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported()
    }

    fn browse_source(&self, _: &BrowseRequest) -> Result<String, EngineError> {
        unsupported()
    }

    async fn prepare(&self, source: &str) -> Result<Prepared, EngineError> {
        if source.contains("slow") {
            let _preparing = Arc::clone(&self.0.preparing);
            std::future::pending::<()>().await;
        }
        let operations = split(source)
            .into_iter()
            .map(|range| operation(&source[range]))
            .collect();
        Ok(Prepared {
            operations,
            complete: true,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let (sender, events) = mpsc::channel(8);
        let database = Arc::clone(&self.0);
        tokio::spawn(async move {
            let finished = perform(&database, &request, &sender)
                .await
                .map(|returned| RunSummary {
                    returned,
                    truncated: false,
                    took: Duration::from_millis(1),
                });
            sender.send(RunEvent::Finished(finished)).await.ok();
        });
        Ok(RunHandle { events })
    }

    async fn preview(&self, _: PreviewRequest) -> Result<Preview, EngineError> {
        unsupported()
    }

    fn plan_edits(&self, _: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported()
    }

    async fn apply_edits(&self, _: EditRequest) -> Result<(), EngineError> {
        unsupported()
    }

    async fn close_tab(&self, tab: TabId) {
        self.0.closed_tabs.lock().unwrap().push(tab);
    }

    async fn close(&self) {}
}
