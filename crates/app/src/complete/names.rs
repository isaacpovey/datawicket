use std::{collections::HashMap, sync::Arc};

use datawicket_core::{
    catalog::ObjectRef,
    connection::{Connection, ConnectionId},
};
use datawicket_runtime::{ConnectionError, ConnectionState, Connections};
use datawicket_store::{History, StoreError};
use gpui::{AppContext, Context, Entity, EventEmitter, Subscription, Task, WeakEntity};
use thiserror::Error;
use tokio::task::JoinError;

use super::{
    details::{Detail, Details},
    sql::{Catalog, TableDetail, Usage},
};
use crate::{
    bridge::Bridge,
    console::is_same_place,
    palette::{FetchedNames, KnownNames, NotFetched},
    sidebar::person,
};

/// What suggestions are made from.
#[derive(Clone)]
pub struct Suggesting {
    pub known: Entity<KnownNames>,
    pub connections: Connections,
    pub history: History,
    pub bridge: Bridge,
}

/// What can be suggested on each connection that a tab is on.
pub struct SuggestedNames {
    sources: Suggesting,
    /// They are gone with the last tab on their connection.
    open: HashMap<ConnectionId, WeakEntity<Names>>,
}

/// What can be suggested on one connection. Shared by the tabs on it.
pub struct Names {
    connection: Connection,
    sources: Suggesting,
    pub catalog: Arc<Catalog>,
    pub usage: Arc<Usage>,
    pub problem: Option<NamesError>,
    details: Details,
    _reading_catalog: Task<()>,
    _reading_usage: Task<()>,
    _fetched: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// Something ran.
    Usage,
    /// Something ran that may have changed the schema.
    Everything,
}

