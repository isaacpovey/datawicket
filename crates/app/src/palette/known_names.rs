use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use datawicket_core::{
    catalog::{CompletionData, CompletionObject},
    connection::{Connection, ConnectionId},
};
use datawicket_runtime::{ConnectionError, ConnectionState, Connections};
use datawicket_store::{Catalog, Catalogs, SavedField, SavedObject};
use gpui::{Context, Entity, EventEmitter, Subscription, Task};
use thiserror::Error;
use time::OffsetDateTime;
use tokio::{
    sync::{Notify, Semaphore, mpsc, watch},
    time::timeout,
};

use super::names::Names;
use crate::{
    alert::{self, Afterwards},
    bridge::Bridge,
    error::AppError,
    services::{KnownConnection, KnownConnections},
    sidebar::person,
};

const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Of names, for one connection. A server can have as many as it likes.
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// The names in every connection as they were when it was last open, so that they can be searched
/// without connecting.
pub struct KnownNames {
    /// `None` while the main window is closed. Only its search uses them, and they can take hundreds
    /// of megabytes.
    names: Option<BTreeMap<ConnectionId, Arc<Names>>>,
    follows: BTreeMap<ConnectionId, Followed>,
    source: NameSource,
    _known: Subscription,
}

/// A server answered, or failed to.
pub struct FetchedNames {
    pub connection: ConnectionId,
    /// Everything it said, of which only a part is kept.
    pub names: Result<Arc<CompletionData>, NotFetched>,
}

impl EventEmitter<FetchedNames> for KnownNames {}

#[derive(Debug, Clone, Error)]
pub enum NotFetched {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error("the server did not answer within {} seconds", LONGEST_WAIT.as_secs())]
    TooSlow,
}

enum Update {
    Fetched(Result<Arc<CompletionData>, NotFetched>),
    Kept(Names),
    /// From the store.
    Saved(Names),
}

struct Followed {
    connection: Connection,
    fetch_again: Arc<Notify>,
    _fetching: Task<()>,
    /// From the store, for a window that opened.
    _reading: Task<()>,
}

/// Where the names come from.
#[derive(Clone)]
pub struct NameSource {
    connections: Connections,
    catalogs: Catalogs,
    bridge: Bridge,
    /// For one catalog at a time. Reading one takes many times the memory of its names.
    reading: Arc<Semaphore>,
}

/// Whose names are in the store under a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavedNames {
    ItsOwn,
    /// It connects to somewhere else now.
    OfAnother,
}

impl KnownNames {
    pub fn new(
        (source, known): (NameSource, &Entity<KnownConnections>),
        cx: &mut Context<Self>,
    ) -> Self {
        let mut names = Self {
            names: None,
            follows: BTreeMap::new(),
            _known: cx.observe(known, |names, known, cx| names.follow(&known, cx)),
            source,
        };
        names.follow(known, cx);
        names
    }

    pub fn of(&self, connection: ConnectionId) -> Option<Arc<Names>> {
        self.names.as_ref()?.get(&connection).cloned()
    }

    /// For a main window that opens.
    pub fn load(&mut self, cx: &Context<Self>) {
        self.names = Some(BTreeMap::new());
        for (id, followed) in &mut self.follows {
            followed._reading = read_saved((&self.source, *id), cx);
        }
    }

    /// Once the main window is closed. New ones are still fetched and saved.
    pub fn let_go(&mut self) {
        self.names = None;
        for followed in self.follows.values_mut() {
            followed._reading = Task::ready(());
        }
    }

    /// Once the connection is open. Call it after a change to what is in it.
    pub fn fetch_again(&self, connection: ConnectionId) {
        if let Some(followed) = self.follows.get(&connection) {
            followed.fetch_again.notify_one();
        }
    }

