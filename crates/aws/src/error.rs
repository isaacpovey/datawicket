use std::time::Duration;

use datawicket_core::engine::EngineError;

/// Holds no text from AWS or from a `credential_process`, because that can contain secrets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AwsError {
    #[error("the AWS session for {profile} has expired")]
    SessionExpired { profile: String },
    #[error("the AWS profile {profile} cannot be used: {fault}")]
    Broken {
        profile: String,
        fault: ProfileFault,
    },
    #[error("the AWS region is missing")]
    MissingRegion,
    #[error("the RDS sign-in token could not be made")]
    Signing,
    #[error("the AWS sign-in for {profile} did not finish")]
    SignInFailed { profile: String },
    #[error("the AWS sign-in was not finished within {0:?}")]
    SignInTimedOut(Duration),
    #[error("{0} is not installed")]
    MissingTool(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProfileFault {
    #[error("the AWS config or credentials file has a mistake in it")]
    Files,
    #[error("there is no such profile")]
    Missing,
    #[error("its settings are incomplete, contradict each other or are not supported")]
    Settings,
    #[error("its credential_process failed")]
    Process,
    #[error("AWS could not be reached or gave no keys")]
    NoKeys,
    #[error("getting its keys took too long")]
    TimedOut,
}

impl From<AwsError> for EngineError {
    fn from(error: AwsError) -> Self {
        match error {
            AwsError::SessionExpired { profile } => Self::AwsSessionExpired { profile },
            AwsError::MissingTool(tool) => Self::MissingTool(tool),
            AwsError::SignInTimedOut(limit) => Self::TimedOut(limit),
            AwsError::Broken { .. }
            | AwsError::MissingRegion
            | AwsError::Signing
            | AwsError::SignInFailed { .. } => Self::Driver(error.to_string()),
        }
    }
}
