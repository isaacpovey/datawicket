use std::{
    collections::HashMap,
    num::NonZeroU64,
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
        Before, EditRequest, EngineError, Limits, Matched, PrepareRequest, Prepared, Preview,
        PreviewRequest, RunHandle, RunRequest, ServerInfo, Session,
    },
};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;

use crate::{
    catalog::{self, Browse, CatalogError, ReadsOnly, TIME_LIMIT},
    connection::{CONNECT_TIMEOUT, Client, Connection, Connector},
    edits,
    error::{SqlServerError, during_own_query},
    label::{Parsed, learn},
    preview,
    shared::Shared,
    sql::statements,
    tab::{Purpose, Tab},
};
use datawicket_core::outbox::{Channel, Outbox};

/// For looking up the names in a source.
const LABEL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct SqlServerSession {
    connector: Arc<Connector>,
    server: ServerInfo,
    /// `None` once the session is closed.
    connections: Mutex<Option<Connections>>,
}

/// Five at most, and those of the tabs. Only the first is there from the start.
struct Connections {
    /// For looking up what names stand for.
    labels: Arc<Shared>,
    catalog: Arc<Shared>,
    /// Pages of tables may be slow. The catalog does not wait for them.
    pages: Arc<Shared>,
    /// Counting a large table takes longer than anyone waits for the next page.
    counts: Arc<Shared>,
    /// For previews and edits.
    changes: Arc<Shared>,
    tabs: HashMap<TabId, Tab>,
}

impl SqlServerSession {
    pub(crate) async fn open(connector: Connector) -> Result<Self, EngineError> {
        let connection = connector.open().await?;
        let server = connection.server.clone();
        let connector = Arc::new(connector);
        let shared = |open: Option<Connection>| Arc::new(Shared::new(Arc::clone(&connector), open));
        let connections = Connections {
            labels: shared(Some(connection)),
            catalog: shared(None),
            pages: shared(None),
            counts: shared(None),
            changes: shared(None),
            tabs: HashMap::new(),
        };
        Ok(Self {
            connector,
            server,
            connections: Mutex::new(Some(connections)),
        })
    }

    fn pick(
        &self,
        pick: impl FnOnce(&Connections) -> &Arc<Shared>,
    ) -> Result<Arc<Shared>, EngineError> {
        let connections = self.connections();
        let picked = connections.as_ref().map(|open| Arc::clone(pick(open)));
        picked.ok_or(EngineError::Lost)
    }

    async fn on_catalog<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, CatalogError>,
    ) -> Result<T, EngineError> {
        let catalog = self.pick(|open| &open.catalog)?;
        let ended = timeout(TIME_LIMIT, catalog.call(work)).await;
        Ok(ended.or(Err(EngineError::TimedOut(TIME_LIMIT)))??)
    }

    fn queue(
        &self,
        (request, outbox, purpose): (RunRequest, Outbox, Purpose),
    ) -> Result<(), EngineError> {
        let mut connections = self.connections();
        let tabs = &mut connections.as_mut().ok_or(EngineError::Lost)?.tabs;
        let tab = tabs
            .entry(request.tab)
            .or_insert_with(|| Tab::new(Arc::clone(&self.connector)));
        tab.has_own_settings |=
            matches!(purpose, Purpose::Run(_)) && preview::may_change_settings(&request.source);
        tab.queue((request, outbox, purpose))
    }

    /// On the connection that the run would use, because an earlier run may have changed there
    /// what a name stands for.
    async fn prepare_in(&self, (source, tab): (&str, TabId)) -> Result<Prepared, EngineError> {
        // Closed once this is dropped, which stops the question.
        let Channel {
            outbox,
            events: _events,
            ..
        } = Channel::open().await.or(Err(EngineError::Lost))?;
        let (answer, answered) = oneshot::channel();
        self.queue((question(source, tab), outbox, Purpose::Question(answer)))?;
        answered.await.or(Err(EngineError::Lost))?
    }

    async fn prepare_anywhere(&self, source: &str) -> Result<Prepared, EngineError> {
        let labels = self.pick(|open| &open.labels)?;
        let operations = labels.call(async |client| {
            let statements = statements(source).into_iter();
            let parsed = statements.map(|statement| Parsed::new(source, statement));
            let parsed: Vec<_> = parsed.collect();
            let world = learn(client, &parsed).await?;
            Ok(parsed
                .iter()
                .map(|statement| statement.label(&world))
                .collect())
        });
        Ok(Prepared {
            operations: operations.await?,
            complete: true,
            on: None,
        })
    }

    /// A preview is not told which tab it is for.
    fn a_tab_has_own_settings(&self) -> bool {
        let connections = self.connections();
        let mut tabs = connections.iter().flat_map(|open| open.tabs.values());
        tabs.any(|tab| tab.has_own_settings)
    }

    /// Nothing in here can be left half changed by a panic.
    fn connections(&self) -> MutexGuard<'_, Option<Connections>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// It is only labelled, never run.
