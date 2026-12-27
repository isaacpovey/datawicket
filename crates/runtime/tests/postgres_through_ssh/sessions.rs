use std::{path::PathBuf, sync::Arc, time::Duration};

use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    connection::{Connection, ConnectionId, Environment, SignIn, TabId, Target, Tls},
    engine::{Engine, EngineError, Limits, RunEvent, RunRequest, Session},
};
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{
    ConnectionError, ConnectionSetup, ConnectionState, ConnectionTest, Connections, ConsoleGate,
    EngineRegistry, Owner, PassedStep, SessionKey, Step, SystemClock,
};
use datawicket_secrets::{KeychainSealer, MemorySecrets, SavedPassword, Secrets};
use datawicket_store::{Connections as SavedConnections, OpenStore, Store};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};
use tokio::{sync::mpsc, time::timeout};
use tokio_util::sync::CancellationToken;

use super::server::{PASSWORD, Server, USER};

const SOON: Duration = Duration::from_secs(10);

struct App {
    connections: Connections,
    saved: SavedConnections,
    secrets: Arc<MemorySecrets>,
}

impl App {
    /// Uses nothing outside the server's temporary home folder.
    async fn start(server: &Server) -> Self {
        let home = server.home.path();
        let secrets = Arc::new(MemorySecrets::default());
        let store = Store::open(OpenStore {
            path: home.join("datawicket.db"),
            sealer: Arc::new(KeychainSealer::load(secrets.as_ref()).await.unwrap()),
        })
        .await
        .unwrap();
        let tunnels = Tunnels::new(TunnelSettings {
            home: home.to_owned(),
            local_user: "nobody".to_owned(),
            ssh_agent: None,
            aws_tools: AwsTools {
                aws: PathBuf::new(),
                session_manager_plugin: PathBuf::new(),
            },
        });
        let connections = Connections::new(ConnectionSetup {
            engines: EngineRegistry::new(vec![Arc::new(PostgresEngine::default())]),
            store: store.clone(),
            secrets: secrets.clone(),
            aws: AwsProfiles::in_files(AwsFiles {
                config: home.join("aws-config"),
                credentials: home.join("aws-credentials"),
            }),
            tunnels: Arc::new(tunnels),
            clock: Arc::new(SystemClock),
        });
        Self {
            connections,
            saved: SavedConnections::new(store),
            secrets,
        }
    }
}

fn shop(server: &Server) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "shop".to_owned(),
        engine: PostgresEngine::default().descriptor().id.clone(),
        environment: Environment::Development,
        read_only: false,
        target: Target {
            hosts: vec![server.database()],
            reader: None,
            discover_hosts: false,
            user: Some(USER.to_owned()),
            database: None,
            options: vec![],
        },
        sign_in: SignIn::Password,
        route: server.route(),
        tls: Tls::Off,
    }
}

async fn query(session: &dyn Session) -> Result<(), EngineError> {
    let request = RunRequest {
        tab: TabId::generate(),
        source: "select 1".to_owned(),
        database: None,
        schema: None,
        on: None,
        limits: Limits {
            rows: 500.try_into().unwrap(),
            bytes: None,
            time: SOON,
        },
        read_only: false,
        gate: Arc::new(ConsoleGate::Writable),
        cancel: CancellationToken::new(),
    };
    let mut events = timeout(SOON, session.run(request)).await.unwrap()?.events;
    loop {
        if let RunEvent::Finished(outcome) = timeout(SOON, events.recv()).await.unwrap().unwrap() {
            return outcome.map(|_| ());
        }
    }
}

async fn the_next_query_works_after_ssh_dies(version: &str) {
    let server = Server::start(version).await;
    let app = App::start(&server).await;
    let connection = shop(&server);
    let key = SessionKey {
        connection: connection.id,
        owner: Owner::Person,
    };
    let password = SavedPassword {
        connection: connection.id,
        password: PASSWORD.into(),
    };
    app.secrets.set(password).await.unwrap();
    app.saved.create(connection).await.unwrap();
    let first = timeout(SOON, app.connections.open(key))
        .await
        .unwrap()
        .unwrap();
    query(first.as_ref()).await.unwrap();

    server.cut_off_ssh_clients().await;
    let mut state = app.connections.state(key);
    let lost = state.wait_for(|state| {
        matches!(
            state,
            ConnectionState::Failed(ConnectionError::Engine(EngineError::Lost))
        )
    });
    drop(timeout(SOON, lost).await.unwrap().unwrap());
    assert_eq!(query(first.as_ref()).await, Err(EngineError::Lost));

    let second = timeout(SOON, app.connections.open(key))
        .await
        .unwrap()
        .unwrap();
    query(second.as_ref()).await.unwrap();
    timeout(SOON, app.connections.shut_down()).await.unwrap();
}

async fn a_wrong_password_fails_after_the_tunnel(version: &str) {
    let server = Server::start(version).await;
    let app = App::start(&server).await;
    for (password, passes) in [("wrong", false), (PASSWORD, true)] {
        let (passed, mut steps) = mpsc::channel(4);
        let test = app.connections.test(ConnectionTest {
            connection: shop(&server),
            password: Some(password.into()),
            passed,
        });
        let outcome = timeout(SOON, test).await.unwrap();
        assert_eq!(
            timeout(SOON, steps.recv()).await.unwrap(),
            Some(PassedStep::Tunnel)
        );
        match timeout(SOON, steps.recv()).await.unwrap() {
            Some(PassedStep::SignIn(server)) => {
                assert!(passes);
                assert_eq!(server.signed_in_as.as_deref(), Some(USER));
            }
            Some(step) => panic!("{step:?} was not asked for"),
            None => {
                assert!(!passes);
                let error = outcome.unwrap_err();
                assert_eq!(error.step(), Some(Step::SignIn));
                assert!(matches!(
                    error,
                    ConnectionError::Engine(EngineError::SignInRefused)
                ));
            }
        }
        timeout(SOON, server.has_no_ssh_clients()).await.unwrap();
    }
}

#[tokio::test]
async fn the_next_query_works_after_ssh_dies_on_postgres_14() {
    the_next_query_works_after_ssh_dies("14").await;
}

#[tokio::test]
async fn the_next_query_works_after_ssh_dies_on_postgres_18() {
    the_next_query_works_after_ssh_dies("18").await;
}

#[tokio::test]
async fn a_wrong_password_fails_after_the_tunnel_on_postgres_14() {
    a_wrong_password_fails_after_the_tunnel("14").await;
}

#[tokio::test]
async fn a_wrong_password_fails_after_the_tunnel_on_postgres_18() {
    a_wrong_password_fails_after_the_tunnel("18").await;
}
