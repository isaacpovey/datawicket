use datawicket_core::connection::ConnectionId;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    Area, Store, StoreError,
    column::{Text, Timestamp},
    store::require_row_changed,
};

#[derive(Clone)]
pub struct SavedQueries {
    store: Store,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SavedQueryId(pub Uuid);

impl SavedQueryId {
    pub fn generate() -> Self {
        Self(Uuid::now_v7())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SavedQuery {
    pub id: SavedQueryId,
    /// Cleared when the connection is deleted.
    pub connection: Option<ConnectionId>,
    pub name: String,
    pub source: String,
    pub updated_at: OffsetDateTime,
}

impl SavedQueries {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// Sorted by name.
    pub async fn load(&self) -> Result<Vec<SavedQuery>, StoreError> {
        self.store
            .read(|scope| {
                let mut statement = scope.sql.prepare(
                    "select id, connection_id, name, source, updated_at from saved_queries
                     order by name collate nocase, id",
                )?;
                let queries = statement
                    .query_map([], |row| {
                        Ok(SavedQuery {
                            id: row.get::<_, Text<_>>(0)?.0,
                            connection: row.get::<_, Option<Text<_>>>(1)?.map(|Text(id)| id),
                            name: row.get(2)?,
                            source: row.get(3)?,
                            updated_at: row.get::<_, Timestamp>(4)?.0,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(queries)
            })
            .await
    }

    /// Adds the query or replaces the one with the same id.
    pub async fn save(&self, query: SavedQuery) -> Result<(), StoreError> {
        self.store
            .write(&[Area::SavedQueries], move |scope| {
                scope.sql.execute(
                    "insert or replace into saved_queries
                         (id, connection_id, name, source, updated_at)
                     values (?1, ?2, ?3, ?4, ?5)",
                    params![
                        Text(query.id),
                        query.connection.map(Text),
                        query.name,
                        query.source,
                        Timestamp(query.updated_at),
                    ],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn delete(&self, id: SavedQueryId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::SavedQueries], move |scope| {
                let deleted = scope
                    .sql
                    .execute("delete from saved_queries where id = ?1", [Text(id)])?;
                require_row_changed(deleted)
            })
            .await
    }
}
