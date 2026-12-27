use std::{
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    connection::{
        AgentId, Connection, ConnectionId, EngineId, Environment, HostPort, Route, SignIn, TabId,
        Target, Tls,
    },
    engine::{Engine, EngineError, Limits, RunEvent, RunRequest, RunSummary, Session},
    seal::{Seal, Sealer},
};
use datawicket_secrets::{KeychainSealer, MemorySecrets};
use datawicket_store::{Connections as SavedConnections, OpenStore, Store};
use datawicket_tunnel::{AwsTools, OpenTunnel, TunnelError, TunnelSettings, Tunnels};
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::fake_engine::{FakeEngine, FakeServer};
use crate::connections::{
    Clock, ConnectionError, ConnectionSetup, ConnectionState, Connections, ConsoleGate,
    EngineRegistry, Owner, SessionKey,
    tunnels::{OpenedTunnel, TunnelSource},
};

const AWS_CONFIG: &str = "
[profile shop]
region = eu-west-1
aws_access_key_id = AKIDEXAMPLE
aws_secret_access_key = example

[profile no-region]
aws_access_key_id = AKIDEXAMPLE
aws_secret_access_key = example
";

/// Far more than any wait in these tests takes, so that a regression fails instead of hanging.
const SOON: Duration = Duration::from_secs(10);

/// Everything around the connection manager, with nothing outside a temporary folder.
pub struct World {
    pub connections: Connections,
    pub server: Arc<FakeServer>,
    pub tunnels: Arc<FakeTunnels>,
    pub clock: Arc<TestClock>,
    pub secrets: Arc<MemorySecrets>,
    pub store: Store,
    pub checks: Arc<AtomicUsize>,
    pub path: PathBuf,
    _folder: TempDir,
}

struct CountingSealer {
    key: KeychainSealer,
    checks: Arc<AtomicUsize>,
}

impl Sealer for CountingSealer {
    fn seal(&self, content: &[u8]) -> Seal {
        self.key.seal(content)
    }

    fn verify(&self, content: &[u8], seal: &Seal) -> bool {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.key.verify(content, seal)
    }
}

/// Follows Tokio's clock, which stands still while the Mac sleeps.
pub struct TestClock {
    start: Instant,
    slept: Mutex<Duration>,
}

impl TestClock {
    pub fn sleep(&self, time: Duration) {
        *self.slept.lock().unwrap() += time;
    }
}

impl Clock for TestClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + self.start.elapsed() + *self.slept.lock().unwrap()
    }
}

#[derive(Default)]
pub struct FakeTunnels {
    pub opened: AtomicUsize,
    pub open: Arc<AtomicUsize>,
    pub links: Mutex<Vec<CancellationToken>>,
    pub refusal: Mutex<Option<TunnelError>>,
    ports: AtomicU16,
}

struct FakeTunnel {
    port: u16,
    cut: CancellationToken,
    open: Arc<AtomicUsize>,
}

impl FakeTunnels {
    pub fn cut(&self) {
        for link in self.links.lock().unwrap().iter() {
            link.cancel();
        }
    }
}

#[async_trait]
impl TunnelSource for FakeTunnels {
    async fn open(
        &self,
        request: OpenTunnel,
    ) -> Result<Option<Arc<dyn OpenedTunnel>>, TunnelError> {
        if request.route == Route::Direct {
            return Ok(None);
        }
        self.opened.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        if let Some(refusal) = self.refusal.lock().unwrap().take() {
            return Err(refusal);
        }
        let cut = CancellationToken::new();
        self.links.lock().unwrap().push(cut.clone());
        self.open.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Arc::new(FakeTunnel {
            port: 1 + self.ports.fetch_add(1, Ordering::SeqCst),
            cut,
            open: Arc::clone(&self.open),
        })))
    }
}

#[async_trait]
impl OpenedTunnel for FakeTunnel {
    fn local_address(&self) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, self.port).into()
    }

    async fn closed(&self) {
        self.cut.cancelled().await;
    }
}

impl Drop for FakeTunnel {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

fn aws_profiles(folder: &Path) -> AwsProfiles {
    let files = AwsFiles {
        config: folder.join("config"),
        credentials: folder.join("credentials"),
    };
    fs::write(&files.config, AWS_CONFIG).unwrap();
    fs::write(&files.credentials, "").unwrap();
    AwsProfiles::in_files(files)
}

impl World {
    pub async fn new() -> Self {
        let server = Arc::new(FakeServer::new());
        let engine = Arc::new(FakeEngine::new(Arc::clone(&server)));
        Self::with((server, engine)).await
    }

