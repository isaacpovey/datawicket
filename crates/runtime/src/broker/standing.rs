use std::sync::Arc;

use datawicket_access::{Access, Decision, Effect, Levels, Reason, Request, TemporaryGrant};
use datawicket_core::{
    agent::AgentIdentity,
    connection::{AgentId, Connection, ConnectionId},
    operation::Operation,
};
use datawicket_store::{
    AccessLevels, Agent, AgentUse, Area, Checked, Setting, SettingKey, StoreError,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};

use super::{Desk, error::Failure, outcome::DenyReason, question::StoredRequest};

const AGENT_ACCESS: SettingKey = SettingKey("agent_access");
const VERIFIED_LASTS: Duration = Duration::days(90);
const UNVERIFIED_LASTS: Duration = Duration::days(30);

/// For a connection whose levels are missing or were changed outside the app.
pub const UNTRUSTED_LEVELS: Levels = Levels {
    read: Effect::Ask,
    change: Effect::Ask,
    high: Effect::Deny,
};

/// The switch for all agents together. It outlives a restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAccess {
    On,
    Paused,
}

/// Everything saved that decides about one agent on one connection.
pub(super) struct Standing {
    rights: Rights,
    connection: ConnectionId,
    reader: Option<ConnectionId>,
    levels: Levels,
    grants: Vec<TemporaryGrant>,
}

/// What is saved about one agent and all connections.
pub(super) struct Rights {
    access: AgentAccess,
    agent: Option<Agent>,
    levels: Vec<AccessLevels>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Judgement {
    Allow,
    Ask(Reason),
    Deny(DenyReason),
}

impl Desk {
    pub(super) async fn agent_access(&self) -> Result<AgentAccess, StoreError> {
        let saved = self.settings.load(AGENT_ACCESS).await?;
        Ok(saved.unwrap_or(AgentAccess::On))
    }

    pub(super) async fn set_agent_access(
        self: Arc<Self>,
        access: AgentAccess,
    ) -> Result<(), StoreError> {
        let setting = Setting {
            key: AGENT_ACCESS,
            value: access,
        };
        match access {
            AgentAccess::On => {
                // An answer that was being saved can have left one after the pause.
                self.agents.delete_temporary_grants().await?;
                self.settings.save(setting).await
            }
            AgentAccess::Paused => {
                // Even if the pause is not saved, what is open now has to end.
                let saved = self.settings.save(setting).await;
                self.consents.pause(self.clock.now());
                let ended = self.agents.delete_temporary_grants().await;
                saved.and(ended)
            }
        }
    }

    pub(super) async fn trusted_agents(&self) -> Result<Vec<Agent>, StoreError> {
        Ok(self
            .agents
            .load_agents()
            .await?
            .into_iter()
            .filter_map(trusted)
            .collect())
    }

    pub(super) async fn note_use(&self, agent: &Agent) -> Result<(), StoreError> {
        let at = self.clock.now();
        if !agent.was_used_long_before(at) {
            return Ok(());
        }
        let agent_use = AgentUse {
            agent: agent.id,
            at,
        };
        self.agents.mark_used(agent_use).await
    }

    /// What decides about a request at this moment. Every look at one goes through here, because
    /// it holds only for the connection as it was when the agent asked.
    pub(super) async fn current(&self, request: &StoredRequest) -> Result<Standing, Failure> {
        let rights = self.rights(request.agent).await?;
        let policy = rights.policy(&request.connection);
        let standing = self
            .for_pair(rights, (request.connection.id, policy))
            .await?;
        if standing.agent().is_ok() {
            self.still_same_pair(request).await?;
        }
        Ok(standing)
    }

    pub(super) async fn still_same_pair(&self, request: &StoredRequest) -> Result<(), Failure> {
        self.still_same(&request.connection).await?;
        if let Some(reader) = &request.reader {
            self.still_same(reader).await?;
        }
        Ok(())
    }

