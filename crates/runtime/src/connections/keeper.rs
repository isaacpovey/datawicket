use std::sync::Arc;

use datawicket_core::connection::Connection;
use tokio::time::sleep;

use super::{
    opening::SessionManager, session::OwnedSession, slots::AttemptId, state::Ending,
    tunnels::TunnelLease,
};

/// The only one who holds the session's tunnel.
pub(super) struct Keeper {
    pub manager: Arc<SessionManager>,
    pub id: AttemptId,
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
            () = self.manager.quit.cancelled() => return usage.end(Ending::Closed),
            ending = usage.ended() => ending,
            () = self.tunnel_lost() => Ending::Lost,
            () = self.manager.settings_replaced(&self.connection) => Ending::Closed,
            () = self.idle() => Ending::Closed,
        };
        usage.end(ending);
        self.manager
            .slots
            .leave(self.id, usage.ended().await.into());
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
            let open_edits = self.manager.slots.open_edits(self.id.key);
            let left = self.session.usage.end_if_idle(open_edits);
            if left.is_zero() {
                return;
            }
            sleep(left).await;
        }
    }
}
