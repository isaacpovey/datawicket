mod fake_database;
pub mod fake_rows;
mod late_clock;
mod open_browser;
pub mod outline;
mod pretend;
pub mod programs;
pub mod screen_reader;
pub mod slow_secrets;
pub mod with_mongo;
pub mod with_postgres;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    connection::{
        Connection, ConnectionId, EngineId, Environment, HostPort, Route, SignIn, Target, Tls,
    },
    engine::Engine,
};
use datawicket_link::BRIDGE_NAME;
use datawicket_runtime::{
    Broker, BrokerSetup, ConnectionSetup, Connections, EngineRegistry, SystemClock,
};
use datawicket_secrets::{KeychainSealer, MemorySecrets};
use datawicket_store::{
    Catalogs, Connections as ConnectionStore, History, OpenStore, SavedQueries, Setting, Settings,
    Store,
};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};
use gpui::{AppContext, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
use semver::Version;
use tempfile::TempDir;
use tokio::runtime::Runtime;

pub use self::{fake_database::FakeDatabase, open_browser::OpenBrowser};
use self::{fake_database::FakeEngine, late_clock::LateClock};
use crate::{
    agents::{Asking, Guide, KnownAgents, Setup},
    approvals::Waiting,
    bridge::Bridge,
    complete::{SuggestedNames, Suggesting},
    connections::Backend,
    console::Workers,
    menu_bar::KEEPS_RUNNING,
    palette::{KnownNames, NameSource},
    saved::KnownQueries,
    services::{ConnectionList, KnownConnections, LastChange, Services},
    sidebar::{EditedConnection, SavedConnections},
};

/// Services around a database that does as it is told, with nothing outside a temporary folder.
pub struct World {
    pub database: Arc<FakeDatabase>,
    pub connections: Vec<Connection>,
    pub store: Store,
    pub secrets: Arc<MemorySecrets>,
    pub tunnels: Arc<Tunnels>,
    /// Holds the database file. Everything that is read from a home folder is read from here.
    pub folder: TempDir,
    /// What the broker goes by.
    pub clock: Arc<LateClock>,
    aws: AwsProfiles,
    list: ConnectionList,
    manager: Connections,
    pub broker: Broker,
    /// How often the app would have quit.
    pub quits: Arc<AtomicUsize>,
    runtime: Runtime,
}

async fn open_store(
    folder: &TempDir,
    (secrets, connections): (&MemorySecrets, &[Connection]),
) -> Store {
    let sealer = KeychainSealer::load(secrets).await.unwrap();
    let store = Store::open(OpenStore {
        path: folder.path().join("datawicket.db"),
        sealer: Arc::new(sealer),
    })
    .await
    .unwrap();
    let saved = ConnectionStore::new(store.clone());
    for connection in connections {
        saved.create(connection.clone()).await.unwrap();
    }
    store
}

impl World {
    pub fn new(environments: &[Environment]) -> Self {
        Self::of(environments.iter().map(|it| connection(*it)).collect())
    }

    pub fn of(connections: Vec<Connection>) -> Self {
        let database = Arc::new(FakeDatabase::default());
        let engines: Vec<Arc<dyn Engine>> = vec![
            Arc::new(FakeEngine::new(Arc::clone(&database))),
            Arc::new(FakeEngine::for_scripts(Arc::clone(&database))),
        ];
        Self::with_engines(connections, (database, engines))
    }

    pub fn with_engine(
        connections: Vec<Connection>,
        (database, engine): (Arc<FakeDatabase>, Arc<dyn Engine>),
    ) -> Self {
        Self::with_engines(connections, (database, vec![engine]))
    }

    pub fn with_engines(
        connections: Vec<Connection>,
        (database, engines): (Arc<FakeDatabase>, Vec<Arc<dyn Engine>>),
    ) -> Self {
        let runtime = Runtime::new().unwrap();
        let folder = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let store = runtime.block_on(open_store(&folder, (&secrets, &connections)));
        let engines = EngineRegistry::new(engines);
        let aws = AwsProfiles::in_files(AwsFiles {
            config: folder.path().join("config"),
            credentials: folder.path().join("credentials"),
        });
        let tunnels = Arc::new(tunnels(folder.path()));
        let setup = ConnectionSetup {
            engines: engines.clone(),
            store: store.clone(),
            secrets: secrets.clone(),
            aws: aws.clone(),
            tunnels: Arc::clone(&tunnels),
            clock: Arc::new(SystemClock),
        };
        let manager = runtime.block_on(async { Connections::new(setup) });
        let clock = Arc::new(LateClock::default());
        let broker = Broker::new(BrokerSetup {
            connections: manager.clone(),
            store: store.clone(),
            clock: clock.clone(),
        });
        Self {
            database,
            connections,
            list: ConnectionList {
                store: store.clone(),
                engines,
            },
            store,
            secrets,
            tunnels,
            folder,
            clock,
            aws,
            manager,
            broker,
            quits: Arc::default(),
            runtime,
        }
    }

    /// The world has to outlive them.
    pub fn services(&self, cx: &mut TestAppContext) -> Services {
        // The answers come from Tokio's threads.
        cx.executor().allow_parking();
        let bridge = self.bridge();
        let loaded = self.runtime.block_on(self.list.load()).unwrap();
        let known = cx.new(|cx| KnownConnections::new(loaded, (self.list.clone(), &bridge), cx));
        let names = NameSource::new(
            self.manager.clone(),
            Catalogs::new(self.store.clone()),
            bridge.clone(),
        );
        let queries = self.block_on(SavedQueries::new(self.store.clone()).load());
        let database = Arc::clone(&self.database);
        let names = cx.new(|cx| KnownNames::new((names, &known), cx));
        let suggesting = Suggesting {
            known: names.clone(),
            connections: self.manager.clone(),
            history: History::new(self.store.clone()),
            bridge: bridge.clone(),
        };
        let agents = self.backend().agents();
        let access = self.block_on(agents.load());
        let saved = self.saved();
        Services {
            agents: cx.new(|cx| KnownAgents::new(access, (agents, &self.store, &bridge), cx)),
            asking: cx.new(|cx| Asking::new((&self.broker, &bridge), cx)),
            guide: cx.new(|cx| Guide::new(self.setup(), (&bridge, &saved), cx)),
            reachable: Ok(()),
            waiting: cx.new(|cx| Waiting::new((&self.broker, &bridge), cx)),
            broker: self.broker.clone(),
            names,
            suggested: cx.new(|_| SuggestedNames::new(suggesting)),
            queries: cx.new(|cx| KnownQueries::new(queries.unwrap(), (&self.store, &bridge), cx)),
            store: self.store.clone(),
            bridge,
            connections: self.manager.clone(),
            workers: Workers::default(),
            known,
            engines: self.list.engines.clone(),
            saved,
            tunnels: Arc::clone(&self.tunnels),
            aws: self.aws.clone(),
            sign_in_to_aws: Arc::new(move |profile| {
                database.signed_in_to.lock().unwrap().push(profile);
                *database.refuses.lock().unwrap() = None;
                Box::pin(async { Ok(()) })
            }),
            ask_github: Arc::new(|| Box::pin(async { Ok(Version::new(0, 0, 1)) })),
            home: self.folder.path().to_owned(),
            last_change: LastChange::default(),
            notices: Arc::default(),
        }
    }

    /// Saves other settings for a connection, as its form does.
    pub fn save(&self, changed: Connection) {
        let saved = self.saved();
        self.block_on(async {
            let edited = EditedConnection {
                before: saved.store.load(changed.id).await.unwrap(),
                now: changed,
                password: None,
            };
            saved.update(edited).await.unwrap();
        });
    }

    /// So that no window opens to say it when the last one closes.
    pub fn has_said_that_it_keeps_running(&self) {
        let settings = Settings::new(self.store.clone());
        let said = Setting {
            key: KEEPS_RUNNING,
            value: true,
        };
        self.block_on(settings.save(said)).unwrap();
    }

    /// Makes every change to this table fail from now on, while all of it can still be read. Its
    /// index then leads to a page that is not one of an index.
    pub fn refuse_changes_to(&self, table: &str) {
        self.change_outside(&format!(
            "create table wrong (it);
             pragma writable_schema = on;
             update sqlite_schema set
                 rootpage = (select rootpage from sqlite_schema where name = 'wrong')
             where tbl_name = '{table}' and type = 'index';
             delete from sqlite_schema where name = 'wrong';
             pragma writable_schema = reset;"
        ));
    }

    /// As another program would, so without a seal and without telling the store.
    pub fn change_outside(&self, sql: &str) {
        let file = self.folder.path().join("datawicket.db");
        let file = rusqlite::Connection::open(file).unwrap();
        file.execute_batch(sql).unwrap();
    }

    pub fn saved(&self) -> SavedConnections {
        SavedConnections::new(
            ConnectionStore::new(self.store.clone()),
            self.secrets.clone(),
        )
    }

    /// What the app has when it starts.
    pub fn backend(&self) -> Backend {
        Backend {
            connections: self.manager.clone(),
            broker: self.broker.clone(),
            engines: self.list.engines.clone(),
            store: self.store.clone(),
            secrets: self.secrets.clone(),
            tunnels: Arc::clone(&self.tunnels),
            aws: self.aws.clone(),
            home: self.folder.path().to_owned(),
        }
    }

    /// Agent programs are looked for in the folder and nowhere else.
    fn setup(&self) -> Setup {
        let home = self.folder.path().to_owned();
        let programs = home.clone();
        let quits = Arc::clone(&self.quits);
        Setup {
            bridge: home.join(BRIDGE_NAME),
            home,
            find: Arc::new(move |name| {
                let program = Some(programs.join(name)).filter(|program| program.is_file());
                program.unwrap_or_else(|| "not-installed".into())
            }),
            quit: Arc::new(move |_| {
                quits.fetch_add(1, Ordering::Relaxed);
            }),
        }
    }

    pub fn bridge(&self) -> Bridge {
        Bridge::new(self.runtime.handle().clone())
    }

    /// The work that has not ended, without the task that looks after each open session.
    pub fn work_on_its_way(&self) -> usize {
        let tasks = self.runtime.metrics().num_alive_tasks();
        tasks.saturating_sub(self.database.open_sessions())
    }

    pub fn block_on<T>(&self, work: impl Future<Output = T>) -> T {
        self.runtime.block_on(work)
    }
}

/// Neither has programs to run nor keys from outside the folder.
fn tunnels(home: &Path) -> Tunnels {
    Tunnels::new(TunnelSettings {
        home: home.to_owned(),
        local_user: "nobody".to_owned(),
        ssh_agent: None,
        aws_tools: AwsTools {
            aws: PathBuf::new(),
            session_manager_plugin: PathBuf::new(),
        },
    })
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

/// Before anything that one key starts in the background can finish.
pub fn press_at_once(cx: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        let keystroke = Keystroke::parse(key).unwrap();
        cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
    }
}

/// Buttons act when the key goes up.
pub fn press_and_release(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    let keystroke = Keystroke::parse(key).unwrap();
    cx.simulate_event(KeyUpEvent { keystroke });
}

/// To a server that runs scripts instead of statements.
pub fn script_connection(environment: Environment) -> Connection {
    Connection {
        engine: EngineId(FakeEngine::SCRIPTS.to_owned()),
        ..connection(environment)
    }
}

pub fn connection(environment: Environment) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "shop".to_owned(),
        engine: EngineId("fake".to_owned()),
        environment,
        read_only: false,
        target: Target {
            hosts: vec![HostPort {
                host: "localhost".to_owned(),
                port: 1,
            }],
            reader: None,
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
