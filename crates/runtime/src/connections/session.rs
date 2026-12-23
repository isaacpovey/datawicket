use std::sync::Arc;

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
use tokio::sync::mpsc;

use super::{
    SessionKey,
    run::{Run, RunLog},
    state::Ending,
    usage::Usage,
};

/// The engine has a buffer of its own. This one only has to exist.
const EVENT_BUFFER: usize = 1;

/// An engine's session with an owner, a history and an end.
pub(super) struct OwnedSession {
    pub key: SessionKey,
    pub session: Arc<dyn Session>,
    pub usage: Arc<Usage>,
    pub log: RunLog,
}

impl OwnedSession {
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

    async fn prepare(&self, source: &str) -> Result<Prepared, EngineError> {
        self.using(self.session.prepare(source)).await
    }

    /// Every failure arrives as `Finished`, so that it is in the history by then.
    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let (reader, events) = mpsc::channel(EVENT_BUFFER);
        let run = Run {
            key: self.key,
            session: Arc::clone(&self.session),
            usage: Arc::clone(&self.usage),
            log: self.log.clone(),
        };
        // A task of its own, because the run has to be written down even if the caller leaves.
        tokio::spawn(run.follow(request, reader));
        Ok(RunHandle { events })
    }

    async fn preview(&self, operation: &Operation) -> Result<Preview, EngineError> {
        self.using(self.session.preview(operation)).await
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        self.session.plan_edits(edits)
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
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
