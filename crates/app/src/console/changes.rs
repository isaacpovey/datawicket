use std::collections::BTreeSet;

use datawicket_core::engine::{EngineError, Returns, RunEvent};
use datawicket_runtime::ConnectionError;

use super::{
    problem::Problem,
    results::Ending,
    run_error::RunError,
    words::{count, one_line},
};

/// What a run did to the data, for a person who sees the results of the next one.
#[derive(Debug, Default)]
pub struct Changes {
    has_started: bool,
    /// Those that started, until the engine says what became of them.
    open: BTreeSet<usize>,
    done: Done,
}

#[derive(Debug, Default, Clone, Copy)]
enum Done {
    #[default]
    Nothing,
    Rows(u64),
    /// The engine did not count all of it.
    Something,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The server may still be changing data.
    Unknown,
    /// The server is done, but what it was doing may have changed data.
    CutOff,
    /// With what there is to say about it.
    Known(Option<String>),
}

impl Changes {
    pub fn take(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Started { index, operation } if !operation.is_plain_read() => {
                self.has_started = true;
                self.open.insert(*index);
            }
            RunEvent::OperationDone {
                index, affected, ..
            } if self.open.remove(index) => self.done = self.done.and(*affected),
            RunEvent::OperationUndone { index } => {
                self.open.remove(index);
            }
            RunEvent::Started { .. }
            | RunEvent::OperationDone { .. }
            | RunEvent::Columns(_)
            | RunEvent::Rows(_)
            | RunEvent::Result { .. }
            | RunEvent::MoreItems(_)
            | RunEvent::Print(_)
            | RunEvent::Notice(_)
            | RunEvent::Finished(_) => {}
        }
    }

    pub fn outcome(&self, (ending, returns): (&Ending, Returns)) -> Outcome {
        if !self.has_started {
            return Outcome::Known(None);
        }
        let noun = match returns {
            Returns::Rows => "row",
            Returns::Documents => "document",
        };
        let changed = |rows| format!("changed {}", count(rows, noun));
        let words = match ending {
            Ending::Failed(RunError::NoAnswer)
            | Ending::Failed(RunError::Connection(ConnectionError::Engine(
                EngineError::Lost | EngineError::StopUnconfirmed(_),
            ))) => return Outcome::Unknown,
            // The last is for an answer that makes no sense.
            Ending::Cancelled
            | Ending::Failed(RunError::Connection(ConnectionError::Engine(
                EngineError::TimedOut(_) | EngineError::Driver(_),
            ))) if !self.open.is_empty() => return Outcome::CutOff,
            Ending::Finished(_) => Some(match self.done {
                Done::Nothing | Done::Rows(0) => "finished".to_owned(),
                Done::Rows(rows) => format!("finished and {}", changed(rows)),
                Done::Something => "finished and may have changed data".to_owned(),
            }),
            Ending::Cancelled => match self.done {
                Done::Nothing => None,
                Done::Rows(0) | Done::Something => {
                    Some("was cancelled after part of it was done".to_owned())
                }
                Done::Rows(rows) => Some(format!("was cancelled after it {}", changed(rows))),
            },
            Ending::Failed(error) => {
                let reason = one_line(&Problem::of_run(error).message);
                Some(format!("failed: {reason}"))
            }
        };
        Outcome::Known(words.map(|words| format!("The run before this one {words}")))
    }
}

impl Done {
    fn and(self, affected: Option<u64>) -> Self {
        match (self, affected) {
            (Self::Nothing, Some(rows)) => Self::Rows(rows),
            (Self::Rows(before), Some(rows)) => Self::Rows(before + rows),
            (Self::Something, _) | (_, None) => Self::Something,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use datawicket_core::{
        engine::{RunSummary, Stop},
        operation::{Operation, Risk},
    };

    use super::*;

    fn started((index, risk): (usize, Risk)) -> RunEvent {
        RunEvent::Started {
            index,
            operation: Operation {
                summary: String::new(),
                source: String::new(),
                risk,
                objects: vec![],
                traits: BTreeSet::new(),
            },
        }
    }

    fn done((index, affected): (usize, Option<u64>)) -> RunEvent {
        RunEvent::OperationDone {
            index,
            affected,
            took: Duration::ZERO,
            returned: None,
        }
    }

    fn after(risk: Risk, error: impl Into<RunError>) -> Outcome {
        outcome([started((0, risk))], &error.into().into())
    }

    fn outcome(events: impl IntoIterator<Item = RunEvent>, ending: &Ending) -> Outcome {
        let mut changes = Changes::default();
        for event in events {
            changes.take(&event);
        }
        changes.outcome((ending, Returns::Rows))
    }

    /// What is said once this has finished.
    fn finished(events: impl IntoIterator<Item = RunEvent>) -> String {
        let ending = Ending::Finished(RunSummary {
            returned: 0,
            truncated: false,
            took: Duration::ZERO,
        });
        let Outcome::Known(Some(said)) = outcome(events, &ending) else {
            panic!("nothing is said");
        };
        said
    }

    #[test]
    fn a_change_that_failed_is_worth_saying() {
        let failure = || EngineError::Query {
            message: "no".to_owned(),
            code: None,
            position: None,
        };
        assert!(matches!(
            after(Risk::Change, failure()),
            Outcome::Known(Some(_))
        ));
        assert_eq!(after(Risk::Read, failure()), Outcome::Known(None));
    }

    #[test]
    fn only_a_change_can_still_happen() {
        for error in [
            RunError::NoAnswer,
            EngineError::Lost.into(),
            EngineError::StopUnconfirmed(Stop::Cancelled).into(),
        ] {
            assert_eq!(after(Risk::Change, error.clone()), Outcome::Unknown);
            assert_eq!(after(Risk::Read, error), Outcome::Known(None));
        }
    }

    #[test]
    fn a_change_that_was_stopped_counts_unless_it_was_undone() {
        for error in [
            EngineError::Cancelled,
            EngineError::TimedOut(Duration::ZERO),
        ] {
            assert_eq!(after(Risk::Change, error.clone()), Outcome::CutOff);
            assert_eq!(after(Risk::Read, error.clone()), Outcome::Known(None));
            let undone = [
                started((0, Risk::Change)),
                RunEvent::OperationUndone { index: 0 },
            ];
            let ending = RunError::from(error).into();
            assert!(matches!(outcome(undone, &ending), Outcome::Known(_)));
        }
    }

    #[test]
    fn a_number_is_only_said_when_everything_was_counted() {
        let ten_and_one = |ten| {
            finished([
                started((0, Risk::Change)),
                done((0, ten)),
                started((1, Risk::Change)),
                done((1, Some(1))),
            ])
        };
        assert!(ten_and_one(Some(10)).contains("11"));
        assert!(!ten_and_one(None).contains('1'));
    }

    /// A cursor can be read to its end after other operations started.
    #[test]
    fn a_change_is_counted_whatever_started_after_it() {
        let said = finished([
            started((0, Risk::Change)),
            started((1, Risk::Read)),
            done((0, Some(7))),
            done((1, Some(20))),
        ]);
        assert!(said.contains('7'));
    }
}
