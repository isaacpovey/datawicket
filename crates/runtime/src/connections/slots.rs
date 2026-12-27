use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::connection::{Connection, TabId};
use futures_util::future::{BoxFuture, Shared, WeakShared};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{
    ConnectionError, ConnectionState, SessionKey, Step,
    opening::Settings,
    session::OwnedSession,
    state::Ending,
    tabs::{Marks, Tabs},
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
    closes: u64,
    marks: Marks,
}

/// One attempt and the session it leads to. Whatever comes after it has another number, so an
/// attempt that finishes late finds that the slot is no longer its own.
#[derive(Debug, Clone, Copy)]
pub(super) struct AttemptId {
    pub key: SessionKey,
    number: u64,
}

struct Current {
    number: u64,
    settings: Settings,
    stage: Stage,
}

enum Stage {
    Opening {
        attempt: Option<WeakShared<Opening>>,
        stop: CancellationToken,
    },
    Open(Arc<OwnedSession>),
}

/// Whoever wants a session, from before anything was loaded for it.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    key: SessionKey,
    /// How often the slot had been closed by then.
    closes: u64,
}

pub(super) struct Wanted {
    pub asked: Asked,
    pub settings: Settings,
}

pub(super) struct Begun {
    pub attempt: Attempt,
    pub stop: CancellationToken,
}

pub(super) enum Claim {
    Open(Arc<OwnedSession>),
    /// Open, but the Mac slept since the server last answered.
    Unchecked(Arc<OwnedSession>),
    Opening(Attempt),
    /// Closed after the caller asked.
    Closed,
}

/// The attempt was closed or replaced before it finished.
pub(super) struct TooLate;

impl Slots {
    /// Joins what is there if it reaches the same server, and otherwise replaces it with what
    /// `begin` makes.
    pub(super) fn claim(&self, wanted: Wanted, begin: impl FnOnce(AttemptId) -> Begun) -> Claim {
        let mut table = self.table();
        let number = table.attempts;
        table.attempts += 1;
        let Asked { key, closes } = wanted.asked;
        let slot = table.slots.entry(key).or_default();
        if slot.closes != closes {
            return Claim::Closed;
        }
        if let Some(claim) = slot.join(&wanted.settings) {
            return claim;
        }
        let Begun { attempt, stop } = begin(AttemptId { key, number });
        slot.replace(Some(Current {
            number,
            settings: wanted.settings,
            stage: Stage::Opening {
                attempt: attempt.downgrade(),
                stop,
            },
        }));
        Claim::Opening(attempt)
    }

    /// What is open, if it reaches the same server. Never touches an attempt to open it.
    pub(super) fn find_open(&self, key: SessionKey, settings: &Settings) -> Option<Claim> {
        let table = self.table();
        let slot = table.slots.get(&key)?;
        match slot.current.as_ref()?.stage {
            Stage::Opening { .. } => None,
            Stage::Open(_) => slot.join(settings),
        }
    }

    pub(super) fn report(&self, id: AttemptId, step: Step) {
        if let Some(slot) = self.table().slot_of(id) {
            slot.state.send_replace(ConnectionState::Opening(step));
        }
    }

    pub(super) fn open(&self, id: AttemptId, session: &Arc<OwnedSession>) -> Result<(), TooLate> {
        let mut table = self.table();
        let slot = table.slot_of(id).ok_or(TooLate)?;
        slot.current = slot.current.take().map(|current| Current {
            stage: Stage::Open(Arc::clone(session)),
            ..current
        });
        slot.state.send_replace(ConnectionState::Open);
        Ok(())
    }

    /// Frees the slot, unless something else has it by now.
    pub(super) fn leave(&self, id: AttemptId, state: ConnectionState) {
        if let Some(slot) = self.table().slot_of(id) {
            slot.current = None;
            slot.state.send_replace(state);
        }
    }

    /// Frees the slot of an attempt that led to nothing.
    pub(super) fn abandon(&self, id: AttemptId) {
        if let Some(slot) = self.table().slot_of(id)
            && let Some(Current {
                stage: Stage::Opening { .. },
                ..
            }) = slot.current
        {
            slot.current = None;
            slot.state.send_replace(ConnectionState::Closed);
        }
    }

    /// Ends what is open or opening, unless it was closed since and may be something newer.
    pub(super) fn end(&self, asked: Asked, state: ConnectionState) {
        if let Some(slot) = self.table().slots.get_mut(&asked.key)
            && slot.closes == asked.closes
        {
            slot.end(state);
        }
    }

    /// Also counts for whoever asked to open it and is not in the slot yet.
    pub(super) fn close(&self, key: SessionKey) {
        if let Some(slot) = self.table().slots.get_mut(&key) {
            slot.closes += 1;
            slot.end(ConnectionState::Closed);
        }
    }

    pub(super) fn ask(&self, key: SessionKey) -> Asked {
        let closes = self.table().slots.entry(key).or_default().closes;
        Asked { key, closes }
    }

    pub(super) fn state(&self, key: SessionKey) -> watch::Receiver<ConnectionState> {
        self.table().slots.entry(key).or_default().state.subscribe()
    }

    pub(super) fn marks(&self, key: SessionKey) -> Marks {
        self.table().slots.entry(key).or_default().marks.clone()
    }

    /// Forgets the transaction that a tab may have had, unless its session is still open.
    pub(super) fn was_told(&self, (key, tab): (SessionKey, TabId)) -> bool {
        let mut table = self.table();
        let slot = table.slots.entry(key).or_default();
        slot.marks.forget((tab, slot.open_session()))
    }

    pub(super) fn tabs(&self, id: AttemptId) -> Tabs {
        Tabs {
            marks: self.marks(id.key),
            session: id.number,
        }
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

    /// Nothing in here can be left half changed by a panic.
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Table {
    /// `None` once something else took the slot.
    fn slot_of(&mut self, id: AttemptId) -> Option<&mut Slot> {
        self.slots.get_mut(&id.key).filter(|slot| {
            slot.current
                .as_ref()
                .is_some_and(|current| current.number == id.number)
        })
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(ConnectionState::Closed),
            current: None,
            open_edits: 0,
            closes: 0,
            marks: Marks::default(),
        }
    }
}

impl Slot {
    /// `None` when nothing usable is there.
    fn join(&self, wanted: &Settings) -> Option<Claim> {
        let current = self.current.as_ref()?;
        if !current.settings.matches(wanted) {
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

    fn open_session(&self) -> Option<u64> {
        let current = self.current.as_ref()?;
        match &current.stage {
            Stage::Open(session) if !session.usage.has_ended() => Some(current.number),
            Stage::Open(_) | Stage::Opening { .. } => None,
        }
    }

    fn replace(&mut self, next: Option<Current>) {
        match std::mem::replace(&mut self.current, next).map(|current| current.stage) {
            Some(Stage::Opening { stop, .. }) => stop.cancel(),
            Some(Stage::Open(session)) => session.usage.end(Ending::Closed),
            None => {}
        }
    }

    fn end(&mut self, state: ConnectionState) {
        self.replace(None);
        self.state.send_replace(state);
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
    // Every field by name, so that a new one has to be sorted into one of the two groups.
    let Connection {
        id: _,
        folder: _,
        position: _,
        name: _,
        environment: _,
        engine,
        read_only,
        target,
        sign_in,
        route,
        tls,
    } = one;
    *engine == other.engine
        && *read_only == other.read_only
        && *target == other.target
        && *sign_in == other.sign_in
        && *route == other.route
        && *tls == other.tls
}
