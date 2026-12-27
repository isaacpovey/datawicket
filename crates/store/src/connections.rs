use datawicket_access::Levels;
use datawicket_core::{
    connection::{Connection, ConnectionId, Folder, FolderId, Route, SignIn, Target, Tls},
    seal::Seal,
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{
    AccessLevels, Area, Checked, Item, MoveItem, Store, StoreError,
    agents::{trusted_agents, write_agent},
    column::{Json, Text},
    folders::{load_folders, place},
    grants::end_grants_on,
    levels::write_levels,
    seal::one_for_each,
    store::{Scope, require_row_changed},
};

/// Connections, the folders they are in, and what agents may do on each.
#[derive(Clone)]
pub struct Connections {
    pub(crate) store: Store,
}

/// Both lists are sorted by position. Folders and connections in the same folder share one order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionTree {
    pub folders: Vec<Folder>,
    pub connections: Vec<Checked<Connection, ConnectionId>>,
}

#[derive(Serialize, Deserialize)]
struct Spec {
    #[serde(default)]
    read_only: bool,
    target: Target,
    sign_in: SignIn,
    route: Route,
    tls: Tls,
}

struct StoredConnection {
    connection: Connection,
    /// Sealed as the saved text, so a new field in `Spec` does not break old seals.
    spec: String,
    seal: Seal,
}

impl Connections {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub async fn load_tree(&self) -> Result<ConnectionTree, StoreError> {
        self.store
            .read(|scope| {
                Ok(ConnectionTree {
                    folders: load_folders(scope)?,
                    connections: load_connections(scope)?,
                })
            })
            .await
    }

    pub async fn load(&self, id: ConnectionId) -> Result<Connection, StoreError> {
        self.store
            .read(move |scope| load_connection(scope, id))
            .await
    }

    /// The writer and its separately saved reader, if any, from the same verified snapshot.
    pub async fn load_pair(
        &self,
        id: ConnectionId,
    ) -> Result<(Connection, Option<Connection>), StoreError> {
        self.store
            .read(move |scope| {
                let mut rows = load_connections(scope)?;
                let writer = take_connection(&mut rows, id)?;
                let reader = writer
                    .target
                    .saved_reader()
                    .map(|reader| take_connection(&mut rows, reader))
                    .transpose()?;
                Ok((writer, reader))
            })
            .await
    }

    /// Starts with the access levels for its environment.
    pub async fn create(&self, connection: Connection) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| {
                insert_connection(scope, &connection)?;
                place(
                    scope,
                    MoveItem {
                        item: Item::Connection(connection.id),
                        folder: connection.folder,
                        position: connection.position,
                    },
                )?;
                write_levels(
                    scope,
                    &AccessLevels {
                        connection: connection.id,
                        levels: Levels::for_environment(connection.environment),
                    },
                )
            })
            .await
    }

    /// Goes to the end of its folder when that is another one, and keeps its place otherwise.
    /// Leaves its access levels alone. Replaces the rest whether or not its seal was good. Ends the
    /// temporary grants on it, unless only its place changes.
    pub async fn update(&self, connection: Connection) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections, Area::Agents], move |scope| {
                if folder_of(scope, connection.id)? != connection.folder {
                    let to = MoveItem {
                        item: Item::Connection(connection.id),
                        folder: connection.folder,
                        position: i64::MAX,
                    };
                    place(scope, to)?;
                }
                prepare_update(scope, &connection)?;
                update_connection(scope, &connection)
            })
            .await
    }

    pub async fn delete(&self, id: ConnectionId) -> Result<(), StoreError> {
        const CHANGED: &[Area] = &[
            Area::Connections,
            Area::Agents,
            Area::SavedQueries,
            Area::Tabs,
            Area::Catalogs,
        ];
        self.store
            .write(CHANGED, move |scope| delete_connection(scope, id))
            .await
    }
}

fn load_connections(
    scope: &Scope<'_>,
) -> Result<Vec<Checked<Connection, ConnectionId>>, StoreError> {
    // An index in the file can leave rows out.
    let mut statement = scope
        .sql
        .prepare("select * from connections not indexed order by position")?;
    let connections = statement.query_and_then([], |row| check_connection(scope, row))?;
    let connections = connections.collect::<Result<_, StoreError>>()?;
    Ok(one_for_each(connections, id_of))
}

pub(crate) fn load_connection(
    scope: &Scope<'_>,
    id: ConnectionId,
) -> Result<Connection, StoreError> {
    take_connection(&mut load_connections(scope)?, id)
}

fn take_connection(
    rows: &mut Vec<Checked<Connection, ConnectionId>>,
    id: ConnectionId,
) -> Result<Connection, StoreError> {
    let index = rows
        .iter()
        .position(|row| row.id(id_of) == id)
        .ok_or(StoreError::NotFound)?;
    match rows.swap_remove(index) {
        Checked::Trusted(connection) => Ok(connection),
        Checked::Tampered(_) => Err(StoreError::Tampered),
    }
}

/// Where they are in the sidebar can be different.
pub(crate) fn require_as_shown(scope: &Scope<'_>, shown: &[Connection]) -> Result<(), StoreError> {
    let saved = load_connections(scope)?;
    let is_as_shown = |shown: &Connection| {
        saved.iter().any(|row| match row {
            Checked::Trusted(saved) => saved.is_same_apart_from_its_place(shown),
            Checked::Tampered(_) => false,
        })
    };
    let are_as_shown = shown.iter().all(is_as_shown);
    are_as_shown
        .then_some(())
        .ok_or(StoreError::ChangedMeanwhile)
}