    fn follow(&mut self, known: &Entity<KnownConnections>, cx: &mut Context<Self>) {
        let known: Vec<_> = known.read(cx).tree.connections.iter().collect();
        let ids: BTreeSet<_> = known.iter().map(|it| it.id).collect();
        self.follows.retain(|id, _| ids.contains(id));
        if let Some(names) = &mut self.names {
            names.retain(|id, _| ids.contains(id));
        }
        for KnownConnection { id, saved, .. } in known {
            let in_store = match self.follows.get(id) {
                Some(followed) if has_same_names(&followed.connection, saved) => continue,
                Some(_) => SavedNames::OfAnother,
                None => SavedNames::ItsOwn,
            };
            let reading = match (in_store, &mut self.names) {
                (SavedNames::ItsOwn, Some(_)) => read_saved((&self.source, *id), cx),
                (SavedNames::OfAnother, Some(names)) => {
                    names.remove(id);
                    Task::ready(())
                }
                (SavedNames::ItsOwn | SavedNames::OfAnother, None) => Task::ready(()),
            };
            let fetch_again = Arc::new(Notify::new());
            let asked = Arc::clone(&fetch_again);
            let followed = Followed {
                connection: saved.clone(),
                fetch_again,
                _fetching: follow_one(&self.source, (*id, in_store, asked), cx),
                _reading: reading,
            };
            self.follows.insert(*id, followed);
        }
        cx.notify();
    }

    fn take(&mut self, (connection, update): (ConnectionId, Update), cx: &mut Context<Self>) {
        match (update, &mut self.names) {
            (Update::Fetched(names), _) => cx.emit(FetchedNames { connection, names }),
            (Update::Kept(names), Some(known)) => {
                known.insert(connection, Arc::new(names));
                cx.notify();
            }
            (Update::Saved(names), Some(known)) => {
                // What the server said in the meantime is newer.
                known.entry(connection).or_insert_with(|| Arc::new(names));
                cx.notify();
            }
            (Update::Kept(_) | Update::Saved(_), None) => {}
        }
    }
}

/// Whether what is in one is also in the other.
fn has_same_names(one: &Connection, other: &Connection) -> bool {
    // Another tunnel can lead to another server with the same address.
    one.engine == other.engine && one.target == other.target && one.route == other.route
}

fn follow_one(
    source: &NameSource,
    (id, saved, asked): (ConnectionId, SavedNames, Arc<Notify>),
    cx: &Context<KnownNames>,
) -> Task<()> {
    let mut updates = source.bridge.stream(|sender| {
        let source = source.clone();
        async move {
            if saved == SavedNames::OfAnother
                && let Err(error) = source.forget(id).await
                && sender.send(Err(error)).await.is_err()
            {
                return;
            }
            let fetched = source.fetch_when_opened((id, &asked), &sender).await;
            // Nobody listens any more, or the app quits.
            fetched.unwrap_or(());
        }
    });
    cx.spawn(async move |known, cx| {
        loop {
            let error = match updates.next().await {
                Ok(Some(Ok(update))) => {
                    match known.update(cx, |known, cx| known.take((id, update), cx)) {
                        Ok(()) => continue,
                        Err(_) => return,
                    }
                }
                Ok(None) => return,
                Ok(Some(Err(error))) => error,
                Err(panic) => AppError::BackgroundWork(panic),
            };
            cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
        }
    })
}

fn read_saved((source, id): (&NameSource, ConnectionId), cx: &Context<KnownNames>) -> Task<()> {
    let reading = source.clone();
    let reading = source
        .bridge
        .run(async move { reading.saved_names(id).await });
    cx.spawn(async move |known, cx| {
        let error = match reading.await {
            Ok(Ok(None)) => return,
            Ok(Ok(Some(names))) => {
                let update = (id, Update::Saved(names));
                return known
                    .update(cx, |known, cx| known.take(update, cx))
                    .unwrap_or(());
            }
            Ok(Err(error)) => error,
            Err(panic) => AppError::BackgroundWork(panic),
        };
        cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
    })
}

impl NameSource {
    pub fn new(connections: Connections, catalogs: Catalogs, bridge: Bridge) -> Self {
        Self {
            connections,
            catalogs,
            bridge,
            reading: Arc::new(Semaphore::new(1)),
        }
    }

    async fn saved_names(&self, id: ConnectionId) -> Result<Option<Names>, AppError> {
        // Fails only when it is closed, which it never is.
        let _reading = self.reading.acquire().await;
        let catalog = self.catalogs.load(id).await;
        let catalog = catalog.map_err(AppError::NamesNotRead)?;
        Ok(catalog.map(|it| Names::new(it.objects)))
    }

