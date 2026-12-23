use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::TabId,
    edit::{PlannedEdit, RowEdit},
    engine::{
        EditRequest, EngineError, Prepared, Preview, RunHandle, RunRequest, ServerInfo, Session,
    },
    operation::Operation,
};
use tokio::{sync::mpsc, time::timeout};
use tokio_postgres::Client;

use crate::{
    classify::Classifier,
    connection::{CONNECT_TIMEOUT, Connection, Connector},
    tab::{Tab, TabRun},
};

/// Events a slow reader may leave waiting before the server is made to wait.
const EVENT_BUFFER: usize = 64;

pub(crate) struct PostgresSession {
    connector: Arc<Connector>,
    classifier: Arc<dyn Classifier>,
    server: ServerInfo,
    /// For everything that does not belong to a tab. `None` once the session is closed.
    shared: Mutex<Option<Arc<Client>>>,
    tabs: Mutex<HashMap<TabId, Tab>>,
}

impl PostgresSession {
    pub(crate) async fn open(
        connector: Connector,
        classifier: Arc<dyn Classifier>,
    ) -> Result<Self, EngineError> {
        let Connection { client, server, .. } = connector.open().await?;
        Ok(Self {
            connector: Arc::new(connector),
            classifier,
            server,
            shared: Mutex::new(Some(Arc::new(client))),
            tabs: Mutex::default(),
        })
    }

    fn shared(&self) -> Result<Arc<Client>, EngineError> {
        lock(&self.shared).clone().ok_or(EngineError::Lost)
    }

    fn runs_of(&self, tab: TabId) -> mpsc::Sender<TabRun> {
        lock(&self.tabs)
            .entry(tab)
            .or_insert_with(|| Tab::new(Arc::clone(&self.connector), Arc::clone(&self.classifier)))
            .runs
            .clone()
    }
}

/// Nothing here can be left half changed by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unsupported<T>(what: &str) -> Result<T, EngineError> {
    Err(EngineError::Unsupported(what.to_owned()))
}

#[async_trait]
impl Session for PostgresSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        let shared = self.shared()?;
        match timeout(CONNECT_TIMEOUT, shared.check_connection()).await {
            Ok(Ok(())) => Ok(self.server.clone()),
            Ok(Err(_)) | Err(_) => Err(EngineError::Lost),
        }
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        unsupported("listing objects")
    }

    async fn describe(&self, _object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        unsupported("describing an object")
    }

    async fn completion_data(
        &self,
        _objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        unsupported("completion")
    }

    async fn definition(&self, _object: &ObjectRef) -> Result<Option<String>, EngineError> {
        unsupported("object definitions")
    }

    async fn browse(&self, _request: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported("browsing")
    }

    fn browse_source(&self, _request: &BrowseRequest) -> Result<String, EngineError> {
        unsupported("browsing")
    }

    async fn prepare(&self, source: &str) -> Result<Prepared, EngineError> {
        let statements = self.classifier.classify(source).await?;
        Ok(Prepared {
            operations: statements
                .into_iter()
                .map(|statement| statement.operation)
                .collect(),
            complete: true,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let (sender, events) = mpsc::channel(EVENT_BUFFER);
        let run = TabRun {
            events: sender,
            request,
        };
        self.runs_of(run.request.tab)
            .send(run)
            .await
            .or(Err(EngineError::Lost))?;
        Ok(RunHandle { events })
    }

    async fn preview(&self, _operation: &Operation) -> Result<Preview, EngineError> {
        unsupported("previews")
    }

    fn plan_edits(&self, _edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported("editing rows")
    }

    async fn apply_edits(&self, _request: EditRequest) -> Result<(), EngineError> {
        unsupported("editing rows")
    }

    async fn close_tab(&self, tab: TabId) {
        let tab = lock(&self.tabs).remove(&tab);
        if let Some(tab) = tab {
            tab.close().await;
        }
    }

    async fn close(&self) {
        lock(&self.shared).take();
        let tabs = std::mem::take(&mut *lock(&self.tabs));
        for tab in tabs.into_values() {
            tab.close().await;
        }
    }
}
