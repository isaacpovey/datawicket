use std::time::Duration;

use datawicket_link::{LinkServer, NewConnection};
use tokio::{task::JoinSet, time::sleep};
use tokio_util::sync::CancellationToken;

use super::McpServer;

/// Such as when the app has no more files to open.
const TRIES_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// Serves every agent that connects until `stop` is cancelled, and then hangs up on all of them.
pub async fn serve_agents((link, server, stop): (LinkServer, McpServer, CancellationToken)) {
    let mut agents = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            Some(_) = agents.join_next() => {}
            connection = link.accept() => match connection {
                Ok(connection) => {
                    agents.spawn(serve((server.clone(), connection)));
                }
                Err(_) => {
                    stop.run_until_cancelled(sleep(TRIES_AGAIN_AFTER)).await;
                }
            },
        }
    }
    agents.shutdown().await;
}

async fn serve((server, connection): (McpServer, NewConnection)) {
    // The link hangs up on a program that it cannot identify.
    if let Ok(agent) = connection.identify().await {
        server.serve((agent.caller, agent.stream)).await;
    }
}
