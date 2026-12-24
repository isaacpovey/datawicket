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
    /// Nothing ran.
    #[error("too many scripts are running")]
    TooManyScripts,
    #[error("the script printed or left more than 64 MiB")]
    TooMuchOutput,
    #[error("cancelled")]
    Cancelled,
    #[error("stopped after {0:?}")]
    TimedOut(Duration),
    #[error(transparent)]
    StoppedByHost(EngineError),
    /// The script's program crashed, or said something it never says while it works.
    #[error(
        "the program that ran the script crashed. What the script did before that is not undone"
    )]
    EngineFailed,
    #[error(transparent)]
    NotStarted(#[from] StartError),
}

/// Nothing ran, and no script will until this is put right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error(
        "the program that runs scripts is missing. Reinstall DataWicket, or run `cargo build -p datawicket-js` in a checkout"
    )]
    Missing,
    #[error("the program that runs scripts could not be started, or ended at once")]
    Failed,
    #[error(
        "the program that runs scripts belongs to another version. Restart DataWicket, or run `cargo build -p datawicket-js` in a checkout"
    )]
    OtherVersion,
    /// Only a debug build of the app goes on without it.
    #[error("the program that runs scripts is not in its sandbox. Reinstall DataWicket")]
    NotSandboxed,
}
