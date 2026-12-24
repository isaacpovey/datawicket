use std::{
    collections::HashMap,
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::TabId,
    edit::{PlannedEdit, RowEdit},
    engine::{
        Before, EditRequest, EngineError, Matched, Prepared, Preview, PreviewRequest, RunHandle,
        RunRequest, ServerInfo, Session,
    },
};
use tokio::{
    sync::mpsc,
    time::{Instant, timeout, timeout_at},
};
use tokio_postgres::Client;

use crate::{
    catalog::{
        Browse, CatalogError, ReadsOnly, browse_source, completion_data, definition, describe,
        filter_source, list,
    },
    classify::{label_all, statements},
    connection::{CONNECT_TIMEOUT, Connection, Connector},
    edits,
    error::during_own_query,
    outbox::Channel,
    preview,
    shared::Shared,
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

/// Five at most, and those of the tabs. Only the first is there from the start.
struct Connections {
    /// For looking up what names stand for. Everyone's queries mix on it, so none waits for
    /// a turn.
    labels: Arc<Client>,
    catalog: Arc<Shared>,
    /// Pages of tables may be slow. The catalog does not wait for them.
    pages: Arc<Shared>,
    /// Counting a large table takes longer than anyone waits for the next page.
    counts: Arc<Shared>,
    /// For previews and edits.
    changes: Arc<Shared>,
    tabs: HashMap<TabId, Tab>,
}

impl PostgresSession {
    pub(crate) async fn open(connector: Connector) -> Result<Self, EngineError> {
        let Connection { client, server, .. } = connector.open().await?;
        // A lookup that nobody waits for any more would hold up the next ones.
        let limit = format!("set statement_timeout = {}", LABEL_TIMEOUT.as_millis());
        client
            .batch_execute(&limit)
            .await
            .map_err(|error| during_own_query(&error.into(), LABEL_TIMEOUT))?;
        let connector = Arc::new(connector);
        let shared = || Arc::new(Shared::new(Arc::clone(&connector)));
        let connections = Connections {
            labels: Arc::new(client),
            catalog: shared(),
            pages: shared(),
            counts: shared(),
            changes: shared(),
            tabs: HashMap::new(),
        };
        Ok(Self {
            connector,
            server,
            connections: Mutex::new(Some(connections)),
        })
    }

    fn pick<T>(&self, pick: impl FnOnce(&Connections) -> &Arc<T>) -> Result<Arc<T>, EngineError> {
        let connections = self.connections();
        connections
            .as_ref()
            .map(|open| Arc::clone(pick(open)))
            .ok_or(EngineError::Lost)
    }

    async fn on_catalog<T>(
        &self,
        work: impl AsyncFnOnce(&mut Connection) -> Result<T, CatalogError>,
    ) -> Result<T, EngineError> {
        Ok(self.pick(|open| &open.catalog)?.call(work).await?)
    }

    async fn on_changes<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let changes = self.pick(|open| &open.changes)?;
        let outcome = changes.call(async |connection| {
            let Connection { client, link, .. } = connection;
            Ok(link.discard_notices_during(pin!(work(client))).await?)
        });
        Ok(outcome.await?)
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

/// A connection cannot leave the database it was opened in.
fn stay_in_database(chosen: Option<&str>) -> Result<(), EngineError> {
    match chosen {
        None => Ok(()),
        Some(_) => Err(EngineError::Unsupported(
            "choosing a database for one run".to_owned(),
        )),
    }
}

#[async_trait]
impl Session for PostgresSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        let labels = self.pick(|open| &open.labels)?;
        match timeout(CONNECT_TIMEOUT, labels.check_connection()).await {
            Ok(Ok(())) => Ok(self.server.clone()),
            Ok(Err(_)) | Err(_) => Err(EngineError::Lost),
        }
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.on_catalog(list).await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.on_catalog(async |connection| describe(connection, object).await)
            .await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        self.on_catalog(async |connection| completion_data(connection, objects).await)
            .await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        self.on_catalog(async |connection| definition(connection, object).await)
            .await
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        let browse = Browse {
            connection: &*self.pick(|open| &open.pages)?,
            gate: &ReadsOnly,
        };
        Ok(browse.page(request).await?)
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        Ok(browse_source(request)?)
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        let browse = Browse {
            connection: &*self.pick(|open| &open.counts)?,
            gate: &ReadsOnly,
        };
        Ok(browse.count(request).await?)
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        Ok(filter_source(request)?)
    }

    async fn prepare(&self, source: &str) -> Result<Prepared, EngineError> {
        let labels = self.pick(|open| &open.labels)?;
        let statements = statements(source.to_owned()).await;
        let operations = timeout(LABEL_TIMEOUT, label_all(statements, &labels))
            .await
            .or(Err(EngineError::TimedOut(LABEL_TIMEOUT)))?
            .map_err(|error| during_own_query(&error.into(), LABEL_TIMEOUT))?;
        Ok(Prepared {
            operations,
            complete: true,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        stay_in_database(request.database.as_deref())?;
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
        stay_in_database(request.database.as_deref())?;
        if request.before == Before::MayChange {
            return Ok(Preview::without_rows(Matched::DependsOnEarlier));
        }
        let deadline = Instant::now() + preview::TIME_LIMIT;
        let preview =
            async |client: &mut Client| preview::preview(client, (&request, deadline)).await;
        match timeout_at(deadline, self.on_changes(preview)).await {
            Err(_) | Ok(Err(EngineError::TimedOut(_))) => Ok(preview::unknown()),
            Ok(outcome) => outcome,
        }
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        edits::plan(edits)
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        self.on_changes(async |client: &mut Client| edits::apply(client, &request).await)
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
        let Some(connections) = self.connections().take() else {
            return;
        };
        let Connections {
            catalog,
            pages,
            counts,
            changes,
            ..
        } = &connections;
        for shared in [catalog, pages, counts, changes] {
            shared.close().await;
        }
        for tab in connections.tabs.into_values() {
            tab.close().await;
        }
    }
}
