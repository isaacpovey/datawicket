use datawicket_core::connection::{ConnectionId, TabId};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Area, Store, StoreError,
    column::{Json, Text},
    store::require_row_changed,
};

#[derive(Clone)]
pub struct Tabs {
    store: Store,
}

/// Stable text id such as `console`, chosen by the app. Stored in the database, so never rename one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabKind(pub String);

#[derive(Clone, PartialEq, Eq)]
pub struct Tab<State> {
    pub id: TabId,
    pub position: i64,
    /// Cleared when the connection is deleted. The text stays.
    pub connection: Option<ConnectionId>,
    pub kind: TabKind,
    pub text: String,
    pub state: State,
}

pub struct SavedTabs<State> {
    /// Sorted by position.
    pub tabs: Vec<Tab<State>>,
    /// Their rows stay as they are.
    pub unreadable: Vec<UnreadableTab>,
}

#[derive(Debug)]
pub struct UnreadableTab {
    /// `None` when the id itself cannot be read.
    pub id: Option<TabId>,
    pub error: StoreError,
}

impl Tabs {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// One row that cannot be read does not hold back the others. A state that cannot be read is
    /// left at its default, because the text matters more.
    pub async fn load<State>(&self) -> Result<SavedTabs<State>, StoreError>
    where
        State: DeserializeOwned + Default + Send + 'static,
    {
        self.store
            .read(|scope| {
                let mut statement = scope.sql.prepare(
                    "select id, position, connection_id, kind, text, state from tabs
                     order by position",
                )?;
                let mut rows = statement.query([])?;
                let mut saved = SavedTabs {
                    tabs: vec![],
                    unreadable: vec![],
                };
                while let Some(row) = rows.next()? {
                    match read(row) {
                        Ok(tab) => saved.tabs.push(tab),
                        Err(error) => saved.unreadable.push(UnreadableTab {
                            id: row.get::<_, Text<_>>(0).ok().map(|Text(id)| id),
                            error: error.into(),
                        }),
                    }
                }
                Ok(saved)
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
                require_row_changed(deleted)
            })
            .await
    }
}

fn read<State: DeserializeOwned + Default>(row: &Row<'_>) -> rusqlite::Result<Tab<State>> {
    Ok(Tab {
        id: row.get::<_, Text<_>>(0)?.0,
        position: row.get(1)?,
        connection: row.get::<_, Option<Text<_>>>(2)?.map(|Text(id)| id),
        kind: row.get::<_, Text<_>>(3)?.0,
        text: row.get(4)?,
        state: row
            .get::<_, Json<_>>(5)
            .map(|Json(state)| state)
            .unwrap_or_default(),
    })
}
