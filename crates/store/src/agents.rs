use std::collections::{BTreeMap, BTreeSet};

use datawicket_core::{
    agent::AgentIdentity,
    connection::{AgentId, ConnectionId},
    seal::Seal,
};
use rusqlite::{Row, params};
use serde::Serialize;
use time::OffsetDateTime;

use crate::{
    Area, Checked, Store, StoreError,
    column::{Json, Text},
    store::{Scope, found},
};

/// Agents and what they were given.
#[derive(Clone)]
pub struct Agents {
    pub(crate) store: Store,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: AgentId,
    pub name: String,
    pub identity: AgentIdentity,
    pub created_at: OffsetDateTime,
    pub last_used_at: OffsetDateTime,
    pub blocked: bool,
    pub connections: BTreeSet<ConnectionId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentUse {
    pub agent: AgentId,
    pub at: OffsetDateTime,
}

struct StoredAgent {
    agent: Agent,
    /// Sealed as the saved text, so a new field in `AgentIdentity` does not break old seals.
    identity: String,
    seal: Seal,
}

impl Agents {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub async fn load_agents(&self) -> Result<Vec<Checked<Agent, AgentId>>, StoreError> {
        self.store.read(load_agents).await
    }

    /// Adds the agent or replaces everything about it, whether or not its seal was good.
    pub async fn save(&self, agent: Agent) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| write_agent(scope, &agent))
            .await
    }

    pub async fn mark_used(&self, used: AgentUse) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| mark_used(scope, used))
            .await
    }

    /// Takes its temporary grants with it.
    pub async fn delete(&self, id: AgentId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                let deleted = scope
                    .sql
                    .execute("delete from agents where id = ?1", [Text(id)])?;
                found(deleted)
            })
            .await
    }
}

/// Agents whose seal is good. Only these may be sealed again without asking the user.
pub(crate) fn trusted_agents(scope: &Scope<'_>) -> Result<Vec<Agent>, StoreError> {
    let trusted = load_agents(scope)?
        .into_iter()
        .filter_map(|checked| match checked {
            Checked::Trusted(agent) => Some(agent),
            Checked::Tampered(_) => None,
        })
        .collect();
    Ok(trusted)
}

fn load_agents(scope: &Scope<'_>) -> Result<Vec<Checked<Agent, AgentId>>, StoreError> {
    let connections = connections_by_agent(scope)?;
    let mut statement = scope.sql.prepare("select * from agents order by id")?;
    let rows = statement.query_map([], |row| {
        let Text(id) = row.get("id")?;
        let connections = connections.get(&id).cloned().unwrap_or_default();
        Ok((id, read_agent(row, connections)))
    })?;
    rows.map(|row| {
        let (id, stored) = row?;
        match stored {
            Ok(StoredAgent {
                agent,
                identity,
                seal,
            }) if scope.is_sealed(&content(&agent, &identity), &seal)? => {
                Ok(Checked::Trusted(agent))
            }
            Ok(_) | Err(_) => Ok(Checked::Tampered(id)),
        }
    })
    .collect()
}

fn connections_by_agent(
    scope: &Scope<'_>,
) -> Result<BTreeMap<AgentId, BTreeSet<ConnectionId>>, StoreError> {
    let mut statement = scope
        .sql
        .prepare("select agent_id, connection_id from agent_connections")?;
    let rows = statement.query_map([], |row| {
        let (Text(agent), Text(connection)) = (row.get(0)?, row.get(1)?);
        Ok((agent, connection))
    })?;
    let mut by_agent = BTreeMap::<_, BTreeSet<_>>::new();
    for row in rows {
        let (agent, connection) = row?;
        by_agent.entry(agent).or_default().insert(connection);
    }
    Ok(by_agent)
}

fn read_agent(row: &Row<'_>, connections: BTreeSet<ConnectionId>) -> rusqlite::Result<StoredAgent> {
    let Json(identity) = row.get("identity")?;
    Ok(StoredAgent {
        agent: Agent {
            id: row.get::<_, Text<_>>("id")?.0,
            name: row.get("name")?,
            identity,
            created_at: row.get("created_at")?,
            last_used_at: row.get("last_used_at")?,
            blocked: row.get("blocked")?,
            connections,
        },
        identity: row.get("identity")?,
        seal: Seal(row.get("seal")?),
    })
}

pub(crate) fn write_agent(scope: &Scope<'_>, agent: &Agent) -> Result<(), StoreError> {
    let identity = serde_json::to_string(&agent.identity)?;
    scope.sql.execute(
        "insert into agents (id, name, identity, created_at, last_used_at, blocked, seal)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         on conflict (id) do update set
             name = excluded.name, identity = excluded.identity, created_at = excluded.created_at,
             last_used_at = excluded.last_used_at, blocked = excluded.blocked, seal = excluded.seal",
        params![
            Text(agent.id),
            agent.name,
            identity,
            agent.created_at,
            agent.last_used_at,
            agent.blocked,
            scope.seal(&content(agent, &identity))?,
        ],
    )?;
    scope.sql.execute(
        "delete from agent_connections where agent_id = ?1",
        [Text(agent.id)],
    )?;
    let mut statement = scope
        .sql
        .prepare("insert into agent_connections (agent_id, connection_id) values (?1, ?2)")?;
    for connection in &agent.connections {
        statement.execute(params![Text(agent.id), Text(connection)])?;
    }
    Ok(())
}

fn mark_used(scope: &Scope<'_>, AgentUse { agent: id, at }: AgentUse) -> Result<(), StoreError> {
    let stored = load_agents(scope)?
        .into_iter()
        .find(|checked| match checked {
            Checked::Trusted(agent) => agent.id == id,
            Checked::Tampered(tampered) => *tampered == id,
        });
    match stored {
        Some(Checked::Trusted(agent)) => write_agent(
            scope,
            &Agent {
                last_used_at: at,
                ..agent
            },
        ),
        Some(Checked::Tampered(_)) => Err(StoreError::Tampered),
        None => Err(StoreError::NotFound),
    }
}

fn content(agent: &Agent, identity: &str) -> impl Serialize {
    (
        "agents",
        agent.id,
        &agent.name,
        identity,
        agent.created_at.unix_timestamp_nanos(),
        agent.last_used_at.unix_timestamp_nanos(),
        agent.blocked,
        &agent.connections,
    )
}
