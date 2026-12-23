use std::time::Duration;

use datawicket_core::engine::EngineError;

/// A place in the script as the user wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Counted from 1.
    pub line: usize,
    /// Counted from 1, in characters.
    pub column: usize,
    /// In bytes from the start of the source.
    pub offset: usize,
}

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
    /// Valid JavaScript, but its statements cannot be told apart to report their results.
    #[error("cannot tell where each statement ends. Add semicolons")]
    UnclearStatements,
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
