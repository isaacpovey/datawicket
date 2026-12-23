use datawicket_access::Levels;
use datawicket_core::connection::{Connection, ConnectionId, Folder, Route, SignIn, Target, Tls};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{
    AccessLevels, Area, Item, MoveItem, Store, StoreError,
    agents::{trusted_agents, write_agent},
    column::{Json, Text},
    folders::{load_folders, place},
    levels::write_levels,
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
    pub connections: Vec<Connection>,
}

#[derive(Serialize, Deserialize)]
struct Spec {
    target: Target,
    sign_in: SignIn,
    route: Route,
    tls: Tls,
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
            .read(move |scope| {
                scope
                    .sql
                    .query_row(
                        "select * from connections where id = ?1",
                        [Text(id)],
                        read_connection,
                    )
                    .optional()?
                    .ok_or(StoreError::NotFound)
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

    /// Leaves its place in the tree and its access levels alone.
    pub async fn update(&self, connection: Connection) -> Result<(), StoreError> {
        self.store
            .write(&[Area::Connections], move |scope| {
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

fn load_connections(scope: &Scope<'_>) -> Result<Vec<Connection>, StoreError> {
    let mut statement = scope
        .sql
        .prepare("select * from connections order by position")?;
    let connections = statement
        .query_map([], read_connection)?
        .collect::<Result<_, _>>()?;
    Ok(connections)
}

fn read_connection(row: &Row<'_>) -> rusqlite::Result<Connection> {
    let Json(Spec {
        target,
        sign_in,
        route,
        tls,
    }) = row.get("spec")?;
    Ok(Connection {
        id: row.get::<_, Text<_>>("id")?.0,
        folder: row
            .get::<_, Option<Text<_>>>("folder_id")?
            .map(|Text(id)| id),
        position: row.get("position")?,
        name: row.get("name")?,
        engine: row.get::<_, Text<_>>("engine")?.0,
        environment: row.get::<_, Text<_>>("environment")?.0,
        target,
        sign_in,
        route,
        tls,
    })
}

fn insert_connection(scope: &Scope<'_>, connection: &Connection) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert into connections (id, position, name, engine, environment, spec)
         values (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Text(connection.id),
            connection.position,
            connection.name,
            Text(&connection.engine),
            Text(connection.environment),
            Json(Spec::from(connection)),
        ],
    )?;
    Ok(())
}

fn update_connection(scope: &Scope<'_>, connection: &Connection) -> Result<(), StoreError> {
    let updated = scope.sql.execute(
        "update connections set name = ?2, engine = ?3, environment = ?4, spec = ?5 where id = ?1",
        params![
            Text(connection.id),
            connection.name,
            Text(&connection.engine),
            Text(connection.environment),
            Json(Spec::from(connection)),
        ],
    )?;
    require_row_changed(updated)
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

impl From<&Connection> for Spec {
    fn from(connection: &Connection) -> Self {
        Self {
            target: connection.target.clone(),
            sign_in: connection.sign_in.clone(),
            route: connection.route.clone(),
            tls: connection.tls.clone(),
        }
    }
}
