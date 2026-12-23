use datawicket_core::connection::{ConnectionId, TabId};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Area, Store, StoreError,
    column::{Json, Text},
    store::Scope,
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

pub enum TabChange<State> {
    /// Adds the tab or replaces the one with the same id.
    Save(Tab<State>),
    /// Leaves nothing to do when there is no such tab.
    Delete(TabId),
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

    /// Makes all the changes, or none of them when one fails.
    pub async fn apply<State>(&self, changes: Vec<TabChange<State>>) -> Result<(), StoreError>
    where
        State: Serialize + Send + 'static,
    {
        self.store
            .write(&[Area::Tabs], move |scope| {
                changes.into_iter().try_for_each(|change| match change {
                    TabChange::Save(tab) => save(scope, tab),
                    TabChange::Delete(id) => delete(scope, id),
                })
            })
            .await
    }
}

/// A connection that was deleted a moment ago must not cost the tab its text.
fn save<State: Serialize>(scope: &Scope<'_>, tab: Tab<State>) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert or replace into tabs (id, position, connection_id, kind, text, state)
         values (?1, ?2, (select id from connections where id = ?3), ?4, ?5, ?6)",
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
}

fn delete(scope: &Scope<'_>, id: TabId) -> Result<(), StoreError> {
    scope
        .sql
        .execute("delete from tabs where id = ?1", [Text(id)])?;
    Ok(())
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
