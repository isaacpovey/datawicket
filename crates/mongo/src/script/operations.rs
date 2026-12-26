use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::{
    engine::{EngineError, Limits, Returned, RunEvent},
    operation::Operation,
    value::Value,
};
use datawicket_js::HostError;

use super::{events::Events, run::stop};

/// What the operations of one run may keep together of what they returned.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
const SHOWN_SOURCE_BYTES: usize = 64 * 1024;

/// The operations of one run, and what to say about each once it ends.
pub(super) struct Operations {
    events: Arc<Events>,
    ledger: Mutex<Ledger>,
}

struct Ledger {
    next: usize,
    room: usize,
    open: BTreeMap<usize, OpenOperation>,
    is_closed: bool,
}

#[derive(Default)]
struct OpenOperation {
    affected: Option<u64>,
    took: Duration,
    count: u64,
    values: Vec<Value>,
}

impl Operations {
    pub(super) fn reporting_to(events: Arc<Events>, limits: Limits) -> Self {
        Self {
            events,
            ledger: Mutex::new(Ledger {
                next: 0,
                // Without a limit the run is for a file, and nobody looks at its operations
                room: limits.bytes.map_or(0, |_| KEPT_BYTES),
                open: BTreeMap::new(),
                is_closed: false,
            }),
        }
    }

    /// An operation that nobody can be told about does not start, and neither does one whose run
    /// was cancelled while the gate looked at it.
    pub(super) async fn start(&self, mut operation: Operation) -> Result<usize, HostError> {
        operation.source = shown(operation.source);
        let cancelled = || stop(EngineError::Cancelled);
        let room = self.events.room().await;
        let room = room
            .filter(|_| !self.events.is_cancelled())
            .ok_or_else(cancelled)?;
        let mut ledger = self.ledger();
        if ledger.is_closed {
            return Err(cancelled());
        }
        let index = ledger.next;
        ledger.next += 1;
        ledger.open.insert(index, OpenOperation::default());
        room.send(RunEvent::Started {
            index,
            operation,
            on: None,
        });
        Ok(index)
    }

    /// Lets no other operation start. A script that ran out of time can still be busy with one.
    pub(super) fn close(&self) {
        self.ledger().is_closed = true;
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.events.is_cancelled()
    }

    /// Counts a value that the script gets, and keeps it if there is room.
    pub(super) fn returned(&self, index: usize, value: &Value) {
        let mut ledger = self.ledger();
        let Ledger { room, open, .. } = &mut *ledger;
        let Some(operation) = open.get_mut(&index) else {
            return;
        };
        let has_all = u64::try_from(operation.values.len()) == Ok(operation.count);
        operation.count += 1;
        if let Some(left) = room.checked_sub(value.size()).filter(|_| has_all) {
            *room = left;
            operation.values.push(value.clone());
        }
    }

    pub(super) fn took(&self, index: usize, time: Duration) {
        if let Some(operation) = self.ledger().open.get_mut(&index) {
            operation.took += time;
        }
    }

    pub(super) fn affected(&self, index: usize, count: Option<u64>) {
        if let Some(operation) = self.ledger().open.get_mut(&index) {
            operation.affected = count;
        }
    }

    pub(super) async fn done(&self, index: usize) {
        // The script can be ended during the wait. Then this is still open, and told later.
        let room = self.events.room().await;
        let operation = self.ledger().open.remove(&index);
        if let (Some(room), Some(operation)) = (room, operation) {
            room.send(operation.done(index));
        }
    }

    /// Nothing more is said about it.
    pub(super) fn failed(&self, index: usize) {
        self.ledger().open.remove(&index);
    }

    /// For cursors that the script did not read to the end.
    pub(super) async fn close_all(&self) {
        let open = std::mem::take(&mut self.ledger().open);
        for (index, operation) in open {
            self.events.tell(operation.done(index)).await;
        }
    }

    /// Nothing in here can be left half changed by a panic.
    fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whoever approved the operation saw all of it. A log of it is not read to the end.
fn shown(source: String) -> String {
    if source.len() <= SHOWN_SOURCE_BYTES {
        return source;
    }
    let end = source.floor_char_boundary(SHOWN_SOURCE_BYTES);
    let hidden = source.len() - end;
    format!("{} … and {hidden} bytes more", &source[..end])
}

impl OpenOperation {
    fn done(self, index: usize) -> RunEvent {
        RunEvent::OperationDone {
            index,
            affected: self.affected,
            took: self.took,
            returned: Some(Returned {
                count: self.count,
                values: self.values,
            }),
        }
    }
}
