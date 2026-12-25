use std::collections::BTreeSet;

use datawicket_core::{
    agent::AgentIdentity,
    connection::{AgentId, Connection, ConnectionId},
    seal::Seal,
};
use rusqlite::{Row, params};
use serde::Serialize;
use time::{Duration, OffsetDateTime};

use crate::{
    Area, Checked, Store, StoreError,
    column::{Json, Text, Timestamp},
    connections::require_as_shown,
    grants::require_ended,
    seal::{one_for_each, require_gone, require_kept},
    store::{Scope, require_row_changed},
};

/// Each write goes to the disk, and an agent can call many times a second.
const USE_NOTED_AFTER: Duration = Duration::hours(1);

#[derive(Clone)]
pub struct Agents {
    pub(crate) store: Store,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: AgentId,
    pub name: String,
    pub identity: AgentIdentity,
    /// Who signed it, in words. Only for the person to read.
    pub signer: Option<String>,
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

impl Agent {
    pub fn was_used_long_before(&self, at: OffsetDateTime) -> bool {
        at - self.last_used_at >= USE_NOTED_AFTER
    }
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

    /// Adds the agent or replaces everything about it, whether or not its seal was good. Ends the
    /// temporary grants of a blocked agent, and those on connections it no longer sees.
    pub async fn save(&self, agent: Agent) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| write_agent(scope, &agent))
            .await
    }

    /// Like [`Self::save`], for an agent that sees these connections and no others. Fails with
    /// [`StoreError::ChangedMeanwhile`] when one of them is not what the person was shown.
    pub async fn let_in(&self, agent: Agent, shown: Vec<Connection>) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                for connection in &shown {
                    require_as_shown(scope, connection)?;
                }
                let connections = shown.iter().map(|it| it.id).collect();
                let agent = Agent {
                    connections,
                    ..agent
                };
                write_agent(scope, &agent)
            })
            .await
    }

    /// Lets an agent see one more connection. Fails when the connection is not what the person was
    /// shown, and like [`Self::hide`].
    pub async fn show(&self, agent: AgentId, shown: Connection) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                require_as_shown(scope, &shown)?;
                let mut agent = let_in_agent(scope, agent)?;
                agent.connections.insert(shown.id);
                write_agent(scope, &agent)
            })
            .await
    }

    /// Fails for an agent that was removed, blocked or changed outside the app, so that nothing
    /// brings it back.
    pub async fn hide(&self, agent: AgentId, connection: ConnectionId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                let mut agent = let_in_agent(scope, agent)?;
                agent.connections.remove(&connection);
                write_agent(scope, &agent)
            })
            .await
    }

    /// Does nothing when it was marked less than an hour before.
    pub async fn mark_used(&self, used: AgentUse) -> Result<(), StoreError> {
        self.store
            .write(&[Area::AgentUse], move |scope| mark_used(scope, used))
            .await
    }

    /// Takes its temporary grants with it.
    pub async fn delete(&self, id: AgentId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                let deleted = scope
                    .sql
                    .execute("delete from agents where id = ?1", [Text(id)])?;
                require_row_changed(deleted)?;
                let left = load_agents(scope)?;
                require_gone(left.iter().map(|row| row.id(|agent| agent.id)), |left| {
                    left == id
                })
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
    // An index in the file can leave rows out.
    let mut statement = scope
        .sql
        .prepare("select * from agents not indexed order by id")?;
    let agents = statement.query_and_then([], |row| {
        Ok(match check_agent(scope, row)? {
            Checked::Trusted(stored) => Checked::Trusted(stored.agent),
            Checked::Tampered(id) => Checked::Tampered(id),
        })
    })?;
    let agents = agents.collect::<Result<_, StoreError>>()?;
    Ok(one_for_each(agents, |agent: &Agent| agent.id))
}

fn check_agent(
    scope: &Scope<'_>,
    row: &Row<'_>,
) -> Result<Checked<StoredAgent, AgentId>, StoreError> {
    let Text(id) = row.get("id")?;
    let connections = connections_of(scope, id)?;
    match connections.and_then(|connections| read_agent(row, connections)) {
        Ok(stored)
            if scope.is_sealed(&content(&stored.agent, &stored.identity), &stored.seal)? =>
        {
            Ok(Checked::Trusted(stored))
        }
        Ok(_) | Err(_) => Ok(Checked::Tampered(id)),
    }
}

