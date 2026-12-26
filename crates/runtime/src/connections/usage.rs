use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::{connection::TabId, engine::EngineError};
use time::OffsetDateTime;
use tokio::{sync::SetOnce, time::Instant};

use super::{
    Clock,
    state::Ending,
    tabs::{Tab, Tabs},
};

pub(super) const IDLE_LIMIT: Duration = Duration::from_secs(15 * 60);
/// More than a clock correction. A shorter sleep does not break a connection.
const NOTICEABLE_SLEEP: Duration = Duration::from_secs(10);

/// When a session was used, and whether it may still be.
pub(super) struct Usage {
    clock: Arc<dyn Clock>,
    record: Mutex<Record>,
    ending: SetOnce<Ending>,
}

struct Record {
    in_progress: usize,
    tabs: Tabs,
    last_use: Moment,
    last_answer: Moment,
}

/// `Instant` stands still while the Mac sleeps and the time of day does not, so together they
/// tell how long it slept.
#[derive(Clone, Copy)]
struct Moment {
    time_of_day: OffsetDateTime,
    awake: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Readiness {
    Ready,
    /// The Mac slept since the server last answered.
    Unchecked,
    Ended,
}

impl Usage {
    pub(super) fn new((clock, tabs): (Arc<dyn Clock>, Tabs)) -> Self {
        let now = Moment::now(clock.as_ref());
        Self {
            clock,
            record: Mutex::new(Record {
                in_progress: 0,
                tabs,
                last_use: now,
                last_answer: now,
            }),
            ending: SetOnce::new(),
        }
    }

    /// The timers stand still while the Mac sleeps, so this checks the idle limit too.
    pub(super) fn readiness(&self, open_edits: usize) -> Readiness {
        let now = self.now();
        let mut record = self.record();
        if record.idle_time_left(now, open_edits).is_zero() {
            self.end(Ending::Closed);
        }
        if self.ending.initialized() {
            return Readiness::Ended;
        }
        if now.asleep_since(record.last_answer) > NOTICEABLE_SLEEP {
            return Readiness::Unchecked;
        }
        record.last_use = now;
        Readiness::Ready
    }

    /// How long the session may stay unused before it has to end. Zero once it did.
    pub(super) fn end_if_idle(&self, open_edits: usize) -> Duration {
        let now = self.now();
        let record = self.record();
        let left = record.idle_time_left(now, open_edits);
        if left.is_zero() {
            // While the record is locked, so nobody can start using it in between.
            self.end(Ending::Closed);
        }
        left
    }

    pub(super) fn begin(self: &Arc<Self>) -> Result<InUse, EngineError> {
        let now = self.now();
        let mut record = self.record();
        if self.ending.initialized() {
            return Err(EngineError::Lost);
        }
        record.in_progress += 1;
        record.last_use = now;
        Ok(InUse {
            usage: Arc::clone(self),
            tab: None,
        })
    }

    /// For what a tab asks. It is refused once if a transaction that it may have had is gone with
    /// an earlier session, and it did not hear so.
    pub(super) fn begin_in(self: &Arc<Self>, tab: TabId) -> Result<InUse, EngineError> {
        let tab = self.tab(tab);
        let mut using = self.begin().inspect_err(|_| tab.clear())?;
        if tab.takes_mark_of_an_earlier_session() {
            return Err(EngineError::Reconnected);
        }
        using.tab = Some(tab);
        Ok(using)
    }

    pub(super) fn touch(&self) {
        let now = self.now();
        self.record().last_use = now;
    }

    pub(super) fn tab(&self, tab: TabId) -> Tab {
        self.record().tabs.get(tab)
    }

    pub(super) fn tab_closed(&self, tab: TabId) {
        let now = self.now();
        let mut record = self.record();
        record.tabs.closed(tab);
        record.last_use = now;
    }

    /// Only the first call counts.
    pub(super) fn end(&self, ending: Ending) {
        self.ending.set(ending).unwrap_or(());
    }

    pub(super) fn is_lost(&self) -> bool {
        self.ending.get() == Some(&Ending::Lost)
    }

    pub(super) async fn ended(&self) -> Ending {
        *self.ending.wait().await
    }

    fn now(&self) -> Moment {
        Moment::now(self.clock.as_ref())
    }

    /// Nothing in here can be left half changed by a panic.
    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Record {
    /// While something keeps it open, the whole limit is left.
    fn idle_time_left(&self, now: Moment, open_edits: usize) -> Duration {
        let in_transaction = self.tabs.may_have_a_transaction();
        match (self.in_progress, open_edits, in_transaction) {
            (0, 0, false) => IDLE_LIMIT.saturating_sub(now.since(self.last_use)),
            _ => IDLE_LIMIT,
        }
    }
}

impl Moment {
    fn now(clock: &dyn Clock) -> Self {
        Self {
            time_of_day: clock.now(),
            awake: Instant::now(),
        }
    }

    fn asleep_since(&self, earlier: Self) -> Duration {
        let passed = self.time_of_day - earlier.time_of_day;
        // Negative when the clock was set back.
        Duration::try_from(passed)
            .unwrap_or(Duration::ZERO)
            .saturating_sub(self.awake - earlier.awake)
    }

    fn since(&self, earlier: Self) -> Duration {
        self.awake - earlier.awake + self.asleep_since(earlier)
    }
}

/// Keeps a session from counting as idle.
pub(super) struct InUse {
    usage: Arc<Usage>,
    /// Who hears how it ended.
    tab: Option<Tab>,
}

impl InUse {
    pub(super) fn finish<T>(self, outcome: &Result<T, EngineError>) {
        match outcome {
            Ok(_) => self.usage.record().last_answer = self.usage.now(),
            Err(EngineError::Lost | EngineError::StopUnconfirmed(_)) => {
                self.usage.end(Ending::Lost);
                if let Some(tab) = &self.tab {
                    tab.clear();
                }
            }
            Err(_) => {}
        }
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        let now = self.usage.now();
        let mut record = self.usage.record();
        record.in_progress -= 1;
        record.last_use = now;
    }
}
