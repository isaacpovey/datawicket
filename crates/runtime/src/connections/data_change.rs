use datawicket_core::connection::ConnectionId;
use tokio::sync::broadcast::Sender;

pub(super) const CHANGES_KEPT: usize = 64;

/// The data of a connection may change from when this is made until it is dropped.
pub(super) struct DataChange {
    connection: ConnectionId,
    announced: Sender<ConnectionId>,
}

impl DataChange {
    pub(super) fn begin((connection, announced): (ConnectionId, Sender<ConnectionId>)) -> Self {
        let change = Self {
            connection,
            announced,
        };
        change.announce();
        change
    }

    pub(super) fn announce(&self) {
        // Fails only when nobody is listening.
        self.announced.send(self.connection).ok();
    }
}

/// Otherwise what was read during the change would pass for what came of it.
impl Drop for DataChange {
    fn drop(&mut self) {
        self.announce();
    }
}
