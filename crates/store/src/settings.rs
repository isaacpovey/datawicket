use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::{Area, Store, StoreError, column::Json};

#[derive(Clone)]
pub struct Settings {
    store: Store,
}

/// Stored in the database, so never rename one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingKey(pub &'static str);

#[derive(Clone, PartialEq, Eq)]
pub struct Setting<T> {
    pub key: SettingKey,
    pub value: T,
}

impl Settings {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// `None` until it is first set.
    pub async fn load<T>(&self, SettingKey(key): SettingKey) -> Result<Option<T>, StoreError>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.store
            .read(move |scope| {
                let value = scope
                    .sql
                    .query_row("select value from settings where key = ?1", [key], |row| {
                        row.get(0)
                    })
                    .optional()?;
                Ok(value.map(|Json(value)| value))
            })
            .await
    }

    pub async fn save<T>(&self, setting: Setting<T>) -> Result<(), StoreError>
    where
        T: Serialize + Send + 'static,
    {
        self.store
            .write(&[Area::Settings], move |scope| {
                let key = setting.key.0;
                let value = serde_json::to_string(&setting.value)?;
                scope.sql.execute(
                    "insert or replace into settings (key, value) values (?1, ?2)",
                    params![key, value],
                )?;
                // In the way that `load` reads it, because a file that was changed outside the app
                // can keep the old row, also the one that pauses all agents.
                let kept: String = scope.sql.query_row(
                    "select value from settings where key = ?1",
                    [key],
                    |row| row.get(0),
                )?;
                (kept == value).then_some(()).ok_or(StoreError::NotKept)
            })
            .await
    }
}
