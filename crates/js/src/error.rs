use std::time::Duration;

use datawicket_core::engine::EngineError;

use crate::position::Position;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScriptError {
    /// Not valid JavaScript, or an error the script did not catch. The message is for the
    /// user and never for a log, since a script can put data in it. There is no position when
    /// a script throws something other than an `Error`.
    #[error("{message}")]
    Thrown {
        message: String,
        position: Option<Position>,
    },
    #[error("the script waits for a promise that never settles")]
    NeverSettles,
    #[error("the script ran out of memory")]
    OutOfMemory,
    #[error("the script is too long")]
    SourceTooLong,
    /// Nothing ran. Threads of stopped scripts count for as long as they are stuck in a
    /// built-in that cannot be interrupted.
    #[error("too many scripts are running")]
    TooManyScripts,
    #[error("the script printed or returned too much")]
    TooMuchOutput,
    #[error("cancelled")]
    Cancelled,
    #[error("stopped after {0:?}")]
    TimedOut(Duration),
    #[error(transparent)]
    StoppedByHost(EngineError),
    #[error("the script engine failed")]
    EngineFailed,
}

impl ScriptError {
    /// Points at `offset` if it is an error of the script's with no place of its own.
    pub(crate) fn or_at(mut self, source: &str, offset: usize) -> Self {
        if let Self::Thrown { position, .. } = &mut self
            && position.is_none()
        {
            *position = Position::at(source, offset);
        }
        self
    }
}
