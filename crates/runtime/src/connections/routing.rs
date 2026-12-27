//! One owner and one history for the writer and its read replica.

use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, ObjectDetail, ObjectRef},
    connection::TabId,
    edit::{PlannedEdit, RowEdit},
    engine::{
        EditRequest, EngineError, Gate, Place, PrepareRequest, Prepared, Preview, PreviewRequest,
        Refusal, RoutePlan, RunHandle, RunRequest, ServerInfo, Session,
    },
    operation::Operation,
};

#[derive(Clone)]
pub(super) struct Routed {
    mode: Mode,
    writer: Arc<dyn Session>,
    reader: Result<Arc<dyn Session>, EngineError>,
}

#[derive(Clone, Copy)]
enum Mode {
    Automatic,
    Writer,
}

impl Routed {
    pub(super) fn new(
        writer: Arc<dyn Session>,
        reader: Result<Arc<dyn Session>, EngineError>,
    ) -> Self {
        Self {
            mode: Mode::Automatic,
            writer,
            reader,
        }
    }

    fn reader(&self) -> Result<&dyn Session, EngineError> {
        match self.mode {
            Mode::Automatic => self.reader.as_deref().map_err(Clone::clone),
            Mode::Writer => Ok(self.writer.as_ref()),
        }
    }
}

fn independent_read(prepared: &Prepared) -> bool {
    prepared.complete && prepared.operations.iter().all(Operation::is_plain_read)
}

/// Labels can change between planning and execution, especially on a lagging replica.
struct ReadGate(Arc<dyn Gate>);

#[async_trait]
impl Gate for ReadGate {
    async fn admit(&self, operation: &Operation) -> Result<(), Refusal> {
        if !operation.is_plain_read() {
            return Err(Refusal::Denied);
        }
        self.0.admit(operation).await
    }
}

#[async_trait]
impl Session for Routed {
    fn writer(&self) -> Option<Arc<dyn Session>> {
        match self.mode {
            Mode::Writer => None,
            Mode::Automatic => Some(Arc::new(Self {
                mode: Mode::Writer,
                ..self.clone()
            })),
        }
    }

    async fn server(&self) -> Result<ServerInfo, EngineError> {
        self.writer.server().await
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        self.reader()?.catalog().await
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.reader()?.describe(object).await
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        self.reader()?.completion_data(objects).await
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        self.reader()?.definition(object).await
    }

    async fn browse(&self, request: &BrowseRequest) -> Result<Page, EngineError> {
        self.reader()?.browse(request).await
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        self.reader()?.browse_source(request)
    }

    async fn count(&self, request: &CountRequest) -> Result<u64, EngineError> {
        self.reader()?.count(request).await
    }

    fn filter_source(&self, request: &FilterRequest) -> Result<String, EngineError> {
        self.reader()?.filter_source(request)
    }

    async fn prepare(&self, request: PrepareRequest<'_>) -> Result<Prepared, EngineError> {
        if matches!(self.mode, Mode::Writer) {
            return self.writer.prepare(request).await;
        }
        let writer = match self.writer.prepare_route(request).await? {
            RoutePlan::Pinned(plan) => return Ok(plan),
            RoutePlan::Independent(plan) => plan,
        };
        if !independent_read(&writer) {
            return Ok(writer);
        }
        let replica = self.reader()?.prepare(request).await?;
        if !independent_read(&replica) {
            return Err(Refusal::Denied.into());
        }
        Ok(replica)
    }

    async fn run(&self, mut request: RunRequest) -> Result<RunHandle, EngineError> {
        if matches!(self.mode, Mode::Writer) {
            return self.writer.run(request).await;
        }
        let question = PrepareRequest {
            source: &request.source,
            place: Some(Place {
                tab: request.tab,
                schema: request.schema.as_deref(),
            }),
        };
        let plan = self.writer.prepare_route(question).await?;
        let writer = match plan {
            RoutePlan::Independent(plan)
                if independent_read(&plan) && (request.on.is_none() || request.on != plan.on) =>
            {
                request.read_only = true;
                request.gate = Arc::new(ReadGate(request.gate));
                return self.reader()?.run(request).await;
            }
            RoutePlan::Independent(plan) | RoutePlan::Pinned(plan) => plan,
        };
        // Preserve a previous approval's or export's binding. The engine refuses a mismatch.
        request.on = request.on.or(writer.on);
        self.writer.run(request).await
    }

    async fn preview(&self, request: PreviewRequest) -> Result<Preview, EngineError> {
        self.writer.preview(request).await
    }

    fn plan_edits(&self, edits: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        self.writer.plan_edits(edits)
    }

    async fn apply_edits(&self, request: EditRequest) -> Result<(), EngineError> {
        self.writer.apply_edits(request).await
    }

    async fn close_tab(&self, tab: TabId) {
        self.writer.close_tab(tab).await;
        if let Ok(reader) = &self.reader {
            reader.close_tab(tab).await;
        }
    }

    async fn close(&self) {
        self.writer.close().await;
        if let Ok(reader) = &self.reader {
            reader.close().await;
        }
    }
}
