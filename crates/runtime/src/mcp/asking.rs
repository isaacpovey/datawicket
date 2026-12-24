use std::time::Duration;

use datawicket_core::{
    catalog::CatalogObject,
    connection::{ConnectionId, RequestId},
};
use tokio::{
    task::spawn_blocking,
    time::{Instant, timeout_at},
};

use crate::broker::{
    ANSWERS_WITHIN, AgentClient, AgentFailure, AgentRequest, BrokerError, Described, ObjectOf,
    Outcome, VisibleConnection,
};

/// What one call of a tool does. Tools reach the broker only through this, so that no tool can
/// forget the time.
#[derive(Clone, Copy)]
pub(super) struct Asking<'a> {
    client: &'a AgentClient,
    pub answer_by: Instant,
}

impl<'a> Asking<'a> {
    pub(super) fn starts_now(client: &'a AgentClient) -> Self {
        Self {
            client,
            answer_by: Instant::now() + ANSWERS_WITHIN,
        }
    }

    /// For something that the call can do without.
    pub(super) fn for_at_most(self, limit: Duration) -> Self {
        Self {
            answer_by: self.answer_by.min(Instant::now() + limit),
            ..self
        }
    }

    pub(super) async fn connections(self) -> Result<Vec<VisibleConnection>, BrokerError> {
        self.in_time(self.client.connections(self.answer_by)).await
    }

    pub(super) async fn catalog(
        self,
        connection: ConnectionId,
    ) -> Result<Vec<CatalogObject>, BrokerError> {
        let catalog = self.client.catalog((connection, self.answer_by));
        self.in_time(catalog).await
    }

    pub(super) async fn describe(self, of: ObjectOf) -> Result<Described, BrokerError> {
        self.in_time(self.client.describe((of, self.answer_by)))
            .await
    }

    /// The broker watches the time, because giving up from here would stop the query.
    pub(super) async fn submit(
        self,
        request: AgentRequest,
    ) -> Result<Outcome<AgentFailure>, BrokerError> {
        self.client.submit(request).await
    }

    pub(super) async fn result(self, id: RequestId) -> Result<Outcome<AgentFailure>, BrokerError> {
        self.client.result((id, self.answer_by)).await
    }

    /// Where it holds up nobody. A catalog can have many thousands of names.
    pub(super) async fn works_out<T: Send + 'static>(
        self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, BrokerError> {
        let done = async {
            let done = spawn_blocking(work).await;
            done.or(Err(AgentFailure::Internal.into()))
        };
        self.in_time(done).await
    }

    async fn in_time<T>(
        self,
        asked: impl Future<Output = Result<T, BrokerError>>,
    ) -> Result<T, BrokerError> {
        // At that moment the broker's own answer still comes first, which says more.
        let answer = timeout_at(self.answer_by, asked).await;
        answer.unwrap_or(Err(AgentFailure::TimedOut(ANSWERS_WITHIN).into()))
    }
}