    pub(super) async fn still_same(&self, before: &Connection) -> Result<(), Failure> {
        let now = self.saved_connection(before.id).await?;
        match now.is_same_apart_from_its_place(before) {
            true => Ok(()),
            false => Err(Failure::ConnectionChanged),
        }
    }

    pub(super) async fn saved_connection(&self, id: ConnectionId) -> Result<Connection, Failure> {
        match self.saved.load(id).await {
            Ok(saved) => Ok(saved),
            Err(StoreError::NotFound | StoreError::Tampered) => Err(Failure::ConnectionChanged),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn standing(
        &self,
        agent: AgentId,
        connection: ConnectionId,
    ) -> Result<Standing, StoreError> {
        let rights = self.rights(agent).await?;
        let policy = if rights.agent(connection).is_ok() {
            rights.policy(&self.saved.load(connection).await?)
        } else {
            (UNTRUSTED_LEVELS, None)
        };
        self.for_pair(rights, (connection, policy)).await
    }

    async fn for_pair(
        &self,
        rights: Rights,
        (connection, (levels, reader)): (ConnectionId, (Levels, Option<ConnectionId>)),
    ) -> Result<Standing, StoreError> {
        let grants = self.agents.load_temporary_grants().await?;
        Ok(Standing {
            rights,
            connection,
            levels,
            reader,
            grants: grants.into_iter().filter_map(trusted).collect(),
        })
    }

    pub(super) async fn rights(&self, agent: AgentId) -> Result<Rights, StoreError> {
        let agents = self.trusted_agents().await?;
        let levels = self.saved.load_levels().await?;
        Ok(Rights {
            access: self.agent_access().await?,
            agent: agents.into_iter().find(|saved| saved.id == agent),
            levels: levels.into_iter().filter_map(trusted).collect(),
        })
    }
}

pub(super) fn trusted<T, Id>(checked: Checked<T, Id>) -> Option<T> {
    match checked {
        Checked::Trusted(row) => Some(row),
        Checked::Tampered(_) => None,
    }
}

impl Rights {
    /// The agent, if it may see the connection at all.
    pub(super) fn agent(&self, connection: ConnectionId) -> Result<&Agent, DenyReason> {
        let agent = match (self.access, &self.agent) {
            (AgentAccess::Paused, _) => return Err(DenyReason::Paused),
            (AgentAccess::On, None) => return Err(DenyReason::AgentRemoved),
            (AgentAccess::On, Some(agent)) => agent,
        };
        if agent.blocked {
            return Err(DenyReason::AgentBlocked);
        }
        if !agent.connections.contains(&connection) {
            return Err(DenyReason::Rule(Reason::ConnectionHidden));
        }
        Ok(agent)
    }

    pub(super) fn visible(&self, connection: &Connection) -> bool {
        self.agent(connection.id).is_ok()
            && connection
                .target
                .saved_reader()
                .is_none_or(|id| self.agent(id).is_ok())
    }

    fn policy(&self, connection: &Connection) -> (Levels, Option<ConnectionId>) {
        (
            self.level_of(connection.id).on(connection),
            connection.target.saved_reader(),
        )
    }

    pub(super) fn levels(&self, connection: &Connection) -> Levels {
        let (mut levels, reader) = self.policy(connection);
        if let Some(id) = reader {
            levels.read = levels.read.max(self.level_of(id).read);
        }
        levels
    }

    fn level_of(&self, connection: ConnectionId) -> Levels {
        let mut levels = self.levels.iter();
        let levels = levels.find(|levels| levels.connection == connection);
        levels.map_or(UNTRUSTED_LEVELS, |saved| saved.levels)
    }
}

impl Standing {
    /// The agent, if it may see the connection at all.
    pub(super) fn agent(&self) -> Result<&Agent, DenyReason> {
        let agent = self.rights.agent(self.connection)?;
        if let Some(reader) = self.reader {
            self.rights.agent(reader)?;
        }
        Ok(agent)
    }

    pub(super) fn judge(
        &self,
        rules: &Access,
        (operation, now): (&Operation, OffsetDateTime),
    ) -> Judgement {
        let agent = match self.agent() {
            Ok(agent) => agent,
            Err(reason) => return Judgement::Deny(reason),
        };
        let mut decision = rules.decide(&Request {
            agent: agent.id,
            visible: &agent.connections,
            connection: self.connection,
            levels: self.levels,
            grants: &self.grants,
            operation,
            now,
        });
        if let Some(reader) = self.reader
            && operation.risk == datawicket_core::operation::Risk::Read
        {
            let read = rules.decide(&Request {
                agent: agent.id,
                visible: &agent.connections,
                connection: reader,
                levels: self.rights.level_of(reader),
                grants: &self.grants,
                operation,
                now,
            });
            if read.effect > decision.effect {
                decision = read;
            }
        }
        let Decision { effect, reason } = decision;
        match effect {
            Effect::Allow => Judgement::Allow,
            Effect::Ask => Judgement::Ask(reason),
            Effect::Deny => Judgement::Deny(DenyReason::Rule(reason)),
        }
    }

    /// The strictest answer applies to all of them. Among equals, the riskiest operation says why.
    pub(super) fn judge_all<'a>(
        &self,
        rules: &Access,
        (operations, now): (impl IntoIterator<Item = &'a Operation>, OffsetDateTime),
    ) -> Judgement {
        if let Err(reason) = self.agent() {
            return Judgement::Deny(reason);
        }
        let judged = operations
            .into_iter()
            .map(|operation| (self.judge(rules, (operation, now)), operation.risk));
        judged
            .max_by_key(|(judgement, risk)| (judgement.strictness(), *risk))
            .map_or(Judgement::Allow, |(judgement, _)| judgement)
    }
}

impl Judgement {
    fn strictness(self) -> Effect {
        match self {
            Self::Allow => Effect::Allow,
            Self::Ask(_) => Effect::Ask,
            Self::Deny(_) => Effect::Deny,
        }
    }
}

/// The saved agent that a caller is, unless it was away for too long.
pub(super) fn find_agent<'a>(
    agents: &'a [Agent],
    (identity, now): (&AgentIdentity, OffsetDateTime),
) -> Option<&'a Agent> {
    let same = agents.iter().filter(|agent| agent.identity == *identity);
    // A block counts even if the same agent was also saved another time.
    same.max_by_key(|agent| (agent.blocked, agent.last_used_at))
        .filter(|agent| agent.blocked || now - agent.last_used_at < access_lasts(identity))
}

/// How long an agent keeps its access without using it.
pub fn access_lasts(identity: &AgentIdentity) -> Duration {
    match identity {
        AgentIdentity::Verified { .. } => VERIFIED_LASTS,
        AgentIdentity::Unverified { .. } => UNVERIFIED_LASTS,
    }
}

fn decides_access(area: Area) -> bool {
    match area {
        Area::Agents | Area::Connections | Area::Settings => true,
        Area::AgentUse | Area::History | Area::SavedQueries | Area::Tabs | Area::Catalogs => false,
    }
}

/// Resolves when something was saved that a [`Standing`] or a connection is read from.
pub(super) async fn access_changed(changes: &mut Receiver<Area>) {
    announced((changes, decides_access)).await;
}

pub(super) async fn announced<T: Clone>(
    (changes, is_meant): (&mut Receiver<T>, impl Fn(T) -> bool),
) {
    loop {
        match changes.recv().await {
            Ok(change) if !is_meant(change.clone()) => {}
            // Having missed some changes means this one may be among them.
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

/// The same for what was announced already.
pub(super) fn has_changed(changes: &mut Receiver<Area>) -> bool {
    loop {
        match changes.try_recv() {
            Ok(area) if !decides_access(area) => {}
            Ok(_) | Err(TryRecvError::Lagged(_)) => return true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => return false,
        }
    }
}
