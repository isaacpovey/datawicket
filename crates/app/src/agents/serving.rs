//! Lets agents in for as long as the app runs.

use std::sync::Arc;

use datawicket_link::{LinkError, LinkServer};
use datawicket_runtime::{McpServer, serve_agents};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::bridge::Bridge;

/// Whether agents can reach this copy of the app.
pub type Reachable = Result<(), Arc<LinkError>>;

/// Agents can connect until this is dropped.
pub struct Serving {
    stop: CancellationToken,
    served: AbortOnDropHandle<()>,
}

pub fn serve(
    (link, server): (Result<LinkServer, LinkError>, McpServer),
    bridge: &Bridge,
) -> (Option<Serving>, Reachable) {
    match link {
        Ok(link) => (Some(Serving::start((link, server), bridge)), Ok(())),
        Err(error) => (None, Err(Arc::new(error))),
    }
}

impl Serving {
    fn start((link, server): (LinkServer, McpServer), bridge: &Bridge) -> Self {
        let stop = CancellationToken::new();
        Self {
            served: bridge.run(serve_agents((link, server, stop.clone()))),
            stop,
        }
    }

    pub async fn finish(self) {
        self.stop.cancel();
        // One that panicked serves nobody any more.
        self.served.await.unwrap_or(());
    }
}
