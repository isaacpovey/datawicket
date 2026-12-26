//! Scripts against a real server.

mod playground;
mod reading;
mod stopping;
mod views;
mod writing;

use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    connection::{HostPort, TabId},
    engine::{
        EngineError, Gate, Limits, Refusal, Returned, RunEvent, RunHandle, RunRequest, RunSummary,
        Session,
    },
    operation::{Operation, Risk},
    value::Value,
};
use mongodb::{
    Client,
    bson::{Document, doc},
};
use tokio_util::sync::CancellationToken;

use super::{
    relay::{Trouble, relay},
    server::{Access, Server, only, ready},
};

/// Lets through what is not riskier than this, and remembers all it is asked.
pub struct UpTo {
    most: Risk,
    asked: Mutex<Vec<Operation>>,
}

impl UpTo {
    pub fn new(most: Risk) -> Arc<Self> {
        Arc::new(Self {
            most,
            asked: Mutex::default(),
        })
    }

    pub fn asked(&self) -> Vec<Operation> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Gate for UpTo {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        self.asked.lock().unwrap().push(operation.clone());
        match operation.risk <= self.most {
            true => Ok(()),
            false => Err(Refusal::NeedsApproval(Box::new(operation.clone()))),
        }
    }
}

pub struct Done {
    pub affected: Option<u64>,
    pub returned: Returned,
}

/// Everything a run said.
pub struct Ran {
    pub started: Vec<Operation>,
    pub done: BTreeMap<usize, Done>,
    pub printed: Vec<String>,
    pub results: Vec<(String, Value)>,
    pub outcome: Result<RunSummary, EngineError>,
}

impl Ran {
    pub async fn read(handle: RunHandle) -> Self {
        let mut events = handle.events;
        let mut ran = Self {
            started: vec![],
            done: BTreeMap::new(),
            printed: vec![],
            results: vec![],
            outcome: Err(EngineError::Lost),
        };
        while let Some(event) = events.recv().await {
            match event {
                RunEvent::Started { index, operation } => {
                    assert_eq!(index, ran.started.len());
                    ran.started.push(operation);
                }
                RunEvent::OperationDone {
                    index,
                    affected,
                    returned,
                    ..
                } => {
                    let returned = returned.unwrap();
                    let done = Done { affected, returned };
                    assert!(ran.done.insert(index, done).is_none());
                }
                RunEvent::Print(text) => ran.printed.push(text),
                RunEvent::Result { label, value } => ran.results.push((label, value)),
                RunEvent::Finished(outcome) => {
                    ran.outcome = outcome;
                    assert!(events.recv().await.is_none());
                    return ran;
                }
                RunEvent::MoreItems(more) => ran.last_items().extend(more),
                RunEvent::Columns(_)
                | RunEvent::Rows(_)
                | RunEvent::Notice(_)
                | RunEvent::OperationUndone { .. } => {
                    panic!("not for a script")
                }
            }
        }
        panic!("no last event")
    }

    fn last_items(&mut self) -> &mut Vec<Value> {
        let Some((_, Value::Array(items))) = self.results.last_mut() else {
            panic!("there is no list");
        };
        items
    }

    /// The value of the last expression.
    pub fn value(&self) -> &Value {
        assert!(self.outcome.is_ok(), "{:?}", self.outcome);
        &self.results.last().unwrap().1
    }
}

pub struct Playground {
    pub server: Server,
    pub session: Arc<dyn Session>,
    pub driver: Client,
}

impl Playground {
    pub async fn start(version: &str) -> Self {
        Self::on(Server::start(version, Access::Open).await).await
    }

    pub async fn on(server: Server) -> Self {
        let address = server.address().await;
        Self::at((server, address)).await
    }

    /// Gets to the server through another address.
    pub async fn behind(self, trouble: Trouble) -> Self {
        let relay = relay((self.server.address().await, trouble)).await;
        Self::at((self.server, relay)).await
    }

    async fn at((server, address): (Server, HostPort)) -> Self {
        let mut connection = only(address);
        connection.target.database = Some("activity".to_owned());
        Self {
            session: ready(connection, None).await,
            driver: server.driver().await,
            server,
        }
    }

    pub async fn run(&self, source: &str) -> Ran {
        self.run_with(request(source)).await
    }

    pub async fn run_with(&self, request: RunRequest) -> Ran {
        Ran::read(self.session.run(request).await.unwrap()).await
    }

    /// What the last expression of a script comes to.
    pub async fn value(&self, source: &str) -> Value {
        self.run(source).await.value().clone()
    }

    pub async fn count(&self, collection: &str) -> u64 {
        let collection = self
            .driver
            .database("activity")
            .collection::<Document>(collection);
        collection.count_documents(doc! {}).await.unwrap()
    }

    /// Changes whenever a document, a collection or an index of the user does.
    pub async fn fingerprint(&self) -> Vec<Document> {
        let mut prints = vec![];
        for name in self.driver.list_database_names().await.unwrap() {
            if matches!(name.as_str(), "admin" | "config" | "local") {
                continue;
            }
            let database = self.driver.database(&name);
            let hash = database.run_command(doc! { "dbHash": 1 }).await.unwrap();
            let mut listed = database.list_collections().await.unwrap();
            while listed.advance().await.unwrap() {
                prints.push(listed.current().try_into().unwrap());
                let name = listed.current().get_str("name").unwrap();
                let indexes = doc! { "listIndexes": name };
                // A view has none
                let indexes = database.run_command(indexes).await;
                prints.extend(indexes.map(|reply| reply.get_document("cursor").unwrap().clone()));
            }
            prints.push(hash.get_document("collections").unwrap().clone());
        }
        prints.sort_by_key(ToString::to_string);
        prints
    }

    /// What the server is doing for scripts.
    pub async fn work(&self) -> Vec<Document> {
        let pipeline = [
            doc! { "$currentOp": { "allUsers": true, "idleCursors": true } },
            doc! { "$match": { "$or": [
                { "command.comment": { "$regex": "^datawicket " } },
                { "cursor.originatingCommand.comment": { "$regex": "^datawicket " } },
            ] } },
        ];
        let admin = self.driver.database("admin");
        let mut found = admin.aggregate(pipeline).await.unwrap();
        let mut work = vec![];
        while found.advance().await.unwrap() {
            work.push(found.deserialize_current().unwrap());
        }
        work
    }

    pub async fn busy(&self) -> usize {
        self.work().await.len()
    }
}

pub fn request(source: &str) -> RunRequest {
    RunRequest {
        tab: TabId::generate(),
        source: source.to_owned(),
        database: None,
        limits: Limits {
            rows: NonZeroU64::new(500).unwrap(),
            bytes: Some(NonZeroU64::MAX),
            time: Duration::from_secs(60),
        },
        read_only: false,
        gate: UpTo::new(Risk::High),
        cancel: CancellationToken::new(),
    }
}
