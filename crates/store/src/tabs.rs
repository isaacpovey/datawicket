use datawicket_core::connection::{ConnectionId, TabId};
use rusqlite::params;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Area, Store, StoreError,
    column::{Json, Text},
    store::found,
};

#[derive(Clone)]
pub struct Tabs {
    store: Store,
}

/// Stable text id such as `console`, chosen by the app. Stored in the database, so never rename one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabKind(pub String);

/// `State` is the app's own type for what else to restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab<State> {
    pub id: TabId,
    pub position: i64,
    /// Cleared when the connection is deleted. The text stays.
    pub connection: Option<ConnectionId>,
    pub kind: TabKind,
    pub text: String,
    pub state: State,
}

impl Tabs {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// Sorted by position.
    pub async fn load<State>(&self) -> Result<Vec<Tab<State>>, StoreError>
    where
        State: DeserializeOwned + Send + 'static,
    {
        self.store
            .read(|scope| {
                let mut statement = scope.sql.prepare(
                    "select id, position, connection_id, kind, text, state from tabs
                     order by position",
                )?;
                let tabs = statement
                    .query_map([], |row| {
                        Ok(Tab {
                            id: row.get::<_, Text<_>>(0)?.0,
                            position: row.get(1)?,
                            connection: row.get::<_, Option<Text<_>>>(2)?.map(|Text(id)| id),
                            kind: row.get::<_, Text<_>>(3)?.0,
                            text: row.get(4)?,
                            state: row.get::<_, Json<_>>(5)?.0,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(tabs)
            })
            .await
    }

    /// Adds the tab or replaces the one with the same id.
    pub async fn save<State>(&self, tab: Tab<State>) -> Result<(), StoreError>
    where
        State: Serialize + Send + 'static,
    {
        self.store
            .write(&[Area::Tabs], move |scope| {
                scope.sql.execute(
                    "insert or replace into tabs (id, position, connection_id, kind, text, state)
                     values (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        Text(tab.id),
                        tab.position,
                        tab.connection.map(Text),
                        Text(tab.kind),
                        tab.text,
                        Json(tab.state),
                    ],
                )?;
                Ok(())
            })
            .await
    }

    pub async fn delete(&self, id: TabId) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Tabs], move |scope| {
                let deleted = scope
                    .sql
                    .execute("delete from tabs where id = ?1", [Text(id)])?;
                found(deleted)
            })
            .await
    }
}
