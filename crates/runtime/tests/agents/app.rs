use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use datawicket_aws::{AwsFiles, AwsProfiles};
use datawicket_core::{
    agent::{AgentIdentity, Caller},
    connection::{
        AgentId, Connection, ConnectionId, Environment, HostPort, Reader, ReaderSource, Route,
        SignIn, Target, Tls,
    },
    engine::{Engine, Limits, Session},
};
use datawicket_runtime::{
    AgentClient, AgentFailure, AgentRequest, AgentResult, Answer, Broker, BrokerSetup, Change,
    ChangeEnding, ConnectionSetup, Connections, EngineRegistry, McpServer, OperationPreview,
    Outcome, Owner, PendingApproval, SessionKey, SystemClock, Verdict,
};
use datawicket_secrets::{KeychainSealer, MemorySecrets, SavedPassword, Secrets};
use datawicket_store::{Agent, Agents, Connections as SavedConnections, OpenStore, Store};
use datawicket_tunnel::{AwsTools, TunnelSettings, Tunnels};
use serde_json::{Value, json};
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, ContainerRequest, GenericImage, ImageExt, core::ExecCommand,
    runners::AsyncRunner,
};
use time::OffsetDateTime;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split},
    time::{Instant, sleep, timeout},
};

pub const USER: &str = "shop";
pub const PASSWORD: &str = "correct horse battery";
pub const SOON: Duration = Duration::from_secs(30);

const CPU_NANOS: i64 = 1_000_000_000;

pub struct Server {
    container: ContainerAsync<GenericImage>,
    port: u16,
}

impl Server {
    fn address(&self) -> HostPort {
        HostPort {
            host: "127.0.0.1".to_owned(),
            port: self.port,
        }
    }

    pub async fn start((image, port, memory): (ContainerRequest<GenericImage>, u16, i64)) -> Self {
        let container = image
            .with_host_config_modifier(move |host| {
                host.memory = Some(memory);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(port).await.unwrap();
        Self { container, port }
    }

    /// Whether the command succeeds. Its output does not arrive on every Docker.
    pub async fn run(&self, command: &[&str]) -> bool {
        let command = ExecCommand::new(command.iter().copied());
        let result = self.container.exec(command).await.unwrap();
        loop {
            match result.exit_code().await.unwrap() {
                Some(code) => return code == 0,
                None => sleep(Duration::from_millis(50)).await,
            }
        }
    }

    pub async fn until_it_runs(&self, command: &[&str]) {
        let ready = async {
            while !self.run(command).await {
                sleep(Duration::from_millis(200)).await;
            }
        };
        timeout(Duration::from_secs(120), ready).await.unwrap();
    }
}

/// The broker with one agent that may see one connection.
pub struct App {
    mcp: McpServer,
    client: AgentClient,
    caller: Caller,
    connections: Connections,
    saved: SavedConnections,
    agents: Agents,
    agent: AgentId,
    connection: ConnectionId,
    _folder: TempDir,
}

async fn open_store(home: &Path) -> (Store, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::default());
    let store = Store::open(OpenStore {
        path: home.join("datawicket.db"),
        sealer: Arc::new(KeychainSealer::load(secrets.as_ref()).await.unwrap()),
    })
    .await
    .unwrap();
    (store, secrets)
}

impl App {
    pub async fn new(
        (engine, server, environment): (Arc<dyn Engine>, &Server, Environment),
    ) -> Self {
        Self::with_reader((engine, server, environment), None).await
    }

    pub async fn with_reader(
        (engine, server, environment): (Arc<dyn Engine>, &Server, Environment),
        reader: Option<&Server>,
    ) -> Self {
        let folder = TempDir::new().unwrap();
        let home = folder.path();
        let (store, secrets) = open_store(home).await;
        let connection = connection((&*engine, server, environment), reader);
        let id = connection.id;
        let password = SavedPassword {
            connection: id,
            password: PASSWORD.into(),
        };
        secrets.set(password).await.unwrap();
        let saved = SavedConnections::new(store.clone());
        saved.create(connection).await.unwrap();
        let agents = Agents::new(store.clone());
        let agent = agent(id);
        agents.save(agent.clone()).await.unwrap();
        let engines = EngineRegistry::new(vec![engine]);
        let connections = Connections::new(ConnectionSetup {
            engines: engines.clone(),
            store: store.clone(),
            secrets,
            aws: AwsProfiles::in_files(AwsFiles {
                config: home.join("aws-config"),
                credentials: home.join("aws-credentials"),
            }),
            tunnels: Arc::new(tunnels(home)),
            clock: Arc::new(SystemClock),
        });
        let broker = Broker::new(BrokerSetup {
            connections: connections.clone(),
            store,
            clock: Arc::new(SystemClock),
        });
        Self {
            client: broker.client(caller(&agent)),
            mcp: McpServer { broker, engines },
            caller: caller(&agent),
            connections,
            saved,
            agents,
            agent: agent.id,
            connection: id,
            _folder: folder,
        }
    }

