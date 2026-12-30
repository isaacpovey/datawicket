use datawicket_core::engine::RunEvent;
use tokio_util::sync::CancellationToken;

use crate::error::SqlServerError;
use datawicket_core::outbox::Outbox;

/// Whoever started a run and reads its events.
pub(crate) struct Reader {
    pub outbox: Outbox,
    pub cancel: CancellationToken,
    pub tab_closed: CancellationToken,
}

impl Reader {
    pub(crate) fn has_stopped(&self) -> bool {
        self.cancel.is_cancelled()
            || self.tab_closed.is_cancelled()
            || self.outbox.events.is_closed()
    }

    /// Resolves when nobody wants the rest of the run.
    pub(crate) async fn stopped(&self) {
        tokio::select! {
            () = self.cancel.cancelled() => {}
            () = self.tab_closed.cancelled() => {}
            () = self.outbox.events.closed() => {}
        }
    }

    pub(crate) async fn send(&mut self, event: RunEvent) -> Result<(), SqlServerError> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(SqlServerError::Cancelled),
            () = self.tab_closed.cancelled() => Err(SqlServerError::Cancelled),
            sent = self.outbox.send(event) => sent.or(Err(SqlServerError::Cancelled)),
        }
    }

    /// For what has already happened: a cancelled run still says what it changed.
    pub(crate) async fn report(&mut self, event: RunEvent) {
        tokio::select! {
            biased;
            // Fails only when the reader is gone.
            _ = self.outbox.send(event) => {}
            // Closing a tab must not wait for a reader that stopped reading.
            () = self.tab_closed.cancelled() => {}
        }
    }
}
