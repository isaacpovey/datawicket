use std::sync::Arc;

use datawicket_core::engine::EngineError;
use tokio::{
    runtime::Handle,
    sync::{Mutex, OwnedMutexGuard},
};
use tokio_util::sync::CancellationToken;

use crate::{
    catalog::CatalogError,
    connection::{Connection, Connector},
};

/// `None` before the first call, and after one that was stopped.
type Slot = Mutex<Option<Connection>>;

/// A server connection for calls that take turns.
pub(crate) struct Shared {
    connector: Arc<Connector>,
    slot: Arc<Slot>,
    closed: CancellationToken,
}

impl Shared {
    pub(crate) fn new(connector: Arc<Connector>) -> Self {
        Self {
            connector,
            slot: Arc::default(),
            closed: CancellationToken::new(),
        }
    }

    /// Dropping this, or closing the session, also stops the work on the server.
    pub(crate) async fn call<T>(
        &self,
        work: impl AsyncFnOnce(&mut Connection) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(EngineError::Lost.into()),
            outcome = self.take_turn(work) => outcome,
        }
    }

    async fn take_turn<T>(
        &self,
        work: impl AsyncFnOnce(&mut Connection) -> Result<T, CatalogError>,
    ) -> Result<T, CatalogError> {
        let mut slot = Arc::clone(&self.slot).lock_owned().await;
        let idle = slot.take().filter(|idle| !idle.client.is_closed());
        let connection = match idle {
            Some(connection) => connection,
            None => self.connector.open().await?,
        };
        let mut turn = Turn {
            held: None,
            runtime: Handle::current(),
        };
        let held = turn.held.insert(Held { slot, connection });
        let outcome = work(&mut held.connection).await;
        let server_is_idle = match &outcome {
            Ok(_) => true,
            Err(error) => error.leaves_server_idle(),
        };
        if server_is_idle && let Some(mut held) = turn.held.take() {
            *held.slot = Some(held.connection);
        }
        outcome
    }

    pub(crate) async fn close(&self) {
        self.closed.cancel();
        // A call that has the connection stops and lets go of it by itself. Waiting for that
        // would never end if nobody polls the call.
        let connection = self.slot.try_lock().ok().and_then(|mut idle| idle.take());
        if let Some(connection) = connection {
            connection.close().await;
        }
    }
}

struct Turn {
    /// `None` once the server has nothing left to do.
    held: Option<Held>,
    /// The caller may drop its call on a thread that has none.
    runtime: Handle,
}

struct Held {
    slot: OwnedMutexGuard<Option<Connection>>,
    connection: Connection,
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(Held { slot, connection }) = self.held.take() {
            self.runtime.spawn(async move {
                connection.stop().await;
                // The next call opens its connection when this one is gone, and not beside it.
                drop(slot);
            });
        }
    }
}
