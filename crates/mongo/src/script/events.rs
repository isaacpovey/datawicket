use std::sync::atomic::{AtomicBool, Ordering};

use datawicket_core::engine::RunEvent;
use tokio::{
    select,
    sync::mpsc::{Permit, Sender},
};
use tokio_util::sync::CancellationToken;

/// Tells the reader of a run what happens. A slow reader holds the run back, until the run is
/// cancelled. From then on, only what the channel has room for is still told.
pub(super) struct Events {
    sender: Sender<RunEvent>,
    cancelled: CancellationToken,
    is_incomplete: AtomicBool,
}

impl Events {
    pub(super) fn to(sender: Sender<RunEvent>, cancelled: CancellationToken) -> Self {
        Self {
            sender,
            cancelled,
            is_incomplete: false.into(),
        }
    }

    pub(super) async fn tell(&self, event: RunEvent) {
        if let Some(room) = self.room().await {
            room.send(event);
        }
    }

    /// `None` when nothing more can be told.
    pub(super) async fn room(&self) -> Option<Permit<'_, RunEvent>> {
        let room = select! {
            biased;
            room = self.sender.reserve() => room.ok(),
            () = self.cancelled.cancelled() => None,
        };
        if room.is_none() {
            self.is_incomplete.store(true, Ordering::Relaxed);
        }
        room
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.is_cancelled()
    }

    /// Whether something was not told.
    pub(super) fn is_incomplete(&self) -> bool {
        self.is_incomplete.load(Ordering::Relaxed)
    }
}