    pub async fn with((server, engine): (Arc<FakeServer>, Arc<dyn Engine>)) -> Self {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("datawicket.db");
        let secrets = Arc::new(MemorySecrets::default());
        let checks = Arc::new(AtomicUsize::default());
        let store = Store::open(OpenStore {
            path: path.clone(),
            sealer: Arc::new(CountingSealer {
                key: KeychainSealer::load(secrets.as_ref()).await.unwrap(),
                checks: Arc::clone(&checks),
            }),
        })
        .await
        .unwrap();
        let tunnels = Arc::new(FakeTunnels::default());
        let clock = Arc::new(TestClock {
            start: Instant::now(),
            slept: Mutex::default(),
        });
        let setup = ConnectionSetup {
            engines: EngineRegistry::new(vec![engine]),
            store: store.clone(),
            secrets: secrets.clone(),
            aws: aws_profiles(folder.path()),
            tunnels: Arc::new(Tunnels::new(TunnelSettings {
                home: folder.path().to_owned(),
                local_user: "nobody".to_owned(),
                ssh_agent: None,
                aws_tools: AwsTools {
                    aws: PathBuf::new(),
                    session_manager_plugin: PathBuf::new(),
                },
            })),
            clock: clock.clone(),
        };
        Self {
            connections: Connections::through(tunnels.clone(), setup),
            server,
            tunnels,
            clock,
            secrets,
            store,
            checks,
            path,
            _folder: folder,
        }
    }

    pub fn saved(&self) -> SavedConnections {
        SavedConnections::new(self.store.clone())
    }

    /// Saves it and returns the person's key for it.
    pub async fn save(&self, connection: Connection) -> SessionKey {
        let key = person(connection.id);
        self.saved().create(connection).await.unwrap();
        key
    }

    pub async fn open(&self, key: SessionKey) -> Result<Arc<dyn Session>, ConnectionError> {
        soon(self.connections.open(key)).await
    }

    pub fn elapsed(&self) -> Duration {
        self.clock.start.elapsed()
    }

    /// Plain SQL from outside the app.
    pub fn execute(&self, sql: &str) {
        let connection = rusqlite::Connection::open(&self.path).unwrap();
        connection.execute_batch(sql).unwrap();
    }

    /// Makes every change to this table fail from now on, while all of it can still be read. Its
    /// index then leads to a page that is not one of an index.
    pub fn refuse_changes_to(&self, table: &str) {
        self.execute(&format!(
            "create table wrong (it);
             pragma writable_schema = on;
             update sqlite_schema set
                 rootpage = (select rootpage from sqlite_schema where name = 'wrong')
             where tbl_name = '{table}' and type = 'index';
             delete from sqlite_schema where name = 'wrong';
             pragma writable_schema = reset;"
        ));
    }
}

pub fn person(connection: ConnectionId) -> SessionKey {
    SessionKey {
        connection,
        owner: Owner::Person,
    }
}

pub fn agent(connection: ConnectionId) -> SessionKey {
    SessionKey {
        connection,
        owner: Owner::Agent(AgentId::generate()),
    }
}

pub fn direct() -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "shop".to_owned(),
        engine: EngineId("fake".to_owned()),
        environment: Environment::Development,
        read_only: false,
        target: Target {
            hosts: vec![HostPort {
                host: "db.shop.example".to_owned(),
                port: 5432,
            }],
            reader: None,
            discover_hosts: false,
            user: Some("reader".to_owned()),
            database: None,
            options: vec![],
        },
        sign_in: SignIn::None,
        route: Route::Direct,
        tls: Tls::Off,
    }
}

pub fn through_ssh() -> Connection {
    Connection {
        route: Route::Ssh {
            host: "bastion.shop.example".to_owned(),
            port: 22,
            user: "shop".to_owned(),
            key: None,
        },
        ..direct()
    }
}

pub fn request(source: &str) -> RunRequest {
    RunRequest {
        tab: TabId::generate(),
        source: source.to_owned(),
        database: None,
        schema: None,
        on: None,
        limits: Limits {
            rows: 500.try_into().unwrap(),
            bytes: None,
            time: Duration::from_secs(60),
        },
        read_only: false,
        gate: Arc::new(ConsoleGate::Writable),
        cancel: CancellationToken::new(),
    }
}

pub async fn soon<T>(work: impl Future<Output = T>) -> T {
    timeout(SOON, work).await.unwrap()
}

pub async fn eventually(is_so: impl Fn() -> bool) {
    soon(async {
        while !is_so() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
}

pub async fn run(session: &Arc<dyn Session>, request: RunRequest) -> mpsc::Receiver<RunEvent> {
    soon(session.run(request)).await.unwrap().events
}

pub async fn finish(
    session: &Arc<dyn Session>,
    request: RunRequest,
) -> Result<RunSummary, EngineError> {
    outcome(&mut run(session, request).await).await
}

/// Reads whatever is left of a run.
pub async fn outcome(events: &mut mpsc::Receiver<RunEvent>) -> Result<RunSummary, EngineError> {
    while let Some(event) = soon(events.recv()).await {
        if let RunEvent::Finished(outcome) = event {
            return outcome;
        }
    }
    panic!("the events ended early")
}

pub async fn becomes(
    mut state: watch::Receiver<ConnectionState>,
    expected: impl Fn(&ConnectionState) -> bool,
) {
    drop(soon(state.wait_for(expected)).await.unwrap());
}
