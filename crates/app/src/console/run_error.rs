use datawicket_core::engine::EngineError;
use datawicket_runtime::ConnectionError;

#[derive(Debug, Clone, thiserror::Error)]
pub enum RunError {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    /// What was allowed or answered in the tab was about another server or environment.
    #[error("the connection was changed")]
    ConnectionChanged,
    /// Nobody said how it ended.
    #[error("the run stopped without an answer")]
    NoAnswer,
}

impl RunError {
    /// Whether the server may still be at work.
    pub fn leaves_open(&self) -> bool {
        matches!(
            self,
            Self::NoAnswer
                | Self::Connection(ConnectionError::Engine(
                    EngineError::Lost | EngineError::StopUnconfirmed(_)
                ))
        )
    }

    /// Nothing was run, because the server connection of the tab was replaced.
    pub fn is_reconnected(&self) -> bool {
        matches!(
            self,
            Self::Connection(ConnectionError::Engine(EngineError::Reconnected))
        )
    }
}

impl From<EngineError> for RunError {
    fn from(error: EngineError) -> Self {
        Self::Connection(error.into())
    }
}
