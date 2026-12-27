use std::{collections::HashMap, sync::Arc, time::Duration};

use datawicket_access::{Effect, Levels, TemporaryGrant};
use datawicket_core::{
    connection::{AgentId, Connection, ConnectionId, Environment},
    operation::Risk,
};
use datawicket_runtime::{AgentAccess, Broker, UNTRUSTED_LEVELS};
use datawicket_store::{
    AccessLevels, Agent, Agents, Area, Checked, Connections, GrantId, Store, StoreError,
};
use gpui::{Context, Task};
use time::OffsetDateTime;

use super::words::has_lapsed;
use crate::{
    bridge::Bridge,
    error::AppError,
    store_changes::{SavedPart, follow},
};

/// Everything that decides what agents may do, as it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAccess {
    /// By name, blocked ones too.
    pub agents: Vec<Agent>,
    /// Nothing they say can be trusted, not even their names.
    pub changed_outside: Vec<AgentId>,
    pub levels: HashMap<ConnectionId, SavedLevels>,
    pub grants: Vec<Checked<TemporaryGrant, GrantId>>,
    pub access: AgentAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedLevels {
    Set(Levels),
    /// What the broker uses instead applies.
    ChangedOutside,
}

impl SavedLevels {
    pub fn that_apply(self) -> Levels {
        match self {
            Self::Set(levels) => levels,
            Self::ChangedOutside => UNTRUSTED_LEVELS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantScope {
    Changes,
    ReadsAndChanges,
    WriterChanges,
    WriterReadsAndChanges,
}

impl SavedAccess {
    /// A grant replaces Ask on the writer. The reader still judges each read separately.
    pub fn grant_scope(&self, connection: &Connection) -> Option<GrantScope> {
        let read = self.levels_of(connection.id)?.that_apply().read;
        let reader = match connection.target.saved_reader() {
            Some(id) => Some(self.levels_of(id)?.that_apply().read),
            None => None,
        };
        Some(match (read, reader) {
            (Effect::Ask, None) => GrantScope::ReadsAndChanges,
            (Effect::Allow | Effect::Deny, None) => GrantScope::Changes,
            (Effect::Ask, Some(Effect::Allow)) => GrantScope::WriterReadsAndChanges,
            (Effect::Ask, Some(Effect::Ask | Effect::Deny))
            | (Effect::Allow | Effect::Deny, Some(_)) => GrantScope::WriterChanges,
        })
    }

    pub fn agent(&self, id: AgentId) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    pub fn let_in(&self) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(|agent| !agent.blocked)
    }

    pub fn blocked(&self) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(|agent| agent.blocked)
    }

    /// Agents that can do something without asking to be let in again.
    pub fn connected(&self, now: OffsetDateTime) -> usize {
        self.let_in()
            .filter(|agent| !has_lapsed((agent, now)))
            .count()
    }

    /// How long the temporary access that still counts lasts from now on.
    pub fn grants_last(&self, now: OffsetDateTime) -> impl Iterator<Item = Duration> {
        let trusted = self.grants.iter().filter_map(|grant| match grant {
            Checked::Trusted(grant) => Some(grant),
            Checked::Tampered(_) => None,
        });
        // Fails for one that is over.
        trusted.filter_map(move |grant| Duration::try_from(grant.until - now).ok())
    }

    /// `None` for a connection that was added since this was read.
    pub fn levels_of(&self, connection: ConnectionId) -> Option<SavedLevels> {
        self.levels.get(&connection).copied()
    }
}

/// Reads and changes what is saved about agents. Every change starts from what is saved at that
/// moment, not from what a page shows.
#[derive(Clone)]
pub struct AgentStore {
    agents: Agents,
    connections: Connections,
    broker: Broker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sight {
    Shown,
    Hidden,
}

impl Sight {
    pub fn other(self) -> Self {
        match self {
            Self::Shown => Self::Hidden,
            Self::Hidden => Self::Shown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewLevel {
    pub connection: ConnectionId,
    /// Where the person was shown that it is.
    pub environment: Environment,
    pub risk: Risk,
    pub effect: Effect,
}

impl AgentStore {
    pub fn new(store: &Store, broker: Broker) -> Self {
        Self {
            agents: Agents::new(store.clone()),
            connections: Connections::new(store.clone()),
            broker,
        }
    }

    pub async fn load(&self) -> Result<SavedAccess, StoreError> {
        let (mut agents, mut changed_outside) = (vec![], vec![]);
        for agent in self.agents.load_agents().await? {
            match agent {
                Checked::Trusted(agent) => agents.push(agent),
                Checked::Tampered(id) => changed_outside.push(id),
            }
        }
        agents.sort_by_cached_key(|agent| (agent.name.to_lowercase(), agent.created_at));
        let levels = self.connections.load_levels().await?.into_iter();
        let levels = levels.map(|levels| match levels {
            Checked::Trusted(it) => (it.connection, SavedLevels::Set(it.levels)),
            Checked::Tampered(connection) => (connection, SavedLevels::ChangedOutside),
        });
        Ok(SavedAccess {
            agents,
            changed_outside,
            levels: levels.collect(),
            grants: self.agents.load_temporary_grants().await?,
            access: self.broker.agent_access().await?,
        })
    }

    /// The connection is as the person saw it.
    pub async fn set_sight(
        &self,
        (agent, connection, sight): (AgentId, Connection, Sight),
    ) -> Result<(), StoreError> {
        match sight {
            Sight::Shown => self.agents.show(agent, connection).await,
            Sight::Hidden => self.agents.hide(agent, connection.id).await,
        }
    }

    /// It is asked about again the next time it connects.
    pub async fn forget(&self, agent: AgentId) -> Result<(), StoreError> {
        self.agents.delete(agent).await
    }

    pub async fn end_grant(&self, grant: GrantId) -> Result<(), StoreError> {
        self.agents.delete_temporary_grant(grant).await
    }

    pub async fn set_level(&self, new: NewLevel) -> Result<(), StoreError> {
        let NewLevel {
            connection,
            environment,
            risk,
            effect,
        } = new;
        let levels = self.levels_that_apply(connection).await?;
        let levels = match risk {
            Risk::Read => Levels {
                read: effect,
                ..levels
            },
            Risk::Change => Levels {
                change: effect,
                ..levels
            },
            Risk::High => Levels {
                high: effect,
                ..levels
            },
        };
        let levels = AccessLevels { connection, levels };
        self.connections
            .set_levels_as_shown(levels, environment)
            .await
    }

    pub async fn is_set(&self, level: NewLevel) -> Result<bool, StoreError> {
        let levels = self.levels_that_apply(level.connection).await?;
        Ok(levels.effect(level.risk) == level.effect)
    }

    /// Makes what applies to a connection that was changed outside the app its own again.
    pub async fn set_again(&self, connection: ConnectionId) -> Result<(), StoreError> {
        let levels = self.levels_that_apply(connection).await?;
        let levels = AccessLevels { connection, levels };
        self.connections.set_levels(levels).await
    }

    pub async fn set_access(&self, access: AgentAccess) -> Result<(), StoreError> {
        self.broker.set_agent_access(access).await
    }

    async fn levels_that_apply(&self, connection: ConnectionId) -> Result<Levels, StoreError> {
        let levels = self.load().await?.levels_of(connection);
        Ok(levels.ok_or(StoreError::NotFound)?.that_apply())
    }
}

/// What agents may do. Follows every change to it.
pub struct KnownAgents {
    pub store: AgentStore,
    bridge: Bridge,
    /// The error stands in for what could not be read, so that nobody takes old access for new.
    read: Result<SavedAccess, Arc<StoreError>>,
    /// How often it was read.
    reads: usize,
    _changes: Task<()>,
}

impl KnownAgents {
    pub fn new(
        read: Result<SavedAccess, StoreError>,
        (saved, store, bridge): (AgentStore, &Store, &Bridge),
        cx: &Context<Self>,
    ) -> Self {
        let source = saved.clone();
        let changes = SavedPart {
            areas: &[
                Area::Agents,
                Area::AgentUse,
                Area::Connections,
                Area::Settings,
            ],
            load: move || {
                let source = source.clone();
                async move { Ok(source.load().await) }
            },
            failed: AppError::AgentsNotRead,
        };
        Self {
            store: saved,
            bridge: bridge.clone(),
            read: read.map_err(Arc::new),
            reads: 0,
            _changes: follow(changes, Self::replace, (store, bridge, cx)),
        }
    }

    pub fn read(&self) -> Result<&SavedAccess, &StoreError> {
        self.read.as_ref().map_err(|error| &**error)
    }

    fn replace(&mut self, read: Result<SavedAccess, StoreError>, cx: &mut Context<Self>) {
        self.read = read.map_err(Arc::new);
        self.reads += 1;
        cx.notify();
    }

    /// Unless something newer was read since.
    fn replace_same(
        &mut self,
        (reads, read): (usize, Result<SavedAccess, StoreError>),
        cx: &mut Context<Self>,
    ) {
        if self.reads == reads {
            self.replace(read, cx);
        }
    }

    /// After it could not be read.
    pub fn read_again(&self, cx: &Context<Self>) {
        let (store, reads) = (self.store.clone(), self.reads);
        let reading = self.bridge.run(async move { store.load().await });
        cx.spawn(async move |known, cx| {
            // A panic leaves the error that is there.
            let Ok(read) = reading.await else {
                return;
            };
            let replaced = known.update(cx, |known, cx| known.replace_same((reads, read), cx));
            // The app may be quitting.
            replaced.unwrap_or(());
        })
        .detach();
    }
}
