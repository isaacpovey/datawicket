use datawicket_core::engine::EngineError;
use tokio::task::JoinError;

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    /// `code` is Apple's `OSStatus`.
    #[error("the Keychain refused or failed (error {code})")]
    Keychain { code: i32 },
    #[error("the saved secret is not in the expected form")]
    Damaged,
    #[error("no password is saved for this connection")]
    NoPassword,
    #[error("the system gave no random numbers")]
    NoRandomness,
    #[error("reading or saving the secret was stopped")]
    Stopped(#[from] JoinError),
}

impl From<SecretsError> for EngineError {
    fn from(error: SecretsError) -> Self {
        Self::Driver(error.to_string())
    }
}
