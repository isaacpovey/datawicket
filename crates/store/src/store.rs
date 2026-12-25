use std::{
    fs::{OpenOptions, Permissions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use datawicket_core::seal::Sealer;
use rusqlite::{Connection, Transaction, TransactionBehavior, config::DbConfig};
use tokio::{sync::broadcast, task::spawn_blocking};

use crate::{
    StoreError,
    definitions::Definitions,
    migrations::{MIGRATIONS, migrate},
};

const OWNER_ONLY: u32 = 0o600;
const CHANGES_KEPT: usize = 64;

/// What to load again after a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// Folders and access levels too.
    Connections,
    /// Temporary grants too.
    Agents,
    /// Only when an agent was last used, which says nothing about what it may do.
    AgentUse,
    /// Approvals too.
    History,
    SavedQueries,
    Tabs,
    Catalogs,
    Settings,
}

pub struct OpenStore {
    /// The folder it is in must exist.
    pub path: PathBuf,
    pub sealer: Arc<dyn Sealer>,
}

#[derive(Clone)]
pub struct Store {
    shared: Arc<Shared>,
}

struct Shared {
    connection: Mutex<Connection>,
    definitions: Definitions,
    sealer: Arc<dyn Sealer>,
    changes: broadcast::Sender<Area>,
}

pub(crate) struct Scope<'a> {
    pub sql: Transaction<'a>,
    pub sealer: &'a dyn Sealer,
}

impl Store {
    pub async fn open(OpenStore { path, sealer }: OpenStore) -> Result<Self, StoreError> {
        let (connection, definitions) = spawn_blocking(move || {
            let definitions = Definitions::of_a_new_file()?;
            open_file((&path, &definitions)).map(|connection| (connection, definitions))
        })
        .await??;
        Ok(Self {
            shared: Arc::new(Shared {
                connection: Mutex::new(connection),
                definitions,
                sealer,
                changes: broadcast::Sender::new(CHANGES_KEPT),
            }),
        })
    }

    pub fn changes(&self) -> broadcast::Receiver<Area> {
        self.shared.changes.subscribe()
    }

    pub(crate) async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Scope<'_>) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let shared = Arc::clone(&self.shared);
        spawn_blocking(move || shared.transact(work)).await?
    }

    pub(crate) async fn write<T: Send + 'static>(
        &self,
        changed: &'static [Area],
        work: impl FnOnce(&Scope<'_>) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let shared = Arc::clone(&self.shared);
        // Announced on the blocking thread, because the write finishes even if the caller stops waiting.
        spawn_blocking(move || {
            let written = shared.transact(work)?;
            for area in changed {
                // Fails only when nobody is listening.
                shared.changes.send(*area).ok();
            }
            Ok(written)
        })
        .await?
    }
}

impl Shared {
    fn transact<T>(
        &self,
        work: impl FnOnce(&Scope<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        // A panic drops its transaction, which rolls back, so the connection is still sound.
        let mut connection = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let scope = Scope {
            sql: begin((&mut connection, &self.definitions))?,
            sealer: self.sealer.as_ref(),
        };
        let finished = work(&scope)?;
        scope.sql.commit()?;
        Ok(finished)
    }
}

/// Every transaction starts here, so that none uses tables that were changed outside the app.
fn begin<'a>(
    (connection, definitions): (&'a mut Connection, &Definitions),
) -> Result<Transaction<'a>, StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    definitions.require_in(&transaction)?;
    Ok(transaction)
}

fn open_file((path, definitions): (&Path, &Definitions)) -> Result<Connection, StoreError> {
    restrict_to_owner(path)?;
    let mut connection = Connection::open(path)?;
    // Whoever can write the file could add one that puts back the row of an agent that was removed.
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    connection.pragma_update(None, "journal_mode", "wal")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut connection, MIGRATIONS)?;
    // Temporary grants end when the app quits, and after a crash this is the first chance to end them.
    let transaction = begin((&mut connection, definitions))?;
    transaction.execute("delete from temporary_grants", [])?;
    let left = "select exists (select 1 from temporary_grants not indexed)";
    if transaction.query_row(left, [], |row| row.get(0))? {
        return Err(StoreError::NotKept);
    }
    transaction.commit()?;
    Ok(connection)
}

/// SQLite gives its extra files the same mode as this one, so it must be set before SQLite opens it.
fn restrict_to_owner(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(OWNER_ONLY)
        .open(path)?
        .set_permissions(Permissions::from_mode(OWNER_ONLY))
}

pub(crate) fn require_row_changed(changed_rows: usize) -> Result<(), StoreError> {
    match changed_rows {
        0 => Err(StoreError::NotFound),
        _ => Ok(()),
    }
}
