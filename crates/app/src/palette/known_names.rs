#[cfg(test)]
mod tests;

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
use gpui::{App, AppContext, Context, Entity, EventEmitter, Subscription, Task};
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

/// There may be other tables, columns or functions in this connection now.
pub struct SchemaChanged(pub ConnectionId);

impl EventEmitter<SchemaChanged> for KnownNames {}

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
}

struct Followed {
    connection: Connection,
    in_store: SavedNames,
    fetch_again: Arc<Notify>,
    _fetching: Task<()>,
    /// From the store, for a window that opened. `None` once that is over.
    reading: Option<Task<()>>,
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
    /// It connects to somewhere else now, and nothing was saved from there yet.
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
            followed.reading = match followed.in_store {
                SavedNames::ItsOwn => Some(read_saved((&self.source, *id), cx)),
                // They may not be forgotten yet.
                SavedNames::OfAnother => None,
            };
        }
    }

    /// Whether more names may come from the store.
    pub fn is_reading(&self) -> bool {
        self.follows.values().any(|it| it.reading.is_some())
    }

    /// Once the main window is closed. New ones are still fetched and saved.
    pub fn let_go(&mut self, cx: &App) {
        let names = self.names.take();
        // Freeing millions of them takes longer than a frame.
        cx.background_spawn(async move { drop(names) }).detach();
        for followed in self.follows.values_mut() {
            followed.reading = None;
        }
    }

    /// Call it after a change to what is in the connection.
    pub fn schema_changed(&self, connection: ConnectionId, cx: &mut Context<Self>) {
        self.fetch_again(connection);
        cx.emit(SchemaChanged(connection));
    }

    /// Once the connection is open.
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
                (SavedNames::ItsOwn, Some(_)) => Some(read_saved((&self.source, *id), cx)),
                (SavedNames::OfAnother, Some(names)) => {
                    names.remove(id);
                    None
                }
                (SavedNames::ItsOwn | SavedNames::OfAnother, None) => None,
            };
            let fetch_again = Arc::new(Notify::new());
            let asked = Arc::clone(&fetch_again);
            let followed = Followed {
                connection: saved.clone(),
                in_store,
                fetch_again,
                _fetching: follow_one(&self.source, (*id, in_store, asked), cx),
                reading,
            };
            self.follows.insert(*id, followed);
        }
        cx.notify();
    }

    fn take(&mut self, (connection, update): (ConnectionId, Update), cx: &mut Context<Self>) {
        match update {
            Update::Fetched(names) => cx.emit(FetchedNames { connection, names }),
            Update::Kept(names) => {
                if let Some(followed) = self.follows.get_mut(&connection) {
                    followed.in_store = SavedNames::ItsOwn;
                }
                if let Some(known) = &mut self.names {
                    known.insert(connection, Arc::new(names));
                    cx.notify();
                }
            }
        }
    }

    /// Without names when there are none, or when they could not be read.
    fn finish_reading(
        &mut self,
        (connection, names): (ConnectionId, Option<Names>),
        cx: &mut Context<Self>,
    ) {
        if let Some(followed) = self.follows.get_mut(&connection) {
            followed.reading = None;
        }
        if let (Some(names), Some(known)) = (names, &mut self.names) {
            // What the server said in the meantime is newer.
            known.entry(connection).or_insert_with(|| Arc::new(names));
        }
        cx.notify();
    }
}

/// Whether what is in one is also in the other.
pub fn has_same_names(one: &Connection, other: &Connection) -> bool {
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
        let read = reading.await.map_err(AppError::BackgroundWork).flatten();
        let (names, error) = match read {
            Ok(names) => (names, None),
            Err(error) => (None, Some(error)),
        };
        cx.update(|cx| {
            known
                .update(cx, |known, cx| known.finish_reading((id, names), cx))
                .unwrap_or(());
            if let Some(error) = error {
                alert::show(error, Afterwards::KeepRunning, cx);
            }
        });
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
