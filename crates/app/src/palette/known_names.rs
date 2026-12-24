use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use datawicket_core::{
    catalog::CompletionObject,
    connection::{Connection, ConnectionId},
};
use datawicket_runtime::{ConnectionState, Connections};
use datawicket_store::{Catalog, Catalogs, SavedField, SavedObject};
use gpui::{Context, Entity, Subscription, Task};
use time::OffsetDateTime;
use tokio::{
    sync::{Semaphore, mpsc, watch},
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
    names: BTreeMap<ConnectionId, Arc<Names>>,
    follows: BTreeMap<ConnectionId, Followed>,
    source: NameSource,
    _known: Subscription,
}

struct Followed {
    connection: Connection,
    _work: Task<()>,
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
            names: BTreeMap::new(),
            follows: BTreeMap::new(),
            _known: cx.observe(known, |names, known, cx| names.follow(&known, cx)),
            source,
        };
        names.follow(known, cx);
        names
    }

    pub fn of(&self, connection: ConnectionId) -> Option<Arc<Names>> {
        self.names.get(&connection).cloned()
    }

    fn follow(&mut self, known: &Entity<KnownConnections>, cx: &mut Context<Self>) {
        let known: Vec<_> = known.read(cx).tree.connections.iter().collect();
        let ids: BTreeSet<_> = known.iter().map(|it| it.id).collect();
        self.follows.retain(|id, _| ids.contains(id));
        self.names.retain(|id, _| ids.contains(id));
        for KnownConnection { id, saved, .. } in known {
            let names = match self.follows.get(id) {
                Some(followed) if has_same_names(&followed.connection, saved) => continue,
                Some(_) => SavedNames::OfAnother,
                None => SavedNames::ItsOwn,
            };
            if names == SavedNames::OfAnother {
                self.names.remove(id);
            }
            let followed = Followed {
                connection: saved.clone(),
                _work: follow_one(&self.source, (*id, names), cx),
            };
            self.follows.insert(*id, followed);
        }
        cx.notify();
    }

    fn keep(&mut self, (id, names): (ConnectionId, Names), cx: &mut Context<Self>) {
        self.names.insert(id, Arc::new(names));
        cx.notify();
    }
}

/// Whether what is in one is also in the other.
fn has_same_names(one: &Connection, other: &Connection) -> bool {
    // Another tunnel can lead to another server with the same address.
    one.engine == other.engine && one.target == other.target && one.route == other.route
}

fn follow_one(
    source: &NameSource,
    (id, saved): (ConnectionId, SavedNames),
    cx: &Context<KnownNames>,
) -> Task<()> {
    let mut names = source.bridge.stream(|sender| {
        let source = source.clone();
        async move {
            let Some(names) = source.saved_names((id, saved)).await.transpose() else {
                return source.fetch_when_opened(id, sender).await;
            };
            if sender.send(names).await.is_ok() {
                source.fetch_when_opened(id, sender).await;
            }
        }
    });
    cx.spawn(async move |known, cx| {
        loop {
            let error = match names.next().await {
                Ok(Some(Ok(new))) => {
                    match known.update(cx, |known, cx| known.keep((id, new), cx)) {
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

impl NameSource {
    pub fn new(connections: Connections, catalogs: Catalogs, bridge: Bridge) -> Self {
        Self {
            connections,
            catalogs,
            bridge,
            reading: Arc::new(Semaphore::new(1)),
        }
    }

    async fn saved_names(
        &self,
        (id, saved): (ConnectionId, SavedNames),
    ) -> Result<Option<Names>, AppError> {
        match saved {
            SavedNames::ItsOwn => {
                // Fails only when it is closed, which it never is.
                let _reading = self.reading.acquire().await;
                let catalog = self.catalogs.load(id).await;
                let catalog = catalog.map_err(AppError::NamesNotRead)?;
                Ok(catalog.map(|it| Names::new(it.objects)))
            }
            SavedNames::OfAnother => {
                let forgotten = self.catalogs.forget(id).await;
                forgotten.map_err(AppError::NamesNotSaved)?;
                Ok(None)
            }
        }
    }

    /// Only ever asks a connection that somebody opened.
    async fn fetch_when_opened(
        &self,
        id: ConnectionId,
        sender: mpsc::Sender<Result<Names, AppError>>,
    ) {
        let mut state = self.connections.state(person(id));
        let is_open = |state: &ConnectionState| matches!(state, ConnectionState::Open);
        while state.wait_for(is_open).await.is_ok() {
            // After a failure the last names are better than none, and the sidebar, which asks
            // the same server at the same time, says what is wrong.
            if let Some(objects) = self.fetch((id, &mut state)).await
                && sender.send(self.save((id, objects)).await).await.is_err()
            {
                return;
            }
            if state.changed().await.is_err() {
                return;
            }
        }
    }

    async fn fetch(
        &self,
        (id, state): (ConnectionId, &mut watch::Receiver<ConnectionState>),
    ) -> Option<Vec<SavedObject>> {
        // This is another session when the settings have changed since the last one opened.
        let session = self.connections.open(person(id)).await.ok()?;
        state.mark_unchanged();
        tokio::select! {
            answer = timeout(LONGEST_WAIT, session.completion_data(None)) => {
                Some(within(MOST_BYTES, answer.ok()?.ok()?.objects))
            }
            _ = state.changed() => {
                // It was closed, and may be open again by now.
                state.mark_changed();
                None
            }
        }
    }

    async fn save(
        &self,
        (connection, objects): (ConnectionId, Vec<SavedObject>),
    ) -> Result<Names, AppError> {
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
fn within(most_bytes: usize, objects: Vec<CompletionObject>) -> Vec<SavedObject> {
    objects
        .into_iter()
        .map(saved)
        .scan(0, |bytes, object| {
            *bytes += bytes_of(&object);
            (*bytes <= most_bytes).then_some(object)
        })
        .collect()
}

/// Leaves out the example values, which must not reach the disk.
fn saved(CompletionObject { object, fields }: CompletionObject) -> SavedObject {
    let fields = fields.into_iter().map(|field| SavedField {
        path: field.path,
        types: field.types.into_iter().map(|share| share.name).collect(),
    });
    SavedObject {
        object,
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
