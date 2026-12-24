use datawicket_access::TemporaryGrant;
use datawicket_core::{
    connection::{AgentId, Connection, ConnectionId},
    operation::Risk,
    seal::Seal,
};
use rusqlite::{Row, params};
use serde::Serialize;
use time::OffsetDateTime;

use crate::{
    Agents, Area, Checked, StoreError,
    agents::trusted_agents,
    column::{Text, Timestamp},
    connections::load_connection,
    store::{Scope, require_row_changed},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantId {
    pub agent: AgentId,
    pub connection: ConnectionId,
}

#[derive(Debug, Clone)]
pub struct NewGrant {
    pub agent: AgentId,
    /// As it was when the person allowed it.
    pub connection: Connection,
    pub up_to: Risk,
    pub until: OffsetDateTime,
}

/// Opening the store deletes all grants, so none outlives a run.
impl Agents {
    pub async fn load_temporary_grants(
        &self,
    ) -> Result<Vec<Checked<TemporaryGrant, GrantId>>, StoreError> {
        self.store.read(load_grants).await
    }

    /// Replaces any grant this agent already has on the connection. Fails with
    /// [`StoreError::NotFound`] when the connection is no longer the same, apart from its place,
    /// and when the agent is blocked or may not see it.
    pub async fn save_temporary_grant(&self, grant: NewGrant) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                require_as_allowed(scope, &grant)?;
                let grant = TemporaryGrant {
                    agent: grant.agent,
                    connection: grant.connection.id,
                    up_to: grant.up_to,
                    until: grant.until,
                };
                write_grant(scope, &grant)
            })
            .await
    }

    pub async fn delete_temporary_grant(&self, id: GrantId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| {
                let deleted = scope.sql.execute(
                    "delete from temporary_grants where agent_id = ?1 and connection_id = ?2",
                    params![Text(id.agent), Text(id.connection)],
                )?;
                require_row_changed(deleted)
            })
            .await
    }

    pub async fn delete_temporary_grants(&self) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], |scope| {
                scope.sql.execute("delete from temporary_grants", [])?;
                Ok(())
            })
            .await
    }
}

fn require_as_allowed(scope: &Scope<'_>, grant: &NewGrant) -> Result<(), StoreError> {
    let saved = load_connection(scope, grant.connection.id)?;
    let agents = trusted_agents(scope)?;
    let has_access = agents.iter().any(|agent| {
        agent.id == grant.agent && !agent.blocked && agent.connections.contains(&saved.id)
    });
    match has_access && saved.is_same_apart_from_its_place(&grant.connection) {
        true => Ok(()),
        false => Err(StoreError::NotFound),
    }
}

fn load_grants(scope: &Scope<'_>) -> Result<Vec<Checked<TemporaryGrant, GrantId>>, StoreError> {
    let mut statement = scope
        .sql
        .prepare("select agent_id, connection_id, up_to, until, seal from temporary_grants")?;
    let rows = statement.query_map([], |row| {
        let (Text(agent), Text(connection)) = (row.get(0)?, row.get(1)?);
        let id = GrantId { agent, connection };
        Ok((id, read_grant(id, row)))
    })?;
    rows.map(|row| {
        let (id, stored) = row?;
        match stored {
            Ok((grant, seal)) if scope.is_sealed(&content(&grant), &seal)? => {
                Ok(Checked::Trusted(grant))
            }
            Ok(_) | Err(_) => Ok(Checked::Tampered(id)),
        }
    })
    .collect()
}

fn read_grant(
    GrantId { agent, connection }: GrantId,
    row: &Row<'_>,
) -> rusqlite::Result<(TemporaryGrant, Seal)> {
    let grant = TemporaryGrant {
        agent,
        connection,
        up_to: row.get::<_, Text<_>>(2)?.0,
        until: row.get::<_, Timestamp>(3)?.0,
    };
    Ok((grant, Seal(row.get(4)?)))
}

fn write_grant(scope: &Scope<'_>, grant: &TemporaryGrant) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert or replace into temporary_grants (agent_id, connection_id, up_to, until, seal)
         values (?1, ?2, ?3, ?4, ?5)",
        params![
            Text(grant.agent),
            Text(grant.connection),
            Text(grant.up_to),
            Timestamp(grant.until),
            scope.seal(&content(grant))?,
        ],
    )?;
    Ok(())
}

fn content(grant: &TemporaryGrant) -> impl Serialize {
    (
        "temporary_grants",
        grant.agent,
        grant.connection,
        grant.up_to,
        grant.until.unix_timestamp_nanos(),
    )
}