    pub async fn submit(&self, source: &str) -> Outcome<AgentFailure> {
        let request = AgentRequest {
            connection: self.connection,
            source: source.to_owned(),
            reason: "to answer a question about orders".to_owned(),
            limits: limits(),
            answer_by: Instant::now() + SOON,
        };
        let submitted = self.client.submit(request);
        timeout(SOON, submitted).await.unwrap().unwrap()
    }

    pub async fn done(&self, source: &str) -> Arc<AgentResult> {
        done(self.submit(source).await)
    }

    /// Sends it, and approves what the person is asked about it once everything was counted.
    pub async fn approved(&self, source: &str) -> (Arc<PendingApproval>, Arc<AgentResult>) {
        let approve = async {
            let mut approvals = self.mcp.broker.approvals();
            let asked = approvals.wait_for(|waiting| waiting.first().is_some_and(is_counted));
            let question = Arc::clone(&timeout(SOON, asked).await.unwrap().unwrap()[0]);
            let answer = Answer {
                question: question.id,
                verdict: Verdict::RunOnce,
            };
            self.mcp.broker.decide(answer).await.unwrap();
            question
        };
        let (question, outcome) = tokio::join!(approve, self.submit(source));
        (question, done(outcome))
    }

    /// What an agent reads that connects only for this call.
    pub async fn calls(&self, (tool, arguments): (&str, Value)) -> Value {
        let (ours, theirs) = duplex(1024 * 1024);
        let (server, caller) = (self.mcp.clone(), self.caller.clone());
        tokio::spawn(async move { server.serve((caller, theirs)).await });
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "agent", "version": "1" },
        });
        let call = json!({ "name": tool, "arguments": arguments });
        let (read, mut write) = split(ours);
        let mut answers = BufReader::new(read).lines();
        for message in [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": hello }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": call }),
        ] {
            let line = format!("{message}\n");
            write.write_all(line.as_bytes()).await.unwrap();
        }
        answers.next_line().await.unwrap();
        let answer = timeout(SOON, answers.next_line()).await.unwrap();
        let answer: Value = serde_json::from_str(&answer.unwrap().unwrap()).unwrap();
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text.lines().last().unwrap()).unwrap()
    }

    pub async fn remove_agent(&self) {
        self.agents.delete(self.agent).await.unwrap();
    }

    pub async fn lock_writes(&self) {
        let mut connection = self.saved.load(self.connection).await.unwrap();
        connection.read_only = true;
        self.saved.update(connection).await.unwrap();
    }

    /// The person's own session on the same connection.
    pub async fn person(&self) -> Arc<dyn Session> {
        let key = SessionKey {
            connection: self.connection,
            owner: Owner::Person,
        };
        self.connections.open(key).await.unwrap()
    }

    pub async fn writer(&self) -> Arc<dyn Session> {
        let key = SessionKey {
            connection: self.connection,
            owner: Owner::Person,
        };
        self.connections.open_writer(key).await.unwrap()
    }

    pub async fn shut_down(&self) {
        let ended = self.connections.shut_down();
        timeout(SOON, ended).await.unwrap();
    }
}

fn is_counted(question: &Arc<PendingApproval>) -> bool {
    let mut operations = question.operations.iter();
    operations.all(|asked| asked.preview != OperationPreview::Awaited)
}

pub fn limits() -> Limits {
    Limits {
        rows: 100.try_into().unwrap(),
        bytes: None,
        time: SOON,
    }
}

pub fn endings(changes: &[Change]) -> Vec<ChangeEnding> {
    changes.iter().map(|change| change.ending).collect()
}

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

fn done(outcome: Outcome<AgentFailure>) -> Arc<AgentResult> {
    let Outcome::Done(result) = outcome else {
        panic!("not done: {outcome:?}")
    };
    result
}

fn agent(connection: ConnectionId) -> Agent {
    Agent {
        id: AgentId::generate(),
        name: "agent".to_owned(),
        identity: AgentIdentity::Verified {
            team: "EXAMPLE123".to_owned(),
            identifier: "com.example.agent".to_owned(),
        },
        signer: None,
        created_at: OffsetDateTime::now_utc(),
        last_used_at: OffsetDateTime::now_utc(),
        blocked: false,
        connections: BTreeSet::from([connection]),
    }
}

fn caller(agent: &Agent) -> Caller {
    Caller {
        identity: agent.identity.clone(),
        name: agent.name.clone(),
        signer: None,
        path: PathBuf::from("/usr/local/bin/agent"),
        started_by: None,
    }
}

fn connection(
    (engine, server, environment): (&dyn Engine, &Server, Environment),
    reader: Option<&Server>,
) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        folder: None,
        position: 0,
        name: "shop".to_owned(),
        engine: engine.descriptor().id.clone(),
        environment,
        read_only: false,
        target: Target {
            hosts: vec![server.address()],
            reader: reader.map(|reader| Reader {
                source: ReaderSource::Address(reader.address()),
                fallback: false,
            }),
            discover_hosts: false,
            user: Some(USER.to_owned()),
            database: None,
            options: vec![],
        },
        sign_in: SignIn::Password,
        route: Route::Direct,
        tls: Tls::Off,
    }
}
