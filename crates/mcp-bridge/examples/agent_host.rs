//! Lets real agents work with databases of yours before the app has screens for them. It lets
//! in every agent and approves every change after a while, so give it databases with nothing in
//! them that matters.
//!
//! Usage: `cargo run -p datawicket-mcp --example agent_host -- <data folder> <Postgres port>
//! <MongoDB port> <seconds until it approves>`. Both servers are on this Mac and need no
//! password, and `shop` is a user of Postgres and its database. Link the programs to where the
//! app would have them (`ln -s ../datawicket-mcp ../datawicket-script target/debug/examples/`),
//! and set `DATAWICKET_DEV_LINK_FOLDER` to a private folder, both here and for the agent.
//!
//! Agents see `shop` and `activity`, and not that there is also `payroll`.

use std::{
    env,
    io::{self, Write},
    num::ParseIntError,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    connection::{Connection, ConnectionId, Environment, HostPort, Route, SignIn, Target, Tls},
    engine::Engine,
};
use datawicket_link::{LinkError, LinkServer};
use datawicket_mongo::MongoEngine;
use datawicket_postgres::PostgresEngine;
use datawicket_runtime::{
    Answer, Broker, BrokerSetup, ConnectionSetup, Connections, ConsentAnswer, ConsentVerdict,
    DecideError, EngineRegistry, McpServer, SystemClock, Verdict, serve_agents,
};
use datawicket_secrets::{KeychainSealer, MemorySecrets, SecretsError};
use datawicket_store::{Connections as SavedConnections, OpenStore, Store, StoreError};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};
use tokio::{
    sync::watch::error::RecvError,
    time::{Instant, sleep},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
enum HostError {
    #[error("give a data folder, two ports and a number of seconds")]
    Usage,
    #[error(transparent)]
    Number(#[from] ParseIntError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Link(#[from] LinkError),
    #[error(transparent)]
    Decide(#[from] DecideError),
    #[error(transparent)]
    BrokerGone(#[from] RecvError),
    #[error(transparent)]
    Print(#[from] io::Error),
}

struct Arguments {
    folder: PathBuf,
    postgres: u16,
    mongo: u16,
    approves_after: Duration,
}

struct Host {
    server: McpServer,
    shown: Vec<Connection>,
}

#[tokio::main]
async fn main() -> Result<(), HostError> {
    let arguments = arguments()?;
    let Host { server, shown } = Host::new(&arguments).await?;
    let broker = server.broker.clone();
    tokio::select! {
        () = serve_agents((LinkServer::bind()?, server, CancellationToken::new())) => Ok(()),
        ended = lets_in((&broker, shown)) => ended,
        ended = approves((&broker, arguments.approves_after)) => ended,
    }
}

impl Host {
    async fn new(arguments: &Arguments) -> Result<Self, HostError> {
        let postgres: Arc<dyn Engine> = Arc::new(PostgresEngine::default());
        let mongo: Arc<dyn Engine> = Arc::new(MongoEngine::default());
        let shop = connection(("shop", &*postgres, arguments.postgres));
        let activity = connection(("activity", &*mongo, arguments.mongo));
        let payroll = connection(("payroll", &*postgres, arguments.postgres));
        let shown = vec![shop.clone(), activity.clone()];
        let secrets = Arc::new(MemorySecrets::default());
        let store = Store::open(OpenStore {
            path: arguments.folder.join("datawicket.db"),
            sealer: Arc::new(KeychainSealer::load(secrets.as_ref()).await?),
        })
        .await?;
        let saved = SavedConnections::new(store.clone());
        for connection in [shop, activity, payroll] {
            saved.create(connection).await?;
        }
        let engines = EngineRegistry::new(vec![postgres, mongo]);
        let connections = Connections::new(ConnectionSetup {
            engines: engines.clone(),
            store: store.clone(),
            secrets,
            aws: AwsProfiles::in_files(AwsFiles {
                config: arguments.folder.join("aws-config"),
                credentials: arguments.folder.join("aws-credentials"),
            }),
            tunnels: Arc::new(tunnels(&arguments.folder)),
            clock: Arc::new(SystemClock),
        });
        let broker = Broker::new(BrokerSetup {
            connections,
            store,
            clock: Arc::new(SystemClock),
        });
        let server = McpServer { broker, engines };
        Ok(Self { server, shown })
    }
}

fn arguments() -> Result<Arguments, HostError> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [folder, postgres, mongo, seconds] = &*arguments else {
        return Err(HostError::Usage);
    };
    Ok(Arguments {
        folder: folder.into(),
        postgres: postgres.parse()?,
        mongo: mongo.parse()?,
        approves_after: Duration::from_secs(seconds.parse()?),
    })
}

async fn lets_in((broker, connections): (&Broker, Vec<Connection>)) -> Result<(), HostError> {
    let mut waiting = broker.consent();
    loop {
        let consent = waiting.wait_for(Option::is_some).await?.clone();
        if let Some(consent) = consent {
            writeln!(io::stdout(), "lets in {}", consent.caller.name)?;
            let answer = ConsentAnswer {
                consent: consent.id,
                verdict: ConsentVerdict::Connect {
                    connections: connections.clone(),
                },
            };
            broker.decide_consent(answer).await?;
        }
    }
}

async fn approves((broker, after): (&Broker, Duration)) -> Result<(), HostError> {
    let mut waiting = broker.approvals();
    loop {
        let first = waiting
            .wait_for(|all| !all.is_empty())
            .await?
            .first()
            .cloned();
        if let Some(question) = first {
            let asked = Instant::now();
            let source = &question.request.source;
            writeln!(io::stdout(), "asked to approve this: {source}")?;
            sleep(after).await;
            let answer = Answer {
                question: question.id,
                verdict: Verdict::RunOnce,
            };
            match broker.decide(answer).await {
                Ok(()) => {
                    let took = asked.elapsed().as_secs();
                    writeln!(
                        io::stdout(),
                        "approved it {took} seconds after it was asked"
                    )?;
                }
                Err(error) => writeln!(io::stdout(), "not approved: {error}")?,
            }
        }
    }
}

fn tunnels(folder: &Path) -> Tunnels {
    Tunnels::new(TunnelSettings {
        home: folder.to_owned(),
        local_user: String::new(),
        ssh_agent: None,
        aws_tools: AwsTools {
            aws: PathBuf::new(),
            session_manager_plugin: PathBuf::new(),
        },
    })
}

/// On Staging, agents may read, and ask before they change anything.
fn connection((name, engine, port): (&str, &dyn Engine, u16)) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: name.to_owned(),
        engine: engine.descriptor().id.clone(),
        environment: Environment::Staging,
        read_only: false,
        target: Target {
            hosts: vec![HostPort {
                host: "127.0.0.1".to_owned(),
                port,
            }],
            reader: None,
            discover_hosts: false,
            user: Some("shop".to_owned()),
            database: None,
            options: vec![],
        },
        sign_in: SignIn::None,
        route: Route::Direct,
        tls: Tls::Off,
    }
}
