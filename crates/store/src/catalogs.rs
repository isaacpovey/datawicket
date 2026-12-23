use datawicket_core::{catalog::ObjectRef, connection::ConnectionId};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    Area, Store, StoreError,
    column::{Json, Text, Timestamp},
};

/// The last known names in each database, to search without connecting.
#[derive(Clone)]
pub struct Catalogs {
    store: Store,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub connection: ConnectionId,
    pub objects: Vec<SavedObject>,
    pub fetched_at: OffsetDateTime,
}

/// Names and types only. Core's `Field` also holds example values, which must not reach the disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedObject {
    pub object: ObjectRef,
    pub fields: Vec<SavedField>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedField {
    pub path: Vec<String>,
    pub types: Vec<String>,
}

impl Catalogs {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub async fn load(&self) -> Result<Vec<Catalog>, StoreError> {
        self.store
            .read(|scope| {
                let mut statement = scope
                    .sql
                    .prepare("select connection_id, objects, fetched_at from catalogs")?;
                let catalogs = statement
                    .query_map([], |row| {
                        Ok(Catalog {
                            connection: row.get::<_, Text<_>>(0)?.0,
                            objects: row.get::<_, Json<_>>(1)?.0,
                            fetched_at: row.get::<_, Timestamp>(2)?.0,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(catalogs)
            })
            .await
    }

    /// Replaces the connection's last catalog.
    pub async fn save(&self, catalog: Catalog) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Catalogs], move |scope| {
                scope.sql.execute(
                    "insert or replace into catalogs (connection_id, objects, fetched_at)
                     values (?1, ?2, ?3)",
                    params![
                        Text(catalog.connection),
                        Json(catalog.objects),
                        Timestamp(catalog.fetched_at)
                    ],
                )?;
                Ok(())
            })
            .await
    }
}
