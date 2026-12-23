use datawicket_core::engine::RunEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::PostgresError;

/// Whoever started a run and reads its events.
pub(crate) struct Reader {
    pub events: mpsc::Sender<RunEvent>,
    pub cancel: CancellationToken,
    pub tab_closed: CancellationToken,
}

impl Reader {
    pub(crate) fn has_stopped(&self) -> bool {
        self.cancel.is_cancelled() || self.tab_closed.is_cancelled() || self.events.is_closed()
    }

    /// Resolves when nobody wants the rest of the run.
    pub(crate) async fn stopped(&self) {
        tokio::select! {
            () = self.cancel.cancelled() => {}
            () = self.tab_closed.cancelled() => {}
            () = self.events.closed() => {}
        }
    }

    pub(crate) async fn send(&self, event: RunEvent) -> Result<(), PostgresError> {
        tokio::select! {
            biased;
            () = self.stopped() => Err(PostgresError::Cancelled),
            sent = self.events.send(event) => sent.or(Err(PostgresError::Cancelled)),
        }
    }

    /// For what has already happened: a cancelled run still says what it changed.
    pub(crate) async fn report(&self, event: RunEvent) {
        tokio::select! {
            biased;
            // Fails only when the reader is gone.
            _ = self.events.send(event) => {}
            // Closing a tab must not wait for a reader that stopped reading.
            () = self.tab_closed.cancelled() => {}
        }
    }
}
