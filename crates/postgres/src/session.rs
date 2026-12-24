use std::{
    collections::HashMap,
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::TabId,
    edit::{PlannedEdit, RowEdit},
    engine::{
        EditRequest, EngineError, Prepared, Preview, PreviewRequest, RunHandle, RunRequest,
        ServerInfo, Session,
    },
};
use tokio::{
    sync::mpsc,
    time::{Instant, timeout, timeout_at},
};
use tokio_postgres::Client;

use crate::{
    classify::{label_all, statements},
    connection::{CONNECT_TIMEOUT, Connection, Connector},
    edits,
    error::during_own_query,
    outbox::Channel,
    preview,
    tab::{Tab, TabRun},
};

/// For looking up the names in a source.
const LABEL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct PostgresSession {
    connector: Arc<Connector>,
    server: ServerInfo,
    /// `None` once the session is closed.
    connections: Mutex<Option<Connections>>,
}

struct Connections {
    /// For everything that does not belong to a tab or need a transaction.
    shared: Arc<Client>,
    /// For one transaction at a time, because everyone's queries mix on the shared one.
    spare: Option<Connection>,
    tabs: HashMap<TabId, Tab>,
}

impl PostgresSession {
    pub(crate) async fn open(connector: Connector) -> Result<Self, EngineError> {
        let Connection { client, server, .. } = connector.open().await?;
        Ok(Self {
            connector: Arc::new(connector),
            server,
            connections: Mutex::new(Some(Connections {
                shared: Arc::new(client),
                spare: None,
                tabs: HashMap::new(),
            })),
        })
    }

    fn shared(&self) -> Result<Arc<Client>, EngineError> {
        match &*self.connections() {
            Some(connections) => Ok(Arc::clone(&connections.shared)),
            None => Err(EngineError::Lost),
        }
    }

    /// Lends a connection that nobody else uses meanwhile. It is only used again after a
    /// success, so whatever a failure left behind ends with it.
    async fn with_spare<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let spare = self
            .connections()
            .as_mut()
            .ok_or(EngineError::Lost)?
            .spare
            .take()
            .filter(|spare| !spare.client.is_closed());
        let mut spare = match spare {
            Some(spare) => spare,
            None => self.connector.open().await?,
        };
        let finished = spare.link.cancel_unless_finished();
        let outcome = {
            let done = pin!(work(&mut spare.client));
            spare.link.discard_notices_during(done).await
        };
        // It fails when the runtime is shutting down.
        finished.send(()).unwrap_or(());
        let outcome = outcome?;
        if let Some(connections) = self.connections().as_mut() {
            connections.spare = Some(spare);
        }
        Ok(outcome)
    }

    fn runs_of(&self, tab: TabId) -> Result<mpsc::Sender<TabRun>, EngineError> {
        let mut connections = self.connections();
        let tabs = &mut connections.as_mut().ok_or(EngineError::Lost)?.tabs;
        let tab = tabs
            .entry(tab)
            .or_insert_with(|| Tab::new(Arc::clone(&self.connector)));
        Ok(tab.runs.clone())
    }

    /// Nothing in here can be left half changed by a panic.
    fn connections(&self) -> MutexGuard<'_, Option<Connections>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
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
        let shared = self.shared()?;
        let statements = statements(source.to_owned()).await;
        let operations = timeout(LABEL_TIMEOUT, label_all(statements, &shared))
            .await
            .or(Err(EngineError::TimedOut(LABEL_TIMEOUT)))?
            .map_err(|error| during_own_query(&error.into(), LABEL_TIMEOUT))?;
        Ok(Prepared {
            operations,
            complete: true,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let channel = Channel::open().await.or(Err(EngineError::Lost))?;
        let run = TabRun {
            request,
            outbox: channel.outbox,
            finished: channel.finished,
        };
        self.runs_of(run.request.tab)?
            .send(run)
            .await
            .or(Err(EngineError::Lost))?;
        Ok(RunHandle {
            events: channel.events,
        })
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        let deadline = Instant::now() + preview::TIME_LIMIT;
        let preview =
            async |client: &mut Client| preview::preview(client, (&request, deadline)).await;
        match timeout_at(deadline, self.with_spare(preview)).await {
            Err(_) | Ok(Err(EngineError::TimedOut(_))) => Ok(preview::unknown()),
            Ok(outcome) => outcome,
        }
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        edits::plan(edits)
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        self.with_spare(async |client: &mut Client| edits::apply(client, &request).await)
            .await
    }

    async fn close_tab(&self, tab: TabId) {
        let tab = self
            .connections()
            .as_mut()
            .and_then(|connections| connections.tabs.remove(&tab));
        if let Some(tab) = tab {
            tab.close().await;
        }
    }

    async fn close(&self) {
        let connections = self.connections().take();
        for tab in connections
            .into_iter()
            .flat_map(|open| open.tabs.into_values())
        {
            tab.close().await;
        }
    }
}
