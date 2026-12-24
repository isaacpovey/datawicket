use std::io;

use tokio::task::JoinError;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("another copy of the app is already listening for agents")]
    AnotherCopy,
    #[error("the folder for the agent socket can be opened by other users")]
    SharedFolder,
    #[error("this copy of the app is not signed, so it cannot recognise its own bridge")]
    UnsignedApp,
    #[error("the agent socket could not be opened: {0}")]
    Socket(#[from] io::Error),
}

/// Why a connection was refused.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("the connection did not come from the DataWicket bridge")]
    NotOurBridge,
    #[error("the program that started the bridge has ended")]
    AgentGone,
    #[error("the agent became a different program while it was being identified")]
    ProcessChanged,
    #[error("there are too many shells between the bridge and the agent")]
    TooManyShells,
    #[error("the agent's code signature is missing or not valid")]
    InvalidSignature,
    #[error("the bridge was started by a macOS tool and not by an agent")]
    SystemTool,
    #[error("the agent's script could not be told from how it was started")]
    NoScript,
    #[error("the agent's script could not be read: {0}")]
    ScriptUnreadable(io::Error),
    #[error("the agent's script is too large")]
    ScriptTooLarge,
    #[error("the agent's script was changed after the agent started")]
    ScriptChanged,
    #[error("the agent could not be looked up: {0}")]
    Lookup(#[from] io::Error),
    #[error("the agent has too many connections already")]
    TooManyConnections,
    #[error("identifying the agent took too long")]
    TookTooLong,
    #[error("identifying the agent was stopped")]
    Stopped(#[from] JoinError),
}
