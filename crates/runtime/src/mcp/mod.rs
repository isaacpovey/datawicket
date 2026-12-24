//! The tools that agents call over MCP. Decides nothing: the broker does that.

mod agent;
mod answer;
mod asking;
mod incoming;
#[cfg(target_os = "macos")]
mod link;
mod listing;
mod names;
mod outcome;
mod quotes;
mod room;
#[cfg(test)]
mod tests;
mod tools;
mod transport;
mod unknown;

use datawicket_core::agent::Caller;
use rmcp::ServiceExt;
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(target_os = "macos")]
pub use self::link::serve_agents;
use self::{
    agent::ConnectedAgent,
    transport::{AgentTransport, HangUp},
};
use crate::{Broker, EngineRegistry};

#[derive(Clone)]
pub struct McpServer {
    pub broker: Broker,
    pub engines: EngineRegistry,
}

impl McpServer {
    /// Serves one agent until it leaves, or not at all when the person blocked it. Dropping this
    /// hangs up on it. Either way, everything that runs for it stops, except what the person
    /// approved.
    pub async fn serve<S>(&self, (caller, stream): (Caller, S))
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        // It would hold a place that others need.
        if self.broker.client(caller.clone()).is_blocked().await {
            return;
        }
        let hang_up = HangUp::default();
        let _leaves = hang_up.now.clone().drop_guard();
        let agent = ConnectedAgent::new((self, caller, hang_up.clone()));
        let hello = Box::pin(agent.serve(AgentTransport::new((stream, hang_up))));
        // It fails when the agent leaves before it said hello.
        if let Ok(serving) = hello.await {
            // It fails when a task of rmcp panics, and then there is nobody to tell.
            serving.waiting().await.ok();
        }
    }
}