fn question(source: &str, tab: TabId) -> RunRequest {
    RunRequest {
        tab,
        source: source.to_owned(),
        database: None,
        schema: None,
        on: None,
        limits: Limits {
            rows: NonZeroU64::MIN,
            bytes: None,
            time: LABEL_TIMEOUT,
        },
        read_only: true,
        gate: Arc::new(ReadsOnly),
        cancel: CancellationToken::new(),
    }
}

/// `use` would do it, but then nobody could say which database a page or an edit is for.
fn stay_in_place((database, schema): (Option<&str>, Option<&str>)) -> Result<(), EngineError> {
    let refused = |what: &str| Err(EngineError::Unsupported(what.to_owned()));
    match (database, schema) {
        (None, None) => Ok(()),
        (Some(_), _) => refused("choosing a database for one run"),
        (None, Some(_)) => refused("choosing a schema for a tab"),
    }
}

#[async_trait]
impl Session for SqlServerSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        let labels = self.pick(|open| &open.labels)?;
        let answer = labels.call(async |client| Ok(client.run("select 1").await?));
        match timeout(CONNECT_TIMEOUT, answer).await {
            Ok(Ok(())) => Ok(self.server.clone()),
            Ok(Err(_)) | Err(_) => Err(EngineError::Lost),
        }
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.on_catalog(catalog::list).await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.on_catalog(async |client| catalog::describe(client, object).await)
            .await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        self.on_catalog(async |client| catalog::completion_data(client, objects).await)
            .await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        self.on_catalog(async |client| catalog::definition(client, object).await)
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
        Ok(catalog::browse_source(request)?)
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        let browse = Browse {
            connection: &*self.pick(|open| &open.counts)?,
            gate: &ReadsOnly,
        };
        Ok(browse.count(request).await?)
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        Ok(catalog::filter_source(request)?)
    }

    async fn prepare(
        &self,
        PrepareRequest { source, place }: PrepareRequest<'_>,
    ) -> Result<Prepared, EngineError> {
        let answer = async {
            match place {
                Some(place) => {
                    stay_in_place((None, place.schema))?;
                    self.prepare_in((source, place.tab)).await
                }
                None => self.prepare_anywhere(source).await,
            }
        };
        let answered = timeout(LABEL_TIMEOUT, answer).await;
        answered.or(Err(EngineError::TimedOut(LABEL_TIMEOUT)))?
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        stay_in_place((request.database.as_deref(), request.schema.as_deref()))?;
        let channel = Channel::open().await.or(Err(EngineError::Lost))?;
        self.queue((request, channel.outbox, Purpose::Run(channel.finished)))?;
        Ok(RunHandle {
            events: channel.events,
        })
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        stay_in_place((request.database.as_deref(), None))?;
        if request.before == Before::MayChange {
            return Ok(Preview::without_rows(Matched::DependsOnEarlier));
        }
        let deadline = Instant::now() + preview::TIME_LIMIT;
        let changes = self.pick(|open| &open.changes)?;
        let preview =
            changes.call(async |client| Ok(preview::preview(client, (&request, deadline)).await?));
        match timeout_at(deadline, preview).await {
            Err(_) => Ok(Preview::without_rows(Matched::Unknown)),
            Ok(outcome) => {
                let shown = outcome?;
                Ok(match self.a_tab_has_own_settings() {
                    true => preview::with_other_settings(shown),
                    false => shown,
                })
            }
        }
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        edits::plan(edits).map_err(|error| during_own_query(&error, edits::TIME_LIMIT))
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        let changes = self.pick(|open| &open.changes)?;
        let saved = changes.call(async |client| {
            let saved = timeout(edits::TIME_LIMIT, edits::apply(client, &request)).await;
            let saved = saved.or(Err(SqlServerError::TimedOut))?;
            Ok(saved.map_err(|error| during_own_query(&error, edits::TIME_LIMIT))?)
        });
        Ok(saved.await?)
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
            labels,
            catalog,
            pages,
            counts,
            changes,
            tabs,
        } = connections;
        for shared in [labels, catalog, pages, counts, changes] {
            shared.close().await;
        }
        for tab in tabs.into_values() {
            tab.close().await;
        }
    }
}
