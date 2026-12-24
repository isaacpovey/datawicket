use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use datawicket_core::{catalog::CompletionObject, connection::ConnectionId, engine::EngineError};
use datawicket_runtime::{ConnectionState, Connections};
use datawicket_store::{Catalog, Catalogs, SavedField, SavedObject, StoreError};
use gpui::{Context, Entity, Subscription, Task};
use time::OffsetDateTime;
use tokio::{sync::mpsc, time::timeout};

use super::names::Names;
use crate::{
    alert::{self, Afterwards},
    bridge::Bridge,
    error::AppError,
    services::KnownConnections,
    sidebar::person,
};

const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Of names, for one connection. A server can have as many as it likes.
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// The names in every connection as they were when it was last open, so that they can be searched
/// without connecting.
pub struct KnownNames {
    names: BTreeMap<ConnectionId, Arc<Names>>,
    follows: BTreeMap<ConnectionId, Task<()>>,
    source: NameSource,
    _saved: Task<()>,
    _known: Subscription,
}

/// Where the names come from.
#[derive(Clone)]
pub struct NameSource {
    pub connections: Connections,
    pub catalogs: Catalogs,
    pub bridge: Bridge,
}

impl KnownNames {
    pub fn new(
        (source, known): (NameSource, &Entity<KnownConnections>),
        cx: &mut Context<Self>,
    ) -> Self {
        let mut names = Self {
            names: BTreeMap::new(),
            follows: BTreeMap::new(),
            _saved: load_saved(&source, cx),
            _known: cx.observe(known, |names, known, cx| names.follow(&known, cx)),
            source,
        };
        names.follow(known, cx);
        names
    }

    pub fn of(&self, connection: ConnectionId) -> Option<Arc<Names>> {
        self.names.get(&connection).cloned()
    }

    fn follow(&mut self, known: &Entity<KnownConnections>, cx: &Context<Self>) {
        let connections = &known.read(cx).tree.connections;
        let known: BTreeSet<_> = connections.iter().map(|it| it.id).collect();
        self.follows.retain(|id, _| known.contains(id));
        self.names.retain(|id, _| known.contains(id));
        for id in known {
            self.follows
                .entry(id)
                .or_insert_with(|| follow_one(&self.source, id, cx));
        }
    }

    fn keep(&mut self, (id, names): (ConnectionId, Names), cx: &mut Context<Self>) {
        self.names.insert(id, Arc::new(names));
        cx.notify();
    }
}

fn load_saved(source: &NameSource, cx: &Context<KnownNames>) -> Task<()> {
    let catalogs = source.catalogs.clone();
    let loading = source.bridge.run(async move {
        let saved = catalogs.load().await?;
        let names = saved
            .into_iter()
            .map(|it| (it.connection, Arc::new(Names::new(it.objects))));
        Ok(names.collect::<BTreeMap<_, _>>())
    });
    cx.spawn(async move |names, cx| {
        let loaded = loading.await.map_err(AppError::BackgroundWork);
        match loaded.and_then(|it| it.map_err(AppError::NamesNotRead)) {
            Ok(mut saved) => names
                .update(cx, |names, cx| {
                    // Those of a connection that was opened in the meantime are newer.
                    saved.append(&mut names.names);
                    names.names = saved;
                    cx.notify();
                })
                .unwrap_or(()),
            Err(error) => cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx)),
        }
    })
}

fn follow_one(source: &NameSource, id: ConnectionId, cx: &Context<KnownNames>) -> Task<()> {
    let mut fetched = source.bridge.stream(|sender| {
        let source = source.clone();
        async move { fetch_when_opened((&source, id), sender).await }
    });
    cx.spawn(async move |names, cx| {
        loop {
            let error = match fetched.next().await {
                Ok(Some(Ok(new))) => {
                    match names.update(cx, |names, cx| names.keep((id, new), cx)) {
                        Ok(()) => continue,
                        Err(_) => return,
                    }
                }
                Ok(None) => return,
                Ok(Some(Err(error))) => AppError::NamesNotSaved(error),
                Err(panic) => AppError::BackgroundWork(panic),
            };
            cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
        }
    })
}

/// Only ever asks a connection that somebody opened.
async fn fetch_when_opened(
    (source, id): (&NameSource, ConnectionId),
    sender: mpsc::Sender<Result<Names, StoreError>>,
) {
    let mut state = source.connections.state(person(id));
    let is_open = |state: &ConnectionState| matches!(state, ConnectionState::Open);
    while state.wait_for(is_open).await.is_ok() {
        // After a failure the last names are better than none, and the sidebar, which asks the
        // same server at the same time, says what is wrong.
        if let Some(objects) = fetch(&source.connections, id).await {
            let catalog = Catalog {
                connection: id,
                objects: objects.clone(),
                fetched_at: OffsetDateTime::now_utc(),
            };
            let saved = source.catalogs.save(catalog).await;
            if sender
                .send(saved.map(|()| Names::new(objects)))
                .await
                .is_err()
            {
                return;
            }
        }
        if state.wait_for(|state| !is_open(state)).await.is_err() {
            return;
        }
    }
}

async fn fetch(connections: &Connections, id: ConnectionId) -> Option<Vec<SavedObject>> {
    let names = async {
        let session = connections.open(person(id)).await.ok()?;
        let answer: Result<_, EngineError> = session.completion_data(None).await;
        Some(within(MOST_BYTES, answer.ok()?.objects))
    };
    timeout(LONGEST_WAIT, names).await.ok().flatten()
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