    async fn forget(&self, id: ConnectionId) -> Result<(), AppError> {
        let forgotten = self.catalogs.forget(id).await;
        forgotten.map_err(AppError::NamesNotSaved)
    }

    /// Each time it opens, and when somebody asks. `None` when there is nobody left to tell.
    async fn fetch_when_opened(
        &self,
        (id, asked): (ConnectionId, &Notify),
        updates: &mpsc::Sender<Result<Update, AppError>>,
    ) -> Option<()> {
        let mut state = self.connections.state(person(id));
        loop {
            let is_open = |state: &ConnectionState| matches!(state, ConnectionState::Open);
            state.wait_for(is_open).await.ok()?;
            if let Some(fetched) = self.fetch((id, &mut state)).await {
                self.pass_on((id, fetched), updates).await?;
            }
            tokio::select! {
                changed = state.changed() => changed.ok()?,
                () = asked.notified() => {}
            }
        }
    }

    async fn pass_on(
        &self,
        (id, fetched): (ConnectionId, Result<Arc<CompletionData>, NotFetched>),
        updates: &mpsc::Sender<Result<Update, AppError>>,
    ) -> Option<()> {
        let update = Update::Fetched(fetched.clone());
        updates.send(Ok(update)).await.ok()?;
        // After a failure the last names are better than none, and the sidebar, which asks the
        // same server at the same time, says what is wrong.
        let Ok(names) = fetched else {
            return Some(());
        };
        let kept = self.save((id, &names)).await;
        updates.send(kept.map(Update::Kept)).await.ok()
    }

    /// `None` when the connection was closed in the meantime. Never opens it, because nobody
    /// asked for that.
    async fn fetch(
        &self,
        (id, state): (ConnectionId, &mut watch::Receiver<ConnectionState>),
    ) -> Option<Result<Arc<CompletionData>, NotFetched>> {
        tokio::select! {
            fetched = self.fetch_from_open(id) => fetched.transpose(),
            _ = state.changed() => {
                // It may be open again by now.
                state.mark_changed();
                None
            }
        }
    }

    async fn fetch_from_open(
        &self,
        id: ConnectionId,
    ) -> Result<Option<Arc<CompletionData>>, NotFetched> {
        let Some(session) = self.connections.already_open(person(id)).await? else {
            return Ok(None);
        };
        let asking = session.completion_data(None);
        let Ok(names) = timeout(LONGEST_WAIT, asking).await else {
            return Err(NotFetched::TooSlow);
        };
        Ok(Some(Arc::new(names.map_err(ConnectionError::from)?)))
    }

    async fn save(
        &self,
        (connection, names): (ConnectionId, &CompletionData),
    ) -> Result<Names, AppError> {
        let objects = within(MOST_BYTES, names);
        let catalog = Catalog {
            connection,
            objects: objects.clone(),
            fetched_at: OffsetDateTime::now_utc(),
        };
        let saved = self.catalogs.save(catalog).await;
        saved.map_err(AppError::NamesNotSaved)?;
        Ok(Names::new(objects))
    }
}

/// The first objects, up to this many bytes of names.
fn within(most_bytes: usize, names: &CompletionData) -> Vec<SavedObject> {
    let functions = names.own_functions.iter().map(|function| SavedObject {
        object: function.clone(),
        fields: vec![],
    });
    names
        .objects
        .iter()
        .map(saved)
        .chain(functions)
        .scan(0, |bytes, object| {
            *bytes += bytes_of(&object);
            (*bytes <= most_bytes).then_some(object)
        })
        .collect()
}

/// Leaves out the example values, which must not reach the disk.
fn saved(CompletionObject { object, fields, .. }: &CompletionObject) -> SavedObject {
    let fields = fields.iter().map(|field| SavedField {
        path: field.path.clone(),
        types: field.types.iter().map(|share| share.name.clone()).collect(),
    });
    SavedObject {
        object: object.clone(),
        fields: fields.collect(),
    }
}

