//! What an agent can look up without a query. The engines send only fixed commands for these,
//! which skip the gate, so the check is here.

use std::{collections::BTreeSet, sync::Arc};

use datawicket_access::Levels;
use datawicket_core::{
    catalog::{CatalogObject, ObjectDetail, ObjectRef},
    connection::{AgentId, Connection, ConnectionId},
    engine::{EngineError, Session},
    operation::{Operation, Risk},
};
use tokio::time::{Instant, timeout_at};

use super::{
    AgentClient, Desk,
    client::ANSWERS_WITHIN,
    error::{AgentFailure, BrokerError, Failure},
    requests::{Call, CountedCall},
    standing::{Judgement, trusted},
};
use crate::connections::{Owner, SessionKey};

#[derive(Debug, Clone)]
pub struct ObjectOf {
    pub connection: ConnectionId,
    pub object: ObjectRef,
}

/// Holds everything about the connection. Agents get its name and kind, never its hosts.
#[derive(Debug, Clone)]
pub struct VisibleConnection {
    pub connection: Connection,
    pub levels: Levels,
}

impl AgentClient {
    /// Only those this agent may see.
    pub async fn connections(&self) -> Result<Vec<VisibleConnection>, BrokerError> {
        let desk = &self.desk;
        let deadline = Instant::now() + ANSWERS_WITHIN;
        let active = (&self.caller.identity, Call::Active);
        let _busy = desk.requests.begin_call(active)?;
        let agent = self.agent(deadline).await?;
        desk.note_use(&agent).await?;
        let tree = desk.saved.load_tree().await?;
        let mut visible = vec![];
        for connection in tree.connections.into_iter().filter_map(trusted) {
            let standing = desk.standing(agent.id, connection.id).await?;
            if standing.agent().is_ok() {
                let levels = standing.levels;
                visible.push(VisibleConnection { connection, levels });
            }
        }
        Ok(visible)
    }

    pub async fn catalog(
        &self,
        connection: ConnectionId,
    ) -> Result<Vec<CatalogObject>, BrokerError> {
        let lookup = self.look_up(connection).await?;
        let session = Arc::clone(&lookup.session);
        lookup.answer(session.catalog()).await
    }

    pub async fn describe(&self, of: ObjectOf) -> Result<ObjectDetail, BrokerError> {
        let lookup = self.look_up(of.connection).await?;
        let session = Arc::clone(&lookup.session);
        lookup.answer(session.describe(&of.object)).await
    }

    async fn look_up(&self, connection: ConnectionId) -> Result<Lookup<'_>, BrokerError> {
        let desk = &self.desk;
        let deadline = Instant::now() + ANSWERS_WITHIN;
        let active = (&self.caller.identity, Call::Active);
        let busy = desk.requests.begin_call(active)?;
        let agent = self.agent(deadline).await?;
        desk.note_use(&agent).await?;
        desk.may_read((agent.id, connection)).await?;
        let key = SessionKey {
            connection,
            owner: Owner::Agent(agent.id),
        };
        let opened = timeout_at(deadline, desk.connections.open(key)).await;
        let opened = opened.unwrap_or(Err(EngineError::TimedOut(ANSWERS_WITHIN).into()));
        Ok(Lookup {
            desk,
            agent: agent.id,
            connection,
            session: opened.map_err(|error| AgentFailure::from(Failure::Opening(error)))?,
            deadline,
            _busy: busy,
        })
    }
}

/// An agent that may read a connection, and counts as busy until it has its answer.
struct Lookup<'a> {
    desk: &'a Desk,
    agent: AgentId,
    connection: ConnectionId,
    session: Arc<dyn Session>,
    deadline: Instant,
    _busy: CountedCall<'a>,
}

impl Lookup<'_> {
    async fn answer<T>(
        self,
        asked: impl Future<Output = Result<T, EngineError>>,
    ) -> Result<T, BrokerError> {
        let who = (self.agent, self.connection);
        // Both opening the connection and the answer can take a while.
        self.desk.may_read(who).await?;
        let answer = timeout_at(self.deadline, asked).await;
        self.desk.may_read(who).await?;
        let answer = answer.unwrap_or(Err(EngineError::TimedOut(ANSWERS_WITHIN)));
        Ok(answer.map_err(|error| AgentFailure::from(Failure::before_any_statement(error)))?)
    }
}

impl Desk {
    async fn may_read(
        &self,
        (agent, connection): (AgentId, ConnectionId),
    ) -> Result<(), BrokerError> {
        let standing = self.standing(agent, connection).await?;
        let reading = Operation {
            summary: String::new(),
            source: String::new(),
            risk: Risk::Read,
            objects: vec![],
            traits: BTreeSet::new(),
        };
        match standing.judge(&self.rules, (&reading, self.clock.now())) {
            Judgement::Allow => Ok(()),
            Judgement::Ask(_) => Err(BrokerError::NeedsApproval),
            Judgement::Deny(reason) => Err(BrokerError::Denied(reason)),
        }
    }
}
