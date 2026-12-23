use std::{
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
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
    engine::{EngineError, Limits, RunEvent, RunRequest, RunSummary, Session},
};
use datawicket_secrets::{KeychainSealer, MemorySecrets};
use datawicket_store::{Connections as SavedConnections, OpenStore, Store};
use datawicket_tunnel::{AwsTools, OpenTunnel, TunnelError, TunnelSettings, Tunnels};
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::{sync::watch, time::Instant};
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

/// Everything around the connection manager, with nothing outside a temporary folder.
pub struct World {
    pub connections: Connections,
    pub server: Arc<FakeServer>,
    pub tunnels: Arc<FakeTunnels>,
    pub clock: Arc<TestClock>,
    pub secrets: Arc<MemorySecrets>,
    pub store: Store,
    pub path: PathBuf,
    _folder: TempDir,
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

impl World {
    pub async fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("datawicket.db");
        let secrets = Arc::new(MemorySecrets::default());
        let store = Store::open(OpenStore {
            path: path.clone(),
            sealer: Arc::new(KeychainSealer::load(secrets.as_ref()).await.unwrap()),
        })
        .await
        .unwrap();
        let files = AwsFiles {
            config: folder.path().join("config"),
            credentials: folder.path().join("credentials"),
        };
        fs::write(&files.config, AWS_CONFIG).unwrap();
        fs::write(&files.credentials, "").unwrap();
        let server = Arc::new(FakeServer::new());
        let tunnels = Arc::new(FakeTunnels::default());
        let clock = Arc::new(TestClock {
            start: Instant::now(),
            slept: Mutex::default(),
        });
        let setup = ConnectionSetup {
            engines: EngineRegistry::new(vec![Arc::new(FakeEngine::new(Arc::clone(&server)))]),
            store: store.clone(),
            secrets: secrets.clone(),
            aws: AwsProfiles::in_files(files),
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
        self.connections.open(key).await
    }

    /// Resolves once this many callers wait for one attempt to connect.
    pub async fn sees_waiting(&self, key: SessionKey, callers: usize) {
        self.server.sees_connects(1).await;
        while self.connections.parts.slots.waiting(key) < callers {
            tokio::task::yield_now().await;
        }
    }

    pub fn state(&self, key: SessionKey) -> watch::Receiver<ConnectionState> {
        self.connections.state(key)
    }

    pub fn elapsed(&self) -> Duration {
        self.clock.start.elapsed()
    }

    /// Plain SQL from outside the app.
    pub fn execute(&self, sql: &str) {
        let connection = rusqlite::Connection::open(&self.path).unwrap();
        connection.execute_batch(sql).unwrap();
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
        target: Target {
            hosts: vec![HostPort {
                host: "db.shop.example".to_owned(),
                port: 5432,
            }],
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

pub async fn finish(
    session: &Arc<dyn Session>,
    request: RunRequest,
) -> Result<RunSummary, EngineError> {
    let mut events = session.run(request).await.unwrap().events;
    while let Some(event) = events.recv().await {
        if let RunEvent::Finished(outcome) = event {
            return outcome;
        }
    }
    panic!("the events ended early")
}

pub async fn becomes(
    state: &mut watch::Receiver<ConnectionState>,
    expected: impl Fn(&ConnectionState) -> bool,
) {
    let waiting = state.wait_for(|state| expected(state));
    let found = tokio::time::timeout(Duration::from_secs(20 * 60), waiting).await;
    drop(found.unwrap().unwrap());
}
