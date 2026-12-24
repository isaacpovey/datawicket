//! Cursors that a script opens with a command of its own. Only the script knows what it wants
//! with them, but the server keeps them until they are closed.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use mongodb::bson::{Bson, Document, RawDocument, doc};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

use super::{kill::TIME_TO_ANSWER, run::Run};

pub(super) struct RawCursors {
    /// By id.
    open: Mutex<BTreeMap<i64, RawCursor>>,
    /// How many cursors of any kind the script may open.
    places: Arc<Semaphore>,
}

struct RawCursor {
    namespace: Namespace,
    /// `None` when the script has too many cursors already.
    place: Option<OwnedSemaphorePermit>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Namespace {
    database: String,
    collection: String,
}

type Ids = Vec<i64>;

/// Which cursor a command reads on, if any.
#[derive(Clone, Copy)]
pub(super) struct ReadsOn(Option<i64>);

impl ReadsOn {
    pub(super) fn of(command: &Document) -> Self {
        Self(command.get("getMore").and_then(Bson::as_i64))
    }
}

impl RawCursors {
    pub(super) fn sharing(places: Arc<Semaphore>) -> Self {
        Self {
            open: Mutex::default(),
            places,
        }
    }

    /// Keeps count from the reply to a command. `false` when it opened a cursor too many.
    pub(super) fn follow(&self, ReadsOn(read): ReadsOn, reply: &RawDocument) -> bool {
        let mut open = self.open();
        let killed = reply.get_array("cursorsKilled").into_iter().flatten();
        for id in killed.filter_map(|id| id.ok()?.as_i64()) {
            open.remove(&id);
        }
        let Ok(cursor) = reply.get_document("cursor") else {
            return true;
        };
        let id = cursor.get_i64("id").unwrap_or(0);
        if let Some(read) = read.filter(|read| *read != id) {
            open.remove(&read);
        }
        let namespace = cursor.get_str("ns").ok().and_then(|ns| ns.split_once('.'));
        let Some((database, collection)) = namespace.filter(|_| id != 0) else {
            return true;
        };
        let cursor = open.entry(id).or_insert_with(|| RawCursor {
            namespace: Namespace {
                database: database.to_owned(),
                collection: collection.to_owned(),
            },
            place: Arc::clone(&self.places).try_acquire_owned().ok(),
        });
        cursor.place.is_some()
    }

    fn take(&self, is_taken: impl Fn(&RawCursor) -> bool) -> BTreeMap<Namespace, Ids> {
        let mut taken = BTreeMap::<_, Ids>::new();
        let mut open = self.open();
        for (id, cursor) in open.extract_if(.., |_, cursor| is_taken(cursor)) {
            taken.entry(cursor.namespace).or_default().push(id);
        }
        taken
    }

    /// Nothing in here can be left half changed by a panic.
    fn open(&self) -> MutexGuard<'_, BTreeMap<i64, RawCursor>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Run {
    pub(super) async fn close_extra_cursors(&self) {
        self.close(self.raw_cursors.take(|cursor| cursor.place.is_none()))
            .await;
    }

    pub(super) async fn close_raw_cursors(&self) {
        self.close(self.raw_cursors.take(|_| true)).await;
    }

    async fn close(&self, cursors: BTreeMap<Namespace, Ids>) {
        let closing = async {
            for in_one_place in cursors {
                self.close_in(in_one_place).await;
            }
        };
        // The server closes what is left after ten minutes
        drop(timeout(TIME_TO_ANSWER, closing).await);
    }

    async fn close_in(&self, (namespace, ids): (Namespace, Ids)) {
        let database = self.client.database(&namespace.database);
        let command = doc! { "killCursors": namespace.collection, "cursors": ids };
        for servers in self.servers() {
            let closed = database
                .run_command(command.clone())
                .selection_criteria(servers);
            drop(closed.await);
        }
    }
}
