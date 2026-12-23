use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    connection::{
        Connection, ConnectionId, EngineId, Environment, HostPort, Route, SignIn, TabId, Target,
        Tls,
    },
    engine::{
        AwsKeys, Column, ConnectRequest, Credentials, Engine, EngineError, Gate, Limits, Refusal,
        RunEvent, RunHandle, RunRequest, RunSummary, Session,
    },
    operation::Operation,
    value::Value,
};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::server::{PASSWORD, Server, USER};
use crate::{
    PostgresEngine,
    classify::{AssumeHighRisk, Classified, Classifier},
};

/// Splits at every `;` outside `$$`, which is enough for these tests until #11.
struct SplitAtSemicolons;

#[async_trait]
impl Classifier for SplitAtSemicolons {
    async fn classify(&self, source: &str) -> Result<Vec<Classified>, EngineError> {
        let ends = source
            .match_indices(';')
            .map(|(at, _)| at + 1)
            .filter(|end| source[..*end].matches("$$").count().is_multiple_of(2))
            .chain([source.len()]);
        let mut statements = vec![];
        let mut start = 0;
        for end in ends {
            let classified = AssumeHighRisk.classify(&source[start..end]).await?;
            statements.extend(
                classified
                    .into_iter()
                    .filter(|statement| !statement.operation.source.trim().is_empty())
                    .map(|statement| Classified { start, ..statement }),
            );
            start = end;
        }
        Ok(statements)
    }
}

pub struct FixedPassword {
    password: &'static str,
    pub asked: AtomicUsize,
}

impl FixedPassword {
    pub fn new(password: &'static str) -> Arc<Self> {
        Arc::new(Self {
            password,
            asked: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl Credentials for FixedPassword {
    async fn password(&self) -> Result<SecretString, EngineError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok(self.password.into())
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

/// A connection without TLS or a tunnel.
pub fn plain(server: &Server) -> ConnectRequest {
    ConnectRequest {
        connection: Connection {
            id: ConnectionId::generate(),
            folder: None,
            position: 0,
            name: "shop".to_owned(),
            engine: EngineId("postgres".to_owned()),
            environment: Environment::Development,
            target: Target {
                hosts: vec![HostPort {
                    host: server.address().ip().to_string(),
                    port: server.port,
                }],
                discover_hosts: false,
                user: Some(USER.to_owned()),
                database: Some(USER.to_owned()),
                options: vec![],
            },
            sign_in: SignIn::Password,
            route: Route::Direct,
            tls: Tls::Off,
        },
        dial: None,
        credentials: FixedPassword::new(PASSWORD),
        application_name: "DataWicket tests".to_owned(),
    }
}

/// One tab of a session.
#[derive(Clone)]
pub struct Console {
    pub session: Arc<dyn Session>,
    pub tab: TabId,
}

impl Console {
    pub async fn open(server: &Server) -> Self {
        Self::connect(plain(server)).await.unwrap()
    }

    pub async fn connect(request: ConnectRequest) -> Result<Self, EngineError> {
        let engine = PostgresEngine::with_classifier(Arc::new(SplitAtSemicolons));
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

    /// Runs statements that must succeed.
    pub async fn setup(&self, source: &str) {
        self.run(source).await.result.unwrap();
    }

    /// The one value a query returns.
    pub async fn value(&self, source: &str) -> Value {
        let outcome = self.run(source).await;
        outcome.result.unwrap();
        outcome.rows.into_iter().flatten().next().unwrap()
    }
}

pub struct Outcome {
    pub started: usize,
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
                RunEvent::Started { .. } => outcome.started += 1,
                RunEvent::Columns(columns) => outcome.columns = columns,
                RunEvent::Rows(rows) => outcome.rows.extend(rows),
                RunEvent::Notice(notice) => outcome.notices.push(notice),
                RunEvent::OperationDone { affected, .. } => outcome.affected.push(affected),
                RunEvent::Finished(result) => {
                    assert!(handle.events.recv().await.is_none());
                    return Self { result, ..outcome };
                }
                RunEvent::Documents(_) | RunEvent::Print(_) => panic!("Postgres has neither"),
            }
        }
    }

    /// The SQLSTATE of the error that ended the run.
    pub fn code(&self) -> &str {
        match &self.result {
            Err(EngineError::Query {
                code: Some(code), ..
            }) => code,
            other => panic!("expected a server error, got {other:?}"),
        }
    }
}
