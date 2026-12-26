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
    /// Whether the operation that started last is one of them.
    is_last: bool,
    /// Of those that are done. `None` while none is.
    rows: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The server may still be changing data.
    Unknown,
    /// With what there is to say about it.
    Known(Option<String>),
}

impl Changes {
    pub fn take(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Started { operation, .. } => {
                self.is_last = !operation.is_plain_read();
                self.has_started |= self.is_last;
            }
            RunEvent::OperationDone { affected, .. } if self.is_last => {
                *self.rows.get_or_insert(0) += affected.unwrap_or(0);
            }
            RunEvent::OperationDone { .. }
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
            Ending::Finished(_) => Some(match self.rows {
                None | Some(0) => "finished".to_owned(),
                Some(rows) => format!("finished and {}", changed(rows)),
            }),
            Ending::Cancelled => self.rows.map(|rows| match rows {
                0 => "was cancelled after part of it was done".to_owned(),
                rows => format!("was cancelled after it {}", changed(rows)),
            }),
            Ending::Failed(error) => {
                let reason = one_line(&Problem::of_run(error).message);
                Some(format!("failed: {reason}"))
            }
        };
        Outcome::Known(words.map(|words| format!("The run before this one {words}")))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::{
        engine::Stop,
        operation::{Operation, Risk},
    };

    use super::*;

    fn after(risk: Risk, error: impl Into<RunError>) -> Outcome {
        let mut changes = Changes::default();
        changes.take(&RunEvent::Started {
            index: 0,
            operation: Operation {
                summary: String::new(),
                source: String::new(),
                risk,
                objects: vec![],
                traits: BTreeSet::new(),
            },
        });
        changes.outcome((&Ending::from(error.into()), Returns::Rows))
    }

    #[test]
    fn a_change_that_failed_is_worth_saying() {
        let failure = || EngineError::Driver("no".to_owned());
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
}
