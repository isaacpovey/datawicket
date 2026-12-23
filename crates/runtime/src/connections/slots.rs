use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::connection::Connection;
use futures_util::future::{BoxFuture, Shared, WeakShared};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{
    ConnectionError, ConnectionState, SessionKey, Step, session::OwnedSession, state::Ending,
    usage::Readiness,
};

type Opening = BoxFuture<'static, Result<Arc<OwnedSession>, ConnectionError>>;

/// Polled by everyone who waits for it. Dropping the last copy cancels it.
pub(super) type Attempt = Shared<Opening>;

/// What each owner has open or is opening. Every change happens under one short lock.
#[derive(Default)]
pub(super) struct Slots {
    table: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    slots: HashMap<SessionKey, Slot>,
    attempts: u64,
}

struct Slot {
    state: watch::Sender<ConnectionState>,
    current: Option<Current>,
    open_edits: usize,
}

/// One attempt and the session it leads to. Whatever comes after it has another number, so an
/// attempt that finishes late finds that the slot is no longer its own.
#[derive(Debug, Clone, Copy)]
pub(super) struct Place {
    pub key: SessionKey,
    number: u64,
}

struct Current {
    number: u64,
    connection: Connection,
    stage: Stage,
}

enum Stage {
    Opening {
        attempt: Option<WeakShared<Opening>>,
        stop: CancellationToken,
    },
    Open(Arc<OwnedSession>),
}

pub(super) struct Wanted {
    pub key: SessionKey,
    pub connection: Connection,
    /// Stops the attempt, if this starts one.
    pub stop: CancellationToken,
}

pub(super) enum Claim {
    Open(Arc<OwnedSession>),
    /// Open, but the Mac slept since the server last answered.
    Unchecked(Arc<OwnedSession>),
    Opening(Attempt),
}

/// The attempt was closed or replaced before it finished.
pub(super) struct TooLate;

impl Slots {
    /// Joins what is there if it reaches the same server, and otherwise replaces it with what
    /// `begin` makes.
    pub(super) fn claim(&self, wanted: Wanted, begin: impl FnOnce(Place) -> Attempt) -> Claim {
        let mut table = self.table();
        let number = table.attempts;
        table.attempts += 1;
        let slot = table.slots.entry(wanted.key).or_default();
        if let Some(claim) = slot.join(&wanted.connection) {
            return claim;
        }
        let attempt = begin(Place {
            key: wanted.key,
            number,
        });
        slot.replace(Some(Current {
            number,
            connection: wanted.connection,
            stage: Stage::Opening {
                attempt: attempt.downgrade(),
                stop: wanted.stop,
            },
        }));
        Claim::Opening(attempt)
    }

    pub(super) fn report(&self, place: Place, step: Step) {
        if let Some(slot) = self.table().slot_of(place) {
            slot.state.send_replace(ConnectionState::Opening(step));
        }
    }

    pub(super) fn open(&self, place: Place, session: &Arc<OwnedSession>) -> Result<(), TooLate> {
        let mut table = self.table();
        let slot = table.slot_of(place).ok_or(TooLate)?;
        slot.current = slot.current.take().map(|current| Current {
            stage: Stage::Open(Arc::clone(session)),
            ..current
        });
        slot.state.send_replace(ConnectionState::Open);
        Ok(())
    }

    /// Frees the place, unless something else has it by now.
    pub(super) fn leave(&self, place: Place, state: ConnectionState) {
        if let Some(slot) = self.table().slot_of(place) {
            slot.current = None;
            slot.state.send_replace(state);
        }
    }

    /// Frees the place of an attempt that led to nothing.
    pub(super) fn abandon(&self, place: Place) {
        if let Some(slot) = self.table().slot_of(place)
            && let Some(Current {
                stage: Stage::Opening { .. },
                ..
            }) = slot.current
        {
            slot.current = None;
            slot.state.send_replace(ConnectionState::Closed);
        }
    }

    /// Ends what is open or opening.
    pub(super) fn end(&self, key: SessionKey, state: ConnectionState) {
        if let Some(slot) = self.table().slots.get_mut(&key) {
            slot.replace(None);
            slot.state.send_replace(state);
        }
    }

    pub(super) fn state(&self, key: SessionKey) -> watch::Receiver<ConnectionState> {
        self.table().slots.entry(key).or_default().state.subscribe()
    }

    pub(super) fn open_edits(&self, key: SessionKey) -> usize {
        self.table()
            .slots
            .get(&key)
            .map_or(0, |slot| slot.open_edits)
    }

    pub(super) fn start_edit(&self, key: SessionKey) {
        self.table().slots.entry(key).or_default().open_edits += 1;
    }

    pub(super) fn finish_edit(&self, key: SessionKey) {
        if let Some(slot) = self.table().slots.get_mut(&key) {
            slot.open_edits -= 1;
            slot.touch();
        }
    }

    #[cfg(test)]
    pub(super) fn waiting(&self, key: SessionKey) -> usize {
        match self.table().slots.get(&key).and_then(|slot| {
            let current = slot.current.as_ref()?;
            slot.join(&current.connection)
        }) {
            Some(Claim::Opening(attempt)) => attempt.strong_count().map_or(0, |all| all - 1),
            Some(Claim::Open(_) | Claim::Unchecked(_)) | None => 0,
        }
    }

    /// Nothing in here can be left half changed by a panic.
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Table {
    /// `None` once something else took the place.
    fn slot_of(&mut self, place: Place) -> Option<&mut Slot> {
        self.slots.get_mut(&place.key).filter(|slot| {
            slot.current
                .as_ref()
                .is_some_and(|current| current.number == place.number)
        })
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(ConnectionState::Closed),
            current: None,
            open_edits: 0,
        }
    }
}

impl Slot {
    /// `None` when nothing usable is there.
    fn join(&self, wanted: &Connection) -> Option<Claim> {
        let current = self.current.as_ref()?;
        if !is_same_session(&current.connection, wanted) {
            return None;
        }
        match &current.stage {
            Stage::Opening { attempt, .. } => attempt.as_ref()?.upgrade().map(Claim::Opening),
            Stage::Open(session) => match session.usage.readiness(self.open_edits) {
                Readiness::Ready => Some(Claim::Open(Arc::clone(session))),
                Readiness::Unchecked => Some(Claim::Unchecked(Arc::clone(session))),
                Readiness::Ended => None,
            },
        }
    }

    fn replace(&mut self, next: Option<Current>) {
        match std::mem::replace(&mut self.current, next).map(|current| current.stage) {
            Some(Stage::Opening { stop, .. }) => stop.cancel(),
            Some(Stage::Open(session)) => session.usage.end(Ending::Closed),
            None => {}
        }
    }

    fn touch(&self) {
        if let Some(Current {
            stage: Stage::Open(session),
            ..
        }) = &self.current
        {
            session.usage.touch();
        }
    }
}

/// Whether a session opened with one is right for the other. A new name or folder changes nothing.
pub(super) fn is_same_session(one: &Connection, other: &Connection) -> bool {
    let settings = |connection: &Connection| {
        (
            connection.engine.clone(),
            connection.target.clone(),
            connection.sign_in.clone(),
            connection.route.clone(),
            connection.tls.clone(),
        )
    };
    settings(one) == settings(other)
}
