use std::sync::Arc;

use super::{
    SessionKey,
    data_change::DataChange,
    gate::ReadOnly,
    run::{Run, RunLog},
    state::Ending,
    usage::Usage,
};
use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::TabId,
    edit::{PlannedEdit, RowEdit},
    engine::{
        EditRequest, EngineError, PrepareRequest, Prepared, Preview, PreviewRequest, Refusal,
        RunHandle, RunRequest, ServerInfo, Session,
    },
};

/// An engine's session with an owner, a history and an end.
pub(super) struct OwnedSession {
    pub key: SessionKey,
    pub read_only: bool,
    pub writer: std::sync::OnceLock<Arc<Self>>,
    pub session: Arc<dyn Session>,
    /// Where a run that names no database starts. `None` when no run can name one.
    pub default_database: Option<String>,
    pub usage: Arc<Usage>,
    pub log: RunLog,
}

impl OwnedSession {
    pub(super) fn on_writer(self: &Arc<Self>) -> Arc<Self> {
        if let Some(writer) = self.writer.get() {
            return Arc::clone(writer);
        }
        let Some(session) = self.session.writer() else {
            return Arc::clone(self);
        };
        Arc::clone(self.writer.get_or_init(|| {
            Arc::new(Self {
                key: self.key,
                read_only: self.read_only,
                writer: std::sync::OnceLock::new(),
                session,
                default_database: self.default_database.clone(),
                usage: Arc::clone(&self.usage),
                log: self.log.clone(),
            })
        }))
    }

    /// Ends the session if the server does not answer.
    pub(super) async fn check(&self) {
        if self.server().await.is_err() {
            self.usage.end(Ending::Lost);
        }
    }

    async fn using<T>(
        &self,
        work: impl Future<Output = Result<T, EngineError>> + Send,
    ) -> Result<T, EngineError> {
        let using = self.usage.begin()?;
        let outcome = work.await;
        using.finish(&outcome);
        outcome
    }
}

#[async_trait]
impl Session for OwnedSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        self.using(self.session.server()).await
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.using(self.session.catalog()).await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.using(self.session.describe(object)).await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        self.using(self.session.completion_data(objects)).await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        self.using(self.session.definition(object)).await
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        self.using(self.session.browse(request)).await
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        self.session.browse_source(request)
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        self.using(self.session.count(request)).await
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        self.session.filter_source(request)
    }

    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError> {
        let using = match &request.place {
            Some(place) => self.usage.begin_in(place.tab)?,
            None => self.usage.begin()?,
        };
        let outcome = self.session.prepare(request).await;
        using.finish(&outcome);
        outcome
    }

    async fn run(&self, mut request: RunRequest) -> Result<RunHandle, EngineError> {
        if self.read_only {
            if !request.read_only {
                return Err(Refusal::Denied.into());
            }
            request.gate = Arc::new(ReadOnly(request.gate));
        }
        let run = Run {
            key: self.key,
            session: Arc::clone(&self.session),
            default_database: self.default_database.clone(),
            usage: Arc::clone(&self.usage),
            log: self.log.clone(),
        };
        Ok(run.start(request).await)
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        self.using(self.session.preview(request)).await
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        if self.read_only {
            return Err(Refusal::Denied.into());
        }
        self.session.plan_edits(edits)
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        if self.read_only {
            return Err(Refusal::Denied.into());
        }
        let _change = DataChange::begin((self.key.connection, self.log.data_changes.clone()));
        self.using(self.session.apply_edits(request)).await
    }

    async fn close_tab(&self, tab: TabId) {
        self.session.close_tab(tab).await;
        self.usage.tab_closed(tab);
    }

    async fn close(&self) {
        self.usage.end(Ending::Closed);
    }
}