fn check_connection(
    scope: &Scope<'_>,
    row: &Row<'_>,
) -> Result<Checked<Connection, ConnectionId>, StoreError> {
    let Text(id) = row.get("id")?;
    match read_connection(row) {
        Ok(StoredConnection {
            connection,
            spec,
            seal,
        }) if scope.is_sealed(&content(&connection, &spec), &seal)? => {
            Ok(Checked::Trusted(connection))
        }
        Ok(_) | Err(_) => Ok(Checked::Tampered(id)),
    }
}

fn read_connection(row: &Row<'_>) -> rusqlite::Result<StoredConnection> {
    let Json(Spec {
        read_only,
        target,
        sign_in,
        route,
        tls,
    }) = row.get("spec")?;
    let connection = Connection {
        id: row.get::<_, Text<_>>("id")?.0,
        folder: row
            .get::<_, Option<Text<_>>>("folder_id")?
            .map(|Text(id)| id),
        position: row.get("position")?,
        name: row.get("name")?,
        engine: row.get::<_, Text<_>>("engine")?.0,
        environment: row.get::<_, Text<_>>("environment")?.0,
        read_only,
        target,
        sign_in,
        route,
        tls,
    };
    Ok(StoredConnection {
        connection,
        spec: row.get("spec")?,
        seal: Seal(row.get("seal")?),
    })
}

fn insert_connection(scope: &Scope<'_>, connection: &Connection) -> Result<(), StoreError> {
    let spec = serde_json::to_string(&Spec::from(connection))?;
    scope.sql.execute(
        "insert into connections (id, position, name, engine, environment, spec, seal)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            Text(connection.id),
            connection.position,
            connection.name,
            Text(&connection.engine),
            Text(connection.environment),
            spec,
            scope.seal(&content(connection, &spec))?,
        ],
    )?;
    Ok(())
}

fn folder_of(scope: &Scope<'_>, id: ConnectionId) -> Result<Option<FolderId>, StoreError> {
    let folder = scope
        .sql
        .query_row(
            "select folder_id from connections where id = ?1",
            [Text(id)],
            |row| row.get::<_, Option<Text<_>>>(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    Ok(folder.map(|Text(id)| id))
}

fn prepare_update(scope: &Scope<'_>, edited: &Connection) -> Result<(), StoreError> {
    let mut rows = load_connections(scope)?;
    let before = match take_connection(&mut rows, edited.id) {
        Ok(saved) => saved,
        // Nobody can tell what was allowed when the old seal is broken.
        Err(StoreError::Tampered) => return end_grants_on(scope, edited.id),
        Err(error) => return Err(error),
    };
    if before.is_same_apart_from_its_place(edited) {
        return Ok(());
    }
    let writers: Vec<_> = rows
        .into_iter()
        .filter_map(|row| match row {
            Checked::Trusted(writer) if writer.loses_reader((&before, edited)) => Some(writer.name),
            Checked::Trusted(_) | Checked::Tampered(_) => None,
        })
        .collect();
    if !writers.is_empty() {
        return Err(StoreError::ReaderConflict { writers });
    }
    end_grants_on(scope, edited.id)
}

fn update_connection(scope: &Scope<'_>, connection: &Connection) -> Result<(), StoreError> {
    let spec = serde_json::to_string(&Spec::from(connection))?;
    let updated = scope.sql.execute(
        "update connections set name = ?2, engine = ?3, environment = ?4, spec = ?5, seal = ?6
         where id = ?1",
        params![
            Text(connection.id),
            connection.name,
            Text(&connection.engine),
            Text(connection.environment),
            spec,
            scope.seal(&content(connection, &spec))?,
        ],
    )?;
    require_row_changed(updated)?;
    match load_connection(scope, connection.id) {
        Ok(saved) if saved.is_same_apart_from_its_place(connection) => Ok(()),
        Ok(_) | Err(StoreError::Tampered) => Err(StoreError::NotKept),
        Err(error) => Err(error),
    }
}

fn id_of(connection: &Connection) -> ConnectionId {
    connection.id
}

/// Deleting the row also takes it from every agent's list, so agents who saw it need a new seal.
fn delete_connection(scope: &Scope<'_>, id: ConnectionId) -> Result<(), StoreError> {
    let agents = trusted_agents(scope)?;
    let deleted = scope
        .sql
        .execute("delete from connections where id = ?1", [Text(id)])?;
    require_row_changed(deleted)?;
    for mut agent in agents {
        if agent.connections.remove(&id) {
            write_agent(scope, &agent)?;
        }
    }
    Ok(())
}

/// Its place in the tree is left out, because moving it does not change what it reaches.
fn content(connection: &Connection, spec: &str) -> impl Serialize {
    (
        "connections",
        connection.id,
        &connection.name,
        &connection.engine,
        connection.environment,
        spec,
    )
}

impl From<&Connection> for Spec {
    fn from(connection: &Connection) -> Self {
        Self {
            read_only: connection.read_only,
            target: connection.target.clone(),
            sign_in: connection.sign_in.clone(),
            route: connection.route.clone(),
            tls: connection.tls.clone(),
        }
    }
}
