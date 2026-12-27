//! Cursors that a script opens with a command of its own. Only the script knows what it wants
//! with them, but the server keeps them until they are closed.

use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_js::HostError;
use mongodb::{
    ClientSession,
    bson::{Document, RawDocument, doc},
    event::cmap::CmapEvent,
    options::{SelectionCriteria, ServerAddress},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

use super::{kill::TIME_TO_ANSWER, methods::On, run::Run};

// The driver's synchronous checkout callback runs in the command's task. Scoping the
// address to that task keeps simultaneous scripts on one client independent.
tokio::task_local! {
    pub(super) static ISSUER: Cell<Option<ServerAddress>>;
}

pub(crate) fn checked_out(event: CmapEvent) {
    if let CmapEvent::ConnectionCheckedOut(connection) = event {
        // Catalog and streaming operations don't need to remember their server.
        let _scope = ISSUER.try_with(|issuer| issuer.set(Some(connection.address)));
    }
}

fn only(address: ServerAddress) -> SelectionCriteria {
    SelectionCriteria::Predicate(Arc::new(move |server| server.address() == &address))
}

pub(super) struct RawCursors {
    /// By id.
    open: Mutex<BTreeMap<i64, RawCursor>>,
    /// A script sends one command at a time. A getMore needs the opener's logical session
    /// even if another script has used the client's session pool in the meantime.
    session: Mutex<Option<ClientSession>>,
    /// How many cursors of any kind the script may open.
    places: Arc<Semaphore>,
}

struct RawCursor {
    namespace: Namespace,
    /// `None` when the script has too many cursors already.
    place: Option<OwnedSemaphorePermit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Namespace {
    address: ServerAddress,
    database: String,
    collection: String,
}

type Ids = Vec<i64>;

/// Which cursor a command reads on, if any.
#[derive(Clone, Copy)]
pub(super) struct ReadsOn(Option<i64>);

impl ReadsOn {
    pub(super) fn of(command: &Document) -> Self {
        Self(match command.iter().next() {
            Some((name, id)) if name == "getMore" => id.as_i64(),
            _ => None,
        })
    }
}

impl RawCursors {
    pub(super) fn sharing(places: Arc<Semaphore>) -> Self {
        Self {
            open: Mutex::default(),
            session: Mutex::default(),
            places,
        }
    }

    pub(super) fn session(&self) -> MutexGuard<'_, Option<ClientSession>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn continues(&self, command: &Document) -> bool {
        ReadsOn::of(command)
            .0
            .is_some_and(|id| self.open().contains_key(&id))
    }

    pub(super) fn issuer(
        &self,
        command: &Document,
    ) -> Result<Option<SelectionCriteria>, HostError> {
        if let ReadsOn(Some(id)) = ReadsOn::of(command) {
            return Ok(self
                .open()
                .get(&id)
                .map(|cursor| only(cursor.namespace.address.clone())));
        }
        if command.keys().next().map(String::as_str) != Some("killCursors") {
            return Ok(None);
        }
        let Ok(ids) = command.get_array("cursors") else {
            return Ok(None);
        };
        let open = self.open();
        let address = |id: i64| open.get(&id).map(|cursor| &cursor.namespace.address);
        let mut addresses = ids.iter().filter_map(|id| id.as_i64().and_then(address));
        let Some(first) = addresses.next() else {
            return Ok(None);
        };
        if addresses.any(|next| next != first) {
            return Err(
                On("killCursors").wrong("needs cursors from one server. Close them separately")
            );
        }
        Ok(Some(only(first.clone())))
    }

    /// Keeps count from the reply to a command. `false` when it opened a cursor too many.
    pub(super) fn follow(
        &self,
        ReadsOn(read): ReadsOn,
        reply: &RawDocument,
    ) -> Result<bool, HostError> {
        let mut open = self.open();
        let killed = reply.get_array("cursorsKilled").into_iter().flatten();
        for id in killed.filter_map(|id| id.ok()?.as_i64()) {
            open.remove(&id);
        }
        let Ok(cursor) = reply.get_document("cursor") else {
            return Ok(true);
        };
        let id = cursor.get_i64("id").unwrap_or(0);
        if let Some(read) = read.filter(|read| *read != id) {
            open.remove(&read);
        }
        let namespace = cursor.get_str("ns").ok().and_then(|ns| ns.split_once('.'));
        let Some((database, collection)) = namespace.filter(|_| id != 0) else {
            return Ok(true);
        };
        let address = ISSUER.try_with(Cell::take).ok().flatten().ok_or_else(|| {
            On("A raw cursor without a known server")
                .unsupported("Use find() or aggregate() instead.")
        })?;
        let cursor = open.entry(id).or_insert_with(|| RawCursor {
            namespace: Namespace {
                address,
                database: database.to_owned(),
                collection: collection.to_owned(),
            },
            place: Arc::clone(&self.places).try_acquire_owned().ok(),
        });
        Ok(cursor.place.is_some())
    }

    fn take(&self, is_taken: impl Fn(&RawCursor) -> bool) -> HashMap<Namespace, Ids> {
        let mut taken = HashMap::<_, Ids>::new();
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
    pub(super) async fn cursor_session(
        &self,
        command: &Document,
    ) -> Result<Option<ClientSession>, HostError> {
        let name = command.keys().next().map(String::as_str);
        let opens = matches!(
            name,
            Some("find" | "aggregate" | "listCollections" | "listIndexes")
        );
        if !opens && !self.raw_cursors.continues(command) {
            return Ok(None);
        }
        if let Some(session) = self.raw_cursors.session().take() {
            return Ok(Some(session));
        }
        if !self.failures.supports_sessions() {
            return Ok(None);
        }
        self.unless_given_up(async { self.client.start_session().causal_consistency(false).await })
            .await
            .map(Some)
    }

    pub(super) async fn close_extra_cursors(&self) {
        self.close(self.raw_cursors.take(|cursor| cursor.place.is_none()))
            .await;
    }

    pub(super) async fn close_raw_cursors(&self) {
        self.close(self.raw_cursors.take(|_| true)).await;
    }

    async fn close(&self, cursors: HashMap<Namespace, Ids>) {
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
        let closed = database
            .run_command(command)
            .selection_criteria(only(namespace.address));
        drop(closed.await);
    }
}
