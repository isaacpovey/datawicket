use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::{
    engine::{Returned, RunEvent},
    operation::Operation,
    value::Value,
};
use tokio::sync::mpsc::Sender;

/// What the operations of one run may keep together of what they returned.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
const SHOWN_SOURCE_BYTES: usize = 64 * 1024;

/// The operations of one run, and what to say about each once it ends.
pub(super) struct Operations {
    events: Sender<RunEvent>,
    ledger: Mutex<Ledger>,
}

struct Ledger {
    next: usize,
    room: usize,
    open: BTreeMap<usize, OpenOperation>,
}

#[derive(Default)]
struct OpenOperation {
    affected: Option<u64>,
    took: Duration,
    count: u64,
    values: Vec<Value>,
}

impl Operations {
    pub(super) fn reporting_to(events: Sender<RunEvent>) -> Self {
        Self {
            events,
            ledger: Mutex::new(Ledger {
                next: 0,
                room: KEPT_BYTES,
                open: BTreeMap::new(),
            }),
        }
    }

    pub(super) async fn start(&self, mut operation: Operation) -> usize {
        operation.source = shown(operation.source);
        let index = {
            let mut ledger = self.ledger();
            let index = ledger.next;
            ledger.next += 1;
            ledger.open.insert(index, OpenOperation::default());
            index
        };
        self.report(RunEvent::Started { index, operation }).await;
        index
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
        let operation = self.ledger().open.remove(&index);
        if let Some(operation) = operation {
            self.report(operation.done(index)).await;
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
            self.report(operation.done(index)).await;
        }
    }

    async fn report(&self, event: RunEvent) {
        // Without a reader the run is cancelled, and there is nobody left to tell
        drop(self.events.send(event).await);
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
