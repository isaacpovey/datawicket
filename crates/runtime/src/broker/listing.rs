//! What an agent can look up without a query. The engines send only fixed commands for these,
//! which skip the gate, so the check is here.

use std::{collections::BTreeSet, iter, sync::Arc};

use datawicket_access::Levels;
use datawicket_core::{
    catalog::{CatalogObject, ObjectDetail, ObjectRef},
    connection::{AgentId, Connection, ConnectionId, Folder, FolderId},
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
use crate::connections::{Owner, SessionKey, Settings};

#[derive(Debug, Clone)]
pub struct ObjectOf {
    pub connection: ConnectionId,
    pub object: ObjectRef,
}

/// Holds everything about the connection. Agents get its name and kind, never its hosts.
#[derive(Debug, Clone)]
pub struct VisibleConnection {
    /// The names of the folders it is in, outermost first.
    pub folders: Vec<String>,
    pub connection: Connection,
    pub levels: Levels,
}

#[derive(Debug, Clone)]
pub struct Described {
    pub detail: ObjectDetail,
    /// Where it came from. Nobody changed it before the detail was there.
    pub connection: Connection,
}

impl AgentClient {
    /// Only those this agent may see. What is saved is read once and not for each connection, so
    /// that the time tells little about how many others there are.
    pub async fn connections(
        &self,
        answer_by: Instant,
    ) -> Result<Vec<VisibleConnection>, BrokerError> {
        self.until_the_end(self.visible_connections(answer_by))
            .await
    }

    async fn visible_connections(
        &self,
        answer_by: Instant,
    ) -> Result<Vec<VisibleConnection>, BrokerError> {
        let desk = &self.desk;
        let active = (&self.caller.identity, Call::Active);
        let _busy = desk.requests.begin_call(active)?;
        let agent = self.agent(answer_by).await?;
        desk.note_use(&agent).await?;
        let tree = desk.saved.load_tree().await?;
        let rights = desk.rights(agent.id).await?;
        let connections = tree.connections.into_iter().filter_map(trusted);
        let visible = connections.filter(|connection| rights.visible(connection));
        let visible = visible.map(|connection| VisibleConnection {
            folders: folder_names((&tree.folders, connection.folder)),
            levels: rights.levels(&connection),
            connection,
        });
        Ok(visible.collect())
    }

    pub async fn catalog(
        &self,
        (connection, answer_by): (ConnectionId, Instant),
    ) -> Result<Vec<CatalogObject>, BrokerError> {
        self.until_the_end(async {
            let lookup = self.look_up((connection, answer_by)).await?;
            let session = Arc::clone(&lookup.session);
            let (catalog, _) = lookup.answer(session.catalog()).await?;
            Ok(catalog)
        })
        .await
    }

    pub async fn describe(
        &self,
        (of, answer_by): (ObjectOf, Instant),
    ) -> Result<Described, BrokerError> {
        self.until_the_end(async {
            let lookup = self.look_up((of.connection, answer_by)).await?;
            let session = Arc::clone(&lookup.session);
            let (detail, connection) = lookup.answer(session.describe(&of.object)).await?;
            Ok(Described { detail, connection })
        })
        .await
    }

    async fn look_up(
        &self,
        (connection, deadline): (ConnectionId, Instant),
    ) -> Result<Lookup<'_>, BrokerError> {
        let desk = &self.desk;
        let active = (&self.caller.identity, Call::Active);
        let busy = desk.requests.begin_call(active)?;
        let agent = self.agent(deadline).await?;
        desk.note_use(&agent).await?;
        desk.may_read((agent.id, connection)).await?;
        let key = SessionKey {
            connection,
            owner: Owner::Agent(agent.id),
        };
        let opened = timeout_at(deadline, desk.connections.open_with_settings(key)).await;
        let opened = opened.unwrap_or(Err(EngineError::TimedOut(ANSWERS_WITHIN).into()));
        let opened = opened.map_err(|error| self.hears(Failure::Opening(error)));
        let (session, settings) = opened?;
        Ok(Lookup {
            client: self,
            agent: agent.id,
            settings,
            session,
            deadline,
            _busy: busy,
        })
    }
}

/// An agent that may read a connection, and counts as busy until it has its answer.
struct Lookup<'a> {
    client: &'a AgentClient,
    agent: AgentId,
    /// As it was when the session was opened.
    settings: Settings,
    session: Arc<dyn Session>,
    deadline: Instant,
    _busy: CountedCall<'a>,
}

impl Lookup<'_> {
    /// With the connection that it is about, which was the same all the time.
    async fn answer<T>(
        self,
        asked: impl Future<Output = Result<T, EngineError>>,
    ) -> Result<(T, Connection), BrokerError> {
        let desk = &self.client.desk;
        let who = (self.agent, self.settings.writer.id);
        // Both opening the connection and the answer can take a while.
        desk.may_read(who).await?;
        let answer = timeout_at(self.deadline, asked).await;
        desk.may_read(who).await?;
        desk.still_same(&self.settings.writer)
            .await
            .map_err(AgentFailure::from)?;
        if let Some(reader) = self.settings.saved_reader() {
            desk.still_same(reader).await.map_err(AgentFailure::from)?;
        }
        let answer = answer.unwrap_or(Err(EngineError::TimedOut(ANSWERS_WITHIN)));
        let failure = |error| self.client.hears(Failure::before_any_statement(error));
        Ok((answer.map_err(failure)?, self.settings.writer))
    }
}

fn folder_names((folders, innermost): (&[Folder], Option<FolderId>)) -> Vec<String> {
    let find = |id: Option<FolderId>| folders.iter().find(|folder| Some(folder.id) == id);
    let path = iter::successors(find(innermost), |folder| find(folder.parent));
    // Without an end, folders that were put inside each other outside the app would go on forever.
    let path = path.take(folders.len());
    let mut names: Vec<_> = path.map(|folder| folder.name.clone()).collect();
    names.reverse();
    names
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