#[derive(Debug, Error)]
pub enum NamesError {
    #[error("The tables to suggest could not be loaded: {0}")]
    NotFetched(#[from] NotFetched),
    #[error("Your history could not be read for suggestions: {0}")]
    History(#[from] StoreError),
    #[error("Loading the tables to suggest stopped: {0}")]
    Stopped(#[from] JoinError),
}

/// Other names can be suggested now.
pub struct CatalogChanged;

impl EventEmitter<CatalogChanged> for Names {}

impl SuggestedNames {
    pub fn new(sources: Suggesting) -> Self {
        Self {
            sources,
            open: HashMap::new(),
        }
    }

    pub fn on(&mut self, connection: &Connection, cx: &mut Context<Self>) -> Entity<Names> {
        let open = self.open.get(&connection.id).and_then(WeakEntity::upgrade);
        if let Some(names) = open
            && is_same_place(&names.read(cx).connection, connection)
        {
            return names;
        }
        let names = cx.new(|cx| Names::new(connection.clone(), self.sources.clone(), cx));
        self.open.insert(connection.id, names.downgrade());
        names
    }
}

impl Names {
    /// Never opens the connection, because typing should not make anybody sign in.
    fn new(connection: Connection, sources: Suggesting, cx: &mut Context<Self>) -> Self {
        let mut names = Self {
            catalog: Arc::default(),
            usage: Arc::default(),
            problem: None,
            details: Details::default(),
            _reading_catalog: Task::ready(()),
            _reading_usage: Task::ready(()),
            _fetched: cx.subscribe(&sources.known, |names, _, fetched, cx| {
                names.follow(fetched, cx);
            }),
            connection,
            sources,
        };
        // Otherwise they come once it opens.
        let stale = match names.is_open() {
            true => Stale::Everything,
            false => Stale::Usage,
        };
        names.refresh(stale, cx);
        names
    }

    fn is_open(&self) -> bool {
        let state = self.sources.connections.state(person(self.connection.id));
        matches!(*state.borrow(), ConnectionState::Open)
    }

    fn follow(&mut self, fetched: &FetchedNames, cx: &mut Context<Self>) {
        if fetched.connection != self.connection.id {
            return;
        }
        let found = match &fetched.names {
            Ok(found) => Arc::clone(found),
            Err(error) => return self.fail(error.clone().into(), cx),
        };
        let building = async move { Catalog::new(Arc::unwrap_or_clone(found)) };
        let building = self.sources.bridge.run(building);
        self._reading_catalog = cx.spawn(async move |names, cx| {
            let built = building.await;
            let taken = names.update(cx, |names, cx| match built {
                Ok(catalog) => names.take_catalog(catalog, cx),
                Err(error) => names.fail(error.into(), cx),
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
    }

    fn take_catalog(&mut self, catalog: Catalog, cx: &mut Context<Self>) {
        self.catalog = Arc::new(catalog);
        self.details.clear();
        self.problem = None;
        cx.emit(CatalogChanged);
        cx.notify();
    }

    fn fail(&mut self, problem: NamesError, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// Call it after every run, and after a change to the schema from elsewhere.
    pub fn refresh(&mut self, stale: Stale, cx: &mut Context<Self>) {
        if stale == Stale::Everything {
            let known = self.sources.known.read(cx);
            known.fetch_again(self.connection.id);
        }
        let history = self.sources.history.clone();
        let reading = load_usage(history, self.connection.id);
        let reading = self.sources.bridge.run(reading);
        self._reading_usage = cx.spawn(async move |names, cx| {
            let usage = reading.await;
            let taken = names.update(cx, |names, cx| match usage {
                Ok(Ok(usage)) => names.usage = Arc::new(usage),
                Ok(Err(error)) => names.fail(error.into(), cx),
                Err(error) => names.fail(error.into(), cx),
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
    }

    pub fn detail(&self, object: &ObjectRef) -> Option<&Detail> {
        self.details.get(object)
    }

    /// Asks the server the first time, unless the connection is closed.
    pub fn load_detail(&mut self, object: &ObjectRef, cx: &Context<Self>) {
        if self.details.renew(object) || !self.is_open() {
            return;
        }
        let connections = self.sources.connections.clone();
        let asked = (self.connection.id, object.clone());
        let describe = self.sources.bridge.run(load_detail(connections, asked));
        let described = object.clone();
        let loading = cx.spawn(async move |names, cx| {
            let detail = match describe.await {
                Ok(Ok(Some(detail))) => Some(Detail::Known(detail)),
                Ok(Ok(None)) => None,
                Ok(Err(_)) | Err(_) => Some(Detail::Failed),
            };
            let taken = names.update(cx, |names, cx| {
                names.details.finish(&described, detail);
                cx.notify();
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
        self.details
            .insert(object.clone(), Detail::Loading { _work: loading });
    }
}

/// `None` when the connection was closed in the meantime.
async fn load_detail(
    connections: Connections,
    (connection, object): (ConnectionId, ObjectRef),
) -> Result<Option<TableDetail>, ConnectionError> {
    let Some(session) = connections.already_open(person(connection)).await? else {
        return Ok(None);
    };
    let detail = session.describe(&object).await?;
    Ok(Some(TableDetail::new(detail)))
}

async fn load_usage(history: History, connection: ConnectionId) -> Result<Usage, StoreError> {
    let mut usage = Usage::default();
    for source in &history.load_recent_sources(connection).await? {
        usage.add(source);
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::Environment;
    use gpui::TestAppContext;

    use super::*;
    use crate::{complete::sql::tests::shop, test_world::World};

    #[gpui::test]
    fn a_lookup_does_not_open_a_closed_connection(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let connections = world.services(cx).connections;
        let shop = world.connections[0].id;
        world.block_on(connections.open(person(shop))).unwrap();
        // It starts once somebody waits for it.
        let lookup = load_detail(connections.clone(), (shop, shop::table("public.orders")));
        connections.close(person(shop));
        assert!(world.block_on(lookup).unwrap().is_none());
        assert_eq!(*world.database.connects.lock().unwrap(), 1);
    }
}