fn bytes_of(object: &SavedObject) -> usize {
    let fields = object.fields.iter();
    let names = fields.flat_map(|field| field.path.iter().chain(&field.types));
    object
        .object
        .path
        .iter()
        .chain(names)
        .map(String::len)
        .sum()
}

#[cfg(test)]
mod tests {
    use datawicket_core::{
        catalog::{ObjectKind, ObjectRef},
        connection::Environment,
    };
    use gpui::{AnyWindowHandle, AppContext, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        actions, main_window,
        services::Services,
        shell::SavedLayout,
        test_world::{World, wait_until},
    };

    /// "shop" with "orders" from the last time, in an app that started without a window.
    fn in_background(cx: &mut TestAppContext) -> (World, Services, ConnectionId) {
        let world = World::new(&[Environment::Development]);
        world.has_said_that_it_keeps_running();
        let shop = world.connections[0].id;
        world.block_on(save(&world, (shop, "orders")));
        cx.update(|cx| {
            datawicket_ui::init(cx).unwrap();
            actions::init(cx);
        });
        let services = world.services(cx);
        cx.update(|cx| {
            let layout = watch::Sender::new(SavedLayout::default());
            main_window::init(layout, services.clone(), cx);
        });
        (world, services, shop)
    }

    async fn save(world: &World, (connection, table): (ConnectionId, &str)) {
        let catalog = Catalog {
            connection,
            objects: vec![object(table)],
            fetched_at: OffsetDateTime::UNIX_EPOCH,
        };
        Catalogs::new(world.store.clone())
            .save(catalog)
            .await
            .unwrap();
    }

    fn object(table: &str) -> SavedObject {
        SavedObject {
            object: ObjectRef {
                kind: ObjectKind::Table,
                path: ["shop", "public", table].map(str::to_owned).to_vec(),
            },
            fields: vec![],
        }
    }

    /// In the window that the app itself opens.
    #[track_caller]
    fn open_until_known(
        (services, shop): (&Services, ConnectionId),
        cx: &mut TestAppContext,
    ) -> AnyWindowHandle {
        cx.update(main_window::open);
        cx.run_until_parked();
        let window = cx.windows()[0];
        let shown = VisualTestContext::from_window(window, cx).into_mut();
        wait_until(shown, |cx| is_known((services, shop), cx));
        window
    }

    fn is_known((services, shop): (&Services, ConnectionId), cx: &TestAppContext) -> bool {
        services
            .names
            .read_with(cx, |names, _| names.of(shop).is_some())
    }

    #[gpui::test]
    fn names_are_in_memory_only_while_the_main_window_is_open(cx: &mut TestAppContext) {
        let (_world, services, shop) = in_background(cx);
        for _ in 0..2 {
            assert!(!is_known((&services, shop), cx));
            let window = open_until_known((&services, shop), cx);
            cx.update_window(window, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
        assert!(!is_known((&services, shop), cx));
    }

    #[gpui::test]
    fn names_that_come_without_a_window_are_saved_for_the_next(cx: &mut TestAppContext) {
        let (world, services, shop) = in_background(cx);
        let catalogs = Catalogs::new(world.store.clone());
        world.block_on(catalogs.forget(shop)).unwrap();
        *world.database.names.lock().unwrap() = Some(CompletionData::default());
        world
            .block_on(services.connections.open(person(shop)))
            .unwrap();
        let is_saved = || world.block_on(catalogs.load(shop)).unwrap().is_some();
        let tries = (0..1_000).find(|_| {
            std::thread::sleep(Duration::from_millis(5));
            is_saved()
        });
        assert!(tries.is_some());
        cx.run_until_parked();
        assert!(!is_known((&services, shop), cx));
        open_until_known((&services, shop), cx);
    }

    #[gpui::test]
    fn names_from_the_store_do_not_replace_newer_ones(cx: &mut TestAppContext) {
        let (_world, services, shop) = in_background(cx);
        services.names.update(cx, |names, cx| {
            names.names = Some(BTreeMap::new());
            names.take((shop, Update::Kept(Names::default())), cx);
            let newer = names.of(shop).unwrap();
            names.take((shop, Update::Saved(Names::default())), cx);
            assert!(Arc::ptr_eq(&names.of(shop).unwrap(), &newer));
        });
    }
}
