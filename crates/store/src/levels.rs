use datawicket_access::Levels;
use datawicket_core::{connection::ConnectionId, seal::Seal};
use rusqlite::{Row, params};
use serde::Serialize;

use crate::{Area, Checked, Connections, StoreError, column::Text, store::Scope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessLevels {
    pub connection: ConnectionId,
    pub levels: Levels,
}

impl Connections {
    /// One entry per connection. A missing row counts as tampered.
    pub async fn load_levels(
        &self,
    ) -> Result<Vec<Checked<AccessLevels, ConnectionId>>, StoreError> {
        self.store.read(load_levels).await
    }

    /// Replaces the row whether or not its seal was good. Ends the temporary grants on the
    /// connection, or a denial would last only until the levels are changed back.
    pub async fn set_levels(&self, levels: AccessLevels) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections, Area::Agents], move |scope| {
                scope.sql.execute(
                    "delete from temporary_grants where connection_id = ?1",
                    [Text(levels.connection)],
                )?;
                write_levels(scope, &levels)
            })
            .await
    }
}

fn load_levels(scope: &Scope<'_>) -> Result<Vec<Checked<AccessLevels, ConnectionId>>, StoreError> {
    let mut statement = scope.sql.prepare(
        "select connections.id, read, change, high, access_levels.seal
         from connections left join access_levels on connection_id = connections.id",
    )?;
    let rows = statement.query_map([], |row| {
        let Text(connection) = row.get(0)?;
        Ok((connection, read_levels(connection, row)))
    })?;
    rows.map(|row| {
        let (connection, stored) = row?;
        match stored {
            Ok((levels, seal)) if scope.is_sealed(&content(&levels), &seal)? => {
                Ok(Checked::Trusted(levels))
            }
            Ok(_) | Err(_) => Ok(Checked::Tampered(connection)),
        }
    })
    .collect()
}

fn read_levels(connection: ConnectionId, row: &Row<'_>) -> rusqlite::Result<(AccessLevels, Seal)> {
    let levels = Levels {
        read: row.get::<_, Text<_>>(1)?.0,
        change: row.get::<_, Text<_>>(2)?.0,
        high: row.get::<_, Text<_>>(3)?.0,
    };
    Ok((AccessLevels { connection, levels }, Seal(row.get(4)?)))
}

pub(crate) fn write_levels(scope: &Scope<'_>, levels: &AccessLevels) -> Result<(), StoreError> {
    let AccessLevels {
        connection,
        levels: Levels { read, change, high },
    } = levels;
    scope.sql.execute(
        "insert or replace into access_levels (connection_id, read, change, high, seal)
         values (?1, ?2, ?3, ?4, ?5)",
        params![
            Text(connection),
            Text(read),
            Text(change),
            Text(high),
            scope.seal(&content(levels))?
        ],
    )?;
    Ok(())
}

fn content(AccessLevels { connection, levels }: &AccessLevels) -> impl Serialize {
    ("access_levels", *connection, *levels)
}
