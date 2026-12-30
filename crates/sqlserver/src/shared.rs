use std::sync::Arc;

use datawicket_core::engine::EngineError;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{
    catalog::CatalogError,
    connection::{Client, Connection, Connector},
};

/// A server connection for calls that take turns.
pub(crate) struct Shared {
    connector: Arc<Connector>,
    /// `None` before the first call, and after one that was stopped.
    slot: Mutex<Option<Connection>>,
    closed: CancellationToken,
}

impl Shared {
    pub(crate) fn new(connector: Arc<Connector>, connection: Option<Connection>) -> Self {
        Self {
            connector,
            slot: Mutex::new(connection),
            closed: CancellationToken::new(),
        }
    }

    /// Dropping this, or closing the session, closes the socket, and then the server stops too.
    pub(crate) async fn call<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(EngineError::Lost.into()),
            outcome = self.take_turn(work) => outcome,
        }
    }

    async fn take_turn<T>(
        &self,
        work: impl AsyncFnOnce(&mut Client) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        let mut slot = self.slot.lock().await;
        let mut connection = match slot.take() {
            Some(connection) => connection,
            None => self.connector.open().await?,
        };
        let outcome = work(&mut connection.client).await;
        if connection.client.is_idle() {
            *slot = Some(connection);
        }
        outcome
    }

    pub(crate) async fn close(&self) {
        self.closed.cancel();
        // A call that has the connection drops it by itself.
        let connection = self.slot.try_lock().ok().and_then(|mut idle| idle.take());
        if let Some(connection) = connection {
            connection.close().await;
        }
    }
}
