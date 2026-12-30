use std::sync::Arc;

use datawicket_aws::AwsError;
use datawicket_core::{
    connection::{ConnectionId, EngineId},
    engine::{EngineError, SpecError},
};
use datawicket_secrets::SecretsError;
use datawicket_store::StoreError;
use datawicket_tunnel::TunnelError;

use super::Step;

/// Why a connection could not be opened. Everyone who waited for the same attempt gets a copy.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ConnectionError {
    /// Deleted, or changed outside the app.
    #[error(transparent)]
    Store(Arc<StoreError>),
    #[error("this version of the app does not know the database type {}", .0.0)]
    UnknownEngine(EngineId),
    #[error(transparent)]
    Settings(#[from] SpecError),
    /// Of a pair, this can be the reader.
    #[error("no password is saved for this connection")]
    NoPassword(ConnectionId),
    #[error(transparent)]
    Secrets(Arc<SecretsError>),
    #[error(transparent)]
    Aws(#[from] AwsError),
    /// Several of these need something from the person, such as accepting a host key.
    #[error(transparent)]
    Tunnel(Arc<TunnelError>),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("the connection was closed or changed while it was opening")]
    ClosedWhileOpening,
}

impl ConnectionError {
    /// Which step of opening went wrong. `None` when it did not get that far.
    pub fn step(&self) -> Option<Step> {
        if self.expired_profile().is_some() {
            return Some(Step::AwsSession);
        }
        match self {
            Self::Store(_)
            | Self::UnknownEngine(_)
            | Self::Settings(_)
            | Self::ClosedWhileOpening => None,
            Self::Aws(AwsError::MissingRegion | AwsError::Signing)
            | Self::NoPassword(_)
            | Self::Secrets(_) => Some(Step::SignIn),
            Self::Aws(
                AwsError::SessionExpired { .. }
                | AwsError::Broken { .. }
                | AwsError::SignInFailed { .. }
                | AwsError::SignInTimedOut(_)
                | AwsError::MissingTool(_),
            ) => Some(Step::AwsSession),
            Self::Tunnel(_) => Some(Step::Tunnel),
            Self::Engine(error) => Some(failed_step(error)),
        }
    }

    /// The AWS profile to sign in to before trying again.
    pub fn expired_profile(&self) -> Option<&str> {
        if let Self::Tunnel(error) = self
            && let TunnelError::AwsSessionExpired { profile } = &**error
        {
            return Some(profile);
        }
        match self {
            Self::Aws(AwsError::SessionExpired { profile })
            | Self::Engine(EngineError::AwsSessionExpired { profile }) => Some(profile),
            Self::Store(_)
            | Self::UnknownEngine(_)
            | Self::Settings(_)
            | Self::NoPassword(_)
            | Self::Secrets(_)
            | Self::Aws(_)
            | Self::Tunnel(_)
            | Self::Engine(_)
            | Self::ClosedWhileOpening => None,
        }
    }
}

fn failed_step(error: &EngineError) -> Step {
    match error {
        EngineError::Certificate { .. } => Step::Certificate,
        EngineError::Unreachable { .. }
        | EngineError::SignInRefused
        | EngineError::AwsSessionExpired { .. }
        | EngineError::MissingTool(_)
        | EngineError::Cancelled
        | EngineError::TimedOut(_)
        | EngineError::Refused(_)
        | EngineError::Query { .. }
        | EngineError::EditConflict { .. }
        | EngineError::PartlySaved { .. }
        | EngineError::Unsupported(_)
        | EngineError::Lost
        | EngineError::Reconnected
        | EngineError::StopUnconfirmed(_)
        | EngineError::Driver(_) => Step::SignIn,
    }
}

impl From<StoreError> for ConnectionError {
    fn from(error: StoreError) -> Self {
        Self::Store(Arc::new(error))
    }
}

impl From<SecretsError> for ConnectionError {
    fn from(error: SecretsError) -> Self {
        Self::Secrets(Arc::new(error))
    }
}

impl From<TunnelError> for ConnectionError {
    fn from(error: TunnelError) -> Self {
        Self::Tunnel(Arc::new(error))
    }
}
