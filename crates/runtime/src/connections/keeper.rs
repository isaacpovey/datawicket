use std::sync::Arc;

use tokio::time::sleep;

use super::{
    opening::{SessionManager, Settings},
    session::OwnedSession,
    slots::AttemptId,
    state::Ending,
    tunnels::TunnelLease,
};

/// Holds both endpoints' leases until the session ends.
pub(super) struct Keeper {
    pub manager: Arc<SessionManager>,
    pub id: AttemptId,
    pub settings: Settings,
    pub session: Arc<OwnedSession>,
    pub lease: Option<TunnelLease>,
    pub reader_lease: Option<TunnelLease>,
}

impl Keeper {
    pub(super) async fn run(self) {
        let usage = &self.session.usage;
        let ending = tokio::select! {
            biased;
            () = self.manager.quit.cancelled() => return usage.end(Ending::Closed),
            ending = usage.ended() => ending,
            () = tunnel_lost(self.lease.as_ref()) => Ending::Lost,
            () = tunnel_lost(self.reader_lease.as_ref()) => Ending::Lost,
            () = self.manager.settings_replaced(&self.settings) => Ending::Closed,
            () = self.idle() => Ending::Closed,
        };
        usage.end(ending);
        self.manager
            .slots
            .leave(self.id, usage.ended().await.into());
        self.manager.close(self.session.session.as_ref()).await;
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

async fn tunnel_lost(lease: Option<&TunnelLease>) {
    match lease {
        Some(lease) => lease.tunnel.closed().await,
        None => std::future::pending().await,
    }
}
