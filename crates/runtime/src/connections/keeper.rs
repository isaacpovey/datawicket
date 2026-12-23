use std::sync::Arc;

use datawicket_core::connection::Connection;
use tokio::time::sleep;

use super::{
    opening::Parts, session::OwnedSession, slots::Place, state::Ending, tunnels::TunnelLease,
};

/// Looks after one open session until it ends. The only one who holds its tunnel.
pub(super) struct Keeper {
    pub parts: Arc<Parts>,
    pub place: Place,
    pub connection: Connection,
    pub session: Arc<OwnedSession>,
    pub lease: Option<TunnelLease>,
}

impl Keeper {
    pub(super) async fn run(self) {
        let usage = &self.session.usage;
        let ending = tokio::select! {
            biased;
            // The app has no time for goodbyes. The server notices when the socket closes.
            () = self.parts.quit.cancelled() => return usage.end(Ending::Closed),
            ending = usage.ended() => ending,
            () = self.tunnel_lost() => Ending::Lost,
            () = self.parts.settings_replaced(&self.connection) => Ending::Closed,
            () = self.idle() => Ending::Closed,
        };
        usage.end(ending);
        self.parts
            .slots
            .leave(self.place, usage.ended().await.into());
        self.session.session.close().await;
    }

    async fn tunnel_lost(&self) {
        match &self.lease {
            Some(lease) => lease.tunnel.closed().await,
            None => std::future::pending().await,
        }
    }

    async fn idle(&self) {
        loop {
            let open_edits = self.parts.slots.open_edits(self.place.key);
            let left = self.session.usage.end_if_idle(open_edits);
            if left.is_zero() {
                return;
            }
            sleep(left).await;
        }
    }
}
