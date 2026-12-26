use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::connection::TabId;

/// The number of the session in which the tab may have opened a transaction.
type Mark = Arc<Mutex<Option<u64>>>;

/// The tabs that may have a transaction open. The engines cannot say, so this errs on that side.
/// They outlive the session, until somebody was told that the transaction did not.
#[derive(Clone, Default)]
pub(super) struct Marks(Arc<Mutex<HashMap<TabId, Mark>>>);

/// As one session sees them.
pub(super) struct Tabs {
    pub marks: Marks,
    pub session: u64,
}

/// Runs keep the one they started with, so one that was cut short by closing its tab cannot mark
/// the tab again.
#[derive(Clone)]
pub(super) struct Tab {
    mark: Mark,
    session: u64,
}

impl Marks {
    pub(super) fn has(&self, tab: TabId) -> bool {
        let marks = locked(&self.0);
        marks.get(&tab).is_some_and(|mark| locked(mark).is_some())
    }

    /// Unless it is from the session that is open. Gives back whether there was one.
    pub(super) fn forget(&self, (tab, open): (TabId, Option<u64>)) -> bool {
        let marks = locked(&self.0);
        let forgotten = marks
            .get(&tab)
            .and_then(|mark| locked(mark).take_if(|session| Some(*session) != open));
        forgotten.is_some()
    }
}

impl Tabs {
    pub(super) fn get(&self, tab: TabId) -> Tab {
        Tab {
            mark: Arc::clone(locked(&self.marks.0).entry(tab).or_default()),
            session: self.session,
        }
    }

    pub(super) fn closed(&self, tab: TabId) {
        locked(&self.marks.0).remove(&tab);
    }

    /// In this session.
    pub(super) fn may_have_a_transaction(&self) -> bool {
        let marks = locked(&self.marks.0);
        marks
            .values()
            .any(|mark| *locked(mark) == Some(self.session))
    }
}

impl Tab {
    pub(super) fn mark(&self) {
        let mut mark = locked(&self.mark);
        // A run of an earlier session can come late.
        *mark = (*mark).max(Some(self.session));
    }

    pub(super) fn is_left_behind(&self) -> bool {
        locked(&self.mark).is_some_and(|session| session < self.session)
    }
}

/// Nothing in here can be left half changed by a panic.
fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}
