use std::{num::NonZeroU64, time::Duration};

use datawicket_core::engine::Limits;

use super::{AgentRequest, BrokerError};

const LONGEST_SOURCE: usize = 1024 * 1024;
/// In characters. For what an agent and a person write to each other.
const LONGEST_TEXT: usize = 1000;
pub(crate) const MOST_ROWS: NonZeroU64 = NonZeroU64::MIN.saturating_add(199);
const MOST_BYTES: NonZeroU64 = NonZeroU64::MIN.saturating_add(100 * 1024 - 1);
/// For a whole run, and for opening a connection and reading a source before one.
pub(super) const MOST_TIME: Duration = Duration::from_mins(5);
/// Only of what is known beforehand. A script that sends more is not stopped, because that would
/// leave half of its changes.
pub(super) const MOST_OPERATIONS: usize = 1000;

/// An agent cannot choose one yet, so everything uses the connection's own. For the run and for its
/// previews, which would otherwise count somewhere else.
pub(super) const DATABASE: Option<String> = None;

pub(super) fn is_short_enough(text: &str) -> bool {
    text.chars().count() <= LONGEST_TEXT
}

impl AgentRequest {
    pub(super) fn within_limits(self) -> Result<Self, BrokerError> {
        if self.source.len() > LONGEST_SOURCE {
            return Err(BrokerError::SourceTooLong);
        }
        if !is_short_enough(&self.reason) {
            return Err(BrokerError::ReasonTooLong);
        }
        let Limits { rows, bytes, time } = self.limits;
        let limits = Limits {
            rows: rows.min(MOST_ROWS),
            bytes: Some(bytes.map_or(MOST_BYTES, |bytes| bytes.min(MOST_BYTES))),
            time: time.min(MOST_TIME),
        };
        Ok(Self { limits, ..self })
    }
}
