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
    /// Where it starts out on that connection. It means nothing on another one.
    pub database: Option<String>,
    pub name: String,
    pub source: String,
    pub updated_at: OffsetDateTime,
}

/// A text that is saved again, and where the tab with it is.
pub struct EditedQuery {
    pub source: String,
    pub connection: Option<ConnectionId>,
    pub database: Option<String>,
    pub updated_at: OffsetDateTime,
}

#[derive(Clone)]
pub struct QueryName {
    pub name: String,
    pub connection: Option<ConnectionId>,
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
                    "select id, connection_id, name, source, updated_at, database from saved_queries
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
                            database: row.get(5)?,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(queries)
            })
            .await
    }

    pub async fn add(&self, query: SavedQuery) -> Result<(), StoreError> {
        self.store
            .write(&[Area::SavedQueries], move |scope| {
                scope.sql.execute(
                    "insert into saved_queries
                         (id, connection_id, name, source, updated_at, database)
                     values (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        Text(query.id),
                        query.connection.map(Text),
                        query.name,
                        query.source,
                        Timestamp(query.updated_at),
                        query.database,
                    ],
                )?;
                Ok(())
            })
            .await
    }

    /// The text stays as it is saved.
    pub async fn rename(&self, id: SavedQueryId, now: QueryName) -> Result<(), StoreError> {
        self.store
            .write(&[Area::SavedQueries], move |scope| {
                let renamed = scope.sql.execute(
                    "update saved_queries set name = ?2, connection_id = ?3 where id = ?1",
                    params![Text(id), now.name, now.connection.map(Text)],
                )?;
                require_row_changed(renamed)
            })
            .await
    }

    /// The name and the connection stay as they are saved. So does the database when the tab is on
    /// another connection.
    pub async fn save_source(
        &self,
        id: SavedQueryId,
        edited: EditedQuery,
    ) -> Result<(), StoreError> {
        self.store
            .write(&[Area::SavedQueries], move |scope| {
                let updated = scope.sql.execute(
                    "update saved_queries set source = ?2, updated_at = ?3,
                         database = iif(connection_id = ?4, ?5, database)
                     where id = ?1",
                    params![
                        Text(id),
                        edited.source,
                        Timestamp(edited.updated_at),
                        edited.connection.map(Text),
                        edited.database,
                    ],
                )?;
                require_row_changed(updated)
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
