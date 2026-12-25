use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use datawicket_core::{
    engine::Before,
    operation::{Operation, Risk},
};

use super::{
    covers::{Covers, WhyAsked},
    error::Failure,
    outcome::{Change, ChangeEnding, Changes, DenyReason},
    question::{AskedOperation, Extent, Known, OperationPreview},
};

const LISTED_CHANGES: usize = 100;
const LISTED_SOURCE_BYTES: usize = 1024;
const NEEDED_SOURCE_BYTES: usize = 64 * 1024;

/// What one run was allowed to do, and why it had to stop. The gate writes here before it lets
/// an operation through, because the events that tell about it can get lost when a run ends.
pub(super) struct Journal {
    covers: Covers,
    changes: Changes,
    /// How many changes the engine said it started. [`Session::run`] promises that they start in
    /// the order they were admitted.
    ///
    /// [`Session::run`]: datawicket_core::engine::Session::run
    started: usize,
    /// Which listed change an operation of the engine is.
    places: HashMap<usize, usize>,
    /// The last operation of each risk.
    admitted: BTreeMap<Risk, AskedOperation>,
    /// What came before the next operation.
    before: Before,
    /// The highest risk it was started for or asked about.
    reached: Risk,
    halt: Option<Halt>,
    ending: Ending,
}

#[derive(PartialEq, Eq)]
enum Ending {
    StillRuns,
    /// The engine said it finished, or gave up on it. One that goes on anyway gets nowhere.
    Over,
}

/// Why the broker stopped a run.
#[derive(Debug, Clone)]
pub(super) enum Halt {
    Denied(DenyReason),
    NeedsApproval {
        needed: Box<AskedOperation>,
        why: WhyAsked,
    },
    /// After this much time.
    TimedOut(Duration),
    /// The agent is no longer there.
    Left,
    /// The access could not be checked.
    Failed(Failure),
}

/// What is left of a run.
pub(super) struct Closed {
    pub halt: Option<Halt>,
    pub changes: Changes,
    pub reached: Risk,
    pub sent: Sent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    Nothing,
    Something,
}

impl Journal {
    pub(super) fn new(covers: Covers) -> Self {
        Self {
            covers,
            changes: Changes::default(),
            started: 0,
            places: HashMap::new(),
            admitted: BTreeMap::new(),
            before: Before::OnlyReads,
            reached: covers.risk(),
            halt: None,
            ending: Ending::StillRuns,
        }
    }

    pub(super) fn admit(&mut self, operation: &Operation) {
        self.admitted.insert(operation.risk, self.needed(operation));
        self.before = self.before.and_then(operation);
        if !self.covers.may_change(operation) {
            return;
        }
        if self.changes.listed.len() == LISTED_CHANGES {
            self.changes.more += 1;
            return;
        }
        self.changes.listed.push(Change {
            operation: with_source_up_to(LISTED_SOURCE_BYTES, operation),
            ending: ChangeEnding::MayHaveRun,
        });
    }

    pub(super) fn started(&mut self, (index, operation): (usize, &Operation)) {
        if self.covers.may_change(operation) {
            // One that fails is never done, and a script can go on after any number of those.
            if self.started < LISTED_CHANGES {
                self.places.insert(index, self.started);
            }
            self.started += 1;
        }
    }

    pub(super) fn done(&mut self, (index, affected): (usize, Option<u64>)) {
        let place = self.places.remove(&index);
        if let Some(change) = place.and_then(|place| self.changes.listed.get_mut(place)) {
            change.ending = ChangeEnding::Done { affected };
        }
    }

    /// Only the first reason counts.
    pub(super) fn halt(&mut self, reason: Halt) {
        self.halt.get_or_insert(reason);
    }

    pub(super) fn lets_nothing_through(&self) -> bool {
        self.halt.is_some() || self.ending == Ending::Over
    }

    pub(super) fn admitted(&self) -> Vec<AskedOperation> {
        self.admitted.values().cloned().collect()
    }

    /// The gate looks at this one now, whatever comes of it.
    pub(super) fn reach(&mut self, risk: Risk) {
        self.reached = self.reached.max(risk);
    }

    /// The next operation, for when the person has to be asked about it. Its source can be as long
    /// as a script likes.
    pub(super) fn needed(&self, operation: &Operation) -> AskedOperation {
        AskedOperation {
            operation: with_source_up_to(NEEDED_SOURCE_BYTES, operation),
            known: Known::FromRunningIt,
            extent: match operation.source.len() <= NEEDED_SOURCE_BYTES {
                true => Extent::Whole,
                false => Extent::Cut,
            },
            before: self.before,
            preview: OperationPreview::Awaited,
        }
    }

    pub(super) fn close(&mut self) -> Closed {
        self.ending = Ending::Over;
        Closed {
            halt: self.halt.clone(),
            changes: std::mem::take(&mut self.changes),
            reached: self.reached,
            sent: match self.admitted.is_empty() {
                true => Sent::Nothing,
                false => Sent::Something,
            },
        }
    }
}

fn with_source_up_to(most: usize, operation: &Operation) -> Operation {
    let end = operation.source.floor_char_boundary(most);
    Operation {
        summary: operation.summary.clone(),
        source: operation.source[..end].to_owned(),
        risk: operation.risk,
        objects: operation.objects.clone(),
        traits: operation.traits.clone(),
    }
}

#[cfg(test)]
impl Journal {
    /// How many operations it has kept anything of.
    pub(super) fn kept(&self) -> usize {
        self.places.len() + self.admitted.len() + self.changes.listed.len()
    }
}
