use datawicket_access::TemporaryGrant;
use datawicket_core::{
    connection::{AgentId, ConnectionId},
    seal::Seal,
};
use rusqlite::{Row, params};
use serde::Serialize;

use crate::{
    Agents, Area, Checked, StoreError,
    column::{Text, Timestamp},
    store::{Scope, require_row_changed},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantId {
    pub agent: AgentId,
    pub connection: ConnectionId,
}

/// Opening the store deletes all grants, so none outlives a run.
impl Agents {
    pub async fn load_temporary_grants(
        &self,
    ) -> Result<Vec<Checked<TemporaryGrant, GrantId>>, StoreError> {
        self.store.read(load_grants).await
    }

    /// Replaces any grant this agent already has on the connection.
    pub async fn save_temporary_grant(&self, grant: TemporaryGrant) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Agents], move |scope| write_grant(scope, &grant))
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