/// The inner error is an id that is not one, which only an outside change can cause.
fn connections_of(
    scope: &Scope<'_>,
    agent: AgentId,
) -> Result<rusqlite::Result<BTreeSet<ConnectionId>>, StoreError> {
    let mut statement = scope
        .sql
        .prepare_cached("select connection_id from agent_connections where agent_id = ?1")?;
    let ids: Vec<_> = statement
        .query_map([Text(agent)], |row| Ok(row.get(0)))?
        .collect::<Result<_, _>>()?;
    Ok(ids.into_iter().map(|id| id.map(|Text(id)| id)).collect())
}

fn read_agent(row: &Row<'_>, connections: BTreeSet<ConnectionId>) -> rusqlite::Result<StoredAgent> {
    let Json(identity) = row.get("identity")?;
    Ok(StoredAgent {
        agent: Agent {
            id: row.get::<_, Text<_>>("id")?.0,
            name: row.get("name")?,
            identity,
            signer: row.get("signer")?,
            created_at: row.get::<_, Timestamp>("created_at")?.0,
            last_used_at: row.get::<_, Timestamp>("last_used_at")?.0,
            blocked: row.get("blocked")?,
            connections,
        },
        identity: row.get("identity")?,
        seal: Seal(row.get("seal")?),
    })
}

pub(crate) fn write_agent(scope: &Scope<'_>, agent: &Agent) -> Result<(), StoreError> {
    let identity = serde_json::to_string(&agent.identity)?;
    let written = scope.sql.execute(
        "insert into agents (id, name, identity, signer, created_at, last_used_at, blocked, seal)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         on conflict (id) do update set
             name = excluded.name, identity = excluded.identity, signer = excluded.signer,
             created_at = excluded.created_at, last_used_at = excluded.last_used_at,
             blocked = excluded.blocked, seal = excluded.seal",
        params![
            Text(agent.id),
            agent.name,
            identity,
            agent.signer,
            Timestamp(agent.created_at),
            Timestamp(agent.last_used_at),
            agent.blocked,
            scope.seal(&content(agent, &identity))?,
        ],
    )?;
    // A table changed outside the app can make SQLite skip the row without an error.
    require_row_changed(written)?;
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
    // Otherwise they would count again as soon as the access is given back.
    scope.sql.execute(
        "delete from temporary_grants where agent_id = ?1 and (?2 or connection_id not in
             (select connection_id from agent_connections where agent_id = ?1))",
        params![Text(agent.id), agent.blocked],
    )?;
    require_ended(scope, |grant| {
        let is_seen = agent.connections.contains(&grant.connection);
        grant.agent == agent.id && (agent.blocked || !is_seen)
    })?;
    require_kept(&load_agents(scope)?, agent.clone())
}

fn trusted_agent(scope: &Scope<'_>, id: AgentId) -> Result<StoredAgent, StoreError> {
    let mut statement = scope.sql.prepare("select * from agents where id = ?1")?;
    let checked = statement
        .query_and_then([Text(id)], |row| check_agent(scope, row))?
        .next()
        .ok_or(StoreError::NotFound)??;
    match checked {
        Checked::Trusted(stored) => Ok(stored),
        Checked::Tampered(_) => Err(StoreError::Tampered),
    }
}

fn let_in_agent(scope: &Scope<'_>, id: AgentId) -> Result<Agent, StoreError> {
    let StoredAgent { agent, .. } = trusted_agent(scope, id)?;
    match agent.blocked {
        true => Err(StoreError::NotFound),
        false => Ok(agent),
    }
}

fn mark_used(scope: &Scope<'_>, AgentUse { agent: id, at }: AgentUse) -> Result<(), StoreError> {
    let StoredAgent {
        agent, identity, ..
    } = trusted_agent(scope, id)?;
    // Again, because others may have marked it since the caller looked.
    if !agent.was_used_long_before(at) {
        return Ok(());
    }
    let used = Agent {
        last_used_at: at,
        ..agent
    };
    scope.sql.execute(
        "update agents set last_used_at = ?2, seal = ?3 where id = ?1",
        params![
            Text(id),
            Timestamp(at),
            scope.seal(&content(&used, &identity))?
        ],
    )?;
    Ok(())
}

/// What the seal of an agent covers.
#[derive(Serialize)]
struct Content<'a>(
    &'static str,
    AgentId,
    &'a str,
    &'a str,
    i128,
    i128,
    bool,
    &'a BTreeSet<ConnectionId>,
    // Agents saved before there was a signer were sealed without one.
    #[serde(skip_serializing_if = "Option::is_none")] Option<&'a str>,
);

fn content<'a>(agent: &'a Agent, identity: &'a str) -> Content<'a> {
    Content(
        "agents",
        agent.id,
        &agent.name,
        identity,
        agent.created_at.unix_timestamp_nanos(),
        agent.last_used_at.unix_timestamp_nanos(),
        agent.blocked,
        &agent.connections,
        agent.signer.as_deref(),
    )
}
