use std::{
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU64,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{
        Connection, ConnectionId, EngineId, Environment, HostPort, Route, ServerConnectionId,
        SignIn, TabId, Target, Tls,
    },
    engine::{
        AwsKeys, Column, ConnectRequest, Credentials, Engine, EngineError, Gate, Limits,
        PrepareRequest, Prepared, Refusal, RunEvent, RunHandle, RunRequest, RunSummary, Session,
    },
    operation::Operation,
    value::Value,
};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::server::{PASSWORD, Server, USER};
use crate::SqlServerEngine;

pub struct FixedPassword(pub &'static str);

#[async_trait]
impl Credentials for FixedPassword {
    async fn password(&self) -> Result<SecretString, EngineError> {
        Ok(self.0.into())
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(EngineError::Unsupported("AWS keys".to_owned()))
    }
}

pub struct AllowEverything;

#[async_trait]
impl Gate for AllowEverything {
    async fn admit(&self, _operation: &Operation) -> Result<(), Refusal> {
        Ok(())
    }
}

/// Refuses everything after the first few.
pub struct Admits {
    first: usize,
    asked: Mutex<Vec<Operation>>,
}

impl Admits {
    pub fn first(first: usize) -> Arc<Self> {
        Arc::new(Self {
            first,
            asked: Mutex::default(),
        })
    }

    pub fn asked(&self) -> Vec<Operation> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Gate for Admits {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        let mut asked = self.asked.lock().unwrap();
        asked.push(operation.clone());
        match asked.len() <= self.first {
            true => Ok(()),
            false => Err(Refusal::Denied),
        }
    }
}

/// Without TLS.
pub fn plain(server: &Server) -> ConnectRequest {
    connect_request(server.port(), (USER, &server.database))
}

pub fn as_admin(port: impl Into<u16>, database: &str) -> ConnectRequest {
    connect_request(port.into(), ("sa", database))
}

fn connect_request(port: u16, (user, database): (&str, &str)) -> ConnectRequest {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    ConnectRequest {
        connection: Connection {
            id: ConnectionId::generate(),
            folder: None,
            position: 0,
            name: "shop".to_owned(),
            engine: EngineId("sqlserver".to_owned()),
            environment: Environment::Development,
            read_only: false,
            target: Target {
                hosts: vec![HostPort {
                    host: address.ip().to_string(),
                    port,
                }],
                reader: None,
                discover_hosts: false,
                user: Some(user.to_owned()),
                database: Some(database.to_owned()),
                options: vec![],
            },
            sign_in: SignIn::Password,
            route: Route::Direct,
            tls: Tls::Off,
        },
        dial: None,
        credentials: Arc::new(FixedPassword(PASSWORD)),
        application_name: "DataWicket tests".to_owned(),
    }
}

#[derive(Clone)]
pub struct Console {
    pub session: Arc<dyn Session>,
    pub tab: TabId,
}

impl Console {
    pub async fn open(server: &Server) -> Self {
        Self::connect(plain(server)).await.unwrap()
    }

    pub async fn admin(server: &Server) -> Self {
        let request = as_admin(server, &server.database);
        Self::connect(request).await.unwrap()
    }

    pub async fn connect(request: ConnectRequest) -> Result<Self, EngineError> {
        let engine = SqlServerEngine::default();
        Ok(Self {
            session: engine.connect(request).await?,
            tab: TabId::generate(),
        })
    }

    pub fn other_tab(&self) -> Self {
        Self {
            session: Arc::clone(&self.session),
            tab: TabId::generate(),
        }
    }

    pub fn request(&self, source: &str) -> RunRequest {
        RunRequest {
            tab: self.tab,
            source: source.to_owned(),
            database: None,
            schema: None,
            on: None,
            limits: Limits {
                rows: NonZeroU64::new(1_000).unwrap(),
                bytes: None,
                time: Duration::from_secs(30),
            },
            read_only: false,
            gate: Arc::new(AllowEverything),
            cancel: CancellationToken::new(),
        }
    }

    pub async fn run(&self, source: &str) -> Outcome {
        self.run_request(self.request(source)).await
    }

    pub async fn run_request(&self, request: RunRequest) -> Outcome {
        Outcome::of(self.session.run(request).await.unwrap()).await
    }

    pub async fn prepare(&self, source: &str) -> Prepared {
        let place = None;
        let request = PrepareRequest { source, place };
        self.session.prepare(request).await.unwrap()
    }

    pub async fn setup(&self, source: &str) {
        self.run(source).await.result.unwrap();
    }

    pub async fn rows(&self, source: &str) -> Vec<Vec<Value>> {
        let outcome = self.run(source).await;
        outcome.result.unwrap();
        outcome.rows
    }

    pub async fn value(&self, source: &str) -> Value {
        let rows = self.rows(source).await;
        rows.into_iter().flatten().next().unwrap()
    }
}

pub struct Outcome {
    pub started: usize,
    pub on: Option<ServerConnectionId>,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
    pub notices: Vec<String>,
    pub affected: Vec<Option<u64>>,
    pub result: Result<RunSummary, EngineError>,
}

impl Outcome {
    pub async fn of(mut handle: RunHandle) -> Self {
        let mut outcome = Self {
            started: 0,
            on: None,
            columns: vec![],
            rows: vec![],
            notices: vec![],
            affected: vec![],
            result: Err(EngineError::Lost),
        };
        loop {
            match handle
                .events
                .recv()
                .await
                .expect("a run ends with Finished")
            {
                RunEvent::Started { on, .. } => {
                    outcome.started += 1;
                    outcome.on = on;
                }
                RunEvent::Columns(columns) => outcome.columns = columns,
                RunEvent::Rows(rows) => outcome.rows.extend(rows),
                RunEvent::Notice(notice) => outcome.notices.push(notice),
                RunEvent::OperationDone { affected, .. } => outcome.affected.push(affected),
                RunEvent::Finished(result) => {
                    assert!(handle.events.recv().await.is_none());
                    return Self { result, ..outcome };
                }
                RunEvent::Result { .. } | RunEvent::MoreItems(_) | RunEvent::Print(_) => {
                    panic!("SQL Server has none of them")
                }
            }
        }
    }

    /// The number of the error that ended the run.
    pub fn code(&self) -> &str {
        match &self.result {
            Err(EngineError::Query {
                code: Some(code), ..
            }) => code,
            other => panic!("expected a server error, got {other:?}"),
        }
    }
}

pub fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

pub fn object((server, kind): (&Server, ObjectKind), path: [&str; 2]) -> ObjectRef {
    let path = [&server.database, path[0], path[1]];
    ObjectRef {
        kind,
        path: path.map(str::to_owned).to_vec(),
    }
}

pub fn table(server: &Server, name: &str) -> ObjectRef {
    object((server, ObjectKind::Table), ["dbo", name])
}
