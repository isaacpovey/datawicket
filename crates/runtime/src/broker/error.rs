use std::{sync::Arc, time::Duration};

use datawicket_core::engine::{EngineError, Stop};
use datawicket_store::StoreError;

use super::outcome::DenyReason;
use crate::connections::ConnectionError;

/// What Postgres and MongoDB call an object that does not exist. Nothing about connecting has
/// these codes, unlike the one for a missing permission.
const MISSING_OBJECT: [&str; 2] = ["42P01", "NamespaceNotFound"];

/// Why a request ended without a result. Only for the person, because it can name hosts, files
/// and AWS profiles. Agents get an [`AgentFailure`].
#[derive(Debug, Clone, thiserror::Error)]
pub enum Failure {
    #[error(transparent)]
    Opening(ConnectionError),
    #[error(transparent)]
    Running(EngineError),
    #[error("the connection was changed or deleted after this was asked")]
    ConnectionChanged,
    #[error("too many statements in one request")]
    TooManyOperations,
    #[error(transparent)]
    Store(Arc<StoreError>),
}

/// What an agent hears of a [`Failure`]: what the server said about its own statement, and of
/// everything else only the kind.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentFailure {
    #[error("the app cannot connect to this database")]
    CannotConnect,
    #[error("the app cannot sign in to this database")]
    CannotSignIn,
    #[error("the user has to sign in to AWS again")]
    AwsSessionExpired,
    #[error("the connection was changed or deleted after this was asked")]
    ConnectionChanged,
    #[error("too many statements in one request")]
    TooManyOperations,
    /// `position` is a byte offset into the source.
    #[error("{message}")]
    Statement {
        message: String,
        code: Option<String>,
        position: Option<usize>,
    },
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("stopped after {0:?}")]
    TimedOut(Duration),
    #[error("cancelled")]
    Cancelled,
    /// So a change it was making may still happen.
    #[error("the database did not confirm that it stopped, so it may still be running")]
    StopUnconfirmed(Stop),
    #[error("the connection was lost")]
    Lost,
    #[error("something went wrong in the app")]
    Internal,
}

/// Why a call from an agent did not become a request, or has no answer.
#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    /// The app quits.
    #[error("the app is closing")]
    Ending,
    #[error("all agents are paused")]
    Paused,
    #[error("this agent is blocked")]
    Blocked,
    #[error("the person has been asked whether this agent may connect")]
    AwaitingConsent,
    #[error("the person is being asked about another agent first")]
    AnotherAgentIsAsking,
    #[error("the person did not answer whether this agent may connect")]
    ConsentExpired,
    #[error("the person answered whether this agent may connect, but that could not be saved")]
    ConsentNotSaved,
    /// Or about another version of the same program.
    #[error("the person was asked about this agent a short while ago")]
    AskedRecently,
    #[error("too many requests of this agent are running")]
    TooManyRunning,
    #[error("too many requests of this agent are waiting")]
    TooManyWaiting,
    #[error("the query is too long")]
    SourceTooLong,
    #[error("the reason is too long")]
    ReasonTooLong,
    /// Also for the request of another agent, and for one whose result is no longer kept.
    #[error("there is no such request any more, but it may have run")]
    UnknownRequest,
    #[error("denied")]
    Denied(DenyReason),
    #[error("reading this connection needs approval")]
    NeedsApproval,
    #[error(transparent)]
    Failed(#[from] AgentFailure),
}

/// Why the person's answer did not count.
#[derive(Debug, Clone, thiserror::Error)]
pub enum DecideError {
    /// It was answered, expired or withdrawn.
    #[error("this is not waiting for an answer any more")]
    NotWaiting,
    #[error("all agents are paused")]
    Paused,
    #[error("too many requests of this agent are running")]
    TooManyRunning,
    #[error("only a request that changes data can be allowed for an hour")]
    OnlyForChanges,
    #[error("the note is too long")]
    NoteTooLong,
    #[error(transparent)]
    Store(Arc<StoreError>),
}

impl Failure {
    /// When nothing of the agent was sent yet, what the server says can be about connecting, and
    /// name the role or the database. Engines connect again whenever they need to.
    pub(super) fn before_any_statement(error: EngineError) -> Self {
        let is_about_connecting = matches!(
            &error,
            EngineError::Query { code: Some(code), .. } if !MISSING_OBJECT.contains(&&**code)
        );
        match is_about_connecting {
            true => Self::Opening(error.into()),
            false => Self::Running(error),
        }
    }

    pub(super) fn expired_profile(&self) -> Option<&str> {
        match self {
            Self::Opening(error) => error.expired_profile(),
            Self::Running(EngineError::AwsSessionExpired { profile }) => Some(profile),
            Self::Running(_)
            | Self::ConnectionChanged
            | Self::TooManyOperations
            | Self::Store(_) => None,
        }
    }
}

impl From<Failure> for AgentFailure {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Opening(error) => Self::while_opening(error),
            Failure::Running(error) => Self::while_running(error),
            Failure::ConnectionChanged => Self::ConnectionChanged,
            Failure::TooManyOperations => Self::TooManyOperations,
            Failure::Store(_) => Self::Internal,
        }
    }
}

impl AgentFailure {
    fn while_opening(error: ConnectionError) -> Self {
        if error.expired_profile().is_some() {
            return Self::AwsSessionExpired;
        }
        let failure = match error {
            ConnectionError::Store(_) => return Self::Internal,
            ConnectionError::NoPassword(_)
            | ConnectionError::Secrets(_)
            | ConnectionError::Aws(_) => {
                return Self::CannotSignIn;
            }
            ConnectionError::UnknownEngine(_)
            | ConnectionError::Settings(_)
            | ConnectionError::Tunnel(_)
            | ConnectionError::ClosedWhileOpening => return Self::CannotConnect,
            ConnectionError::Engine(error) => Self::while_running(error),
        };
        match failure {
            Self::CannotSignIn | Self::TimedOut(_) | Self::Cancelled => failure,
            Self::CannotConnect
            | Self::AwsSessionExpired
            | Self::ConnectionChanged
            | Self::TooManyOperations
            | Self::Statement { .. }
            | Self::Unsupported(_)
            | Self::StopUnconfirmed(_)
            | Self::Lost
            | Self::Internal => Self::CannotConnect,
        }
    }

    fn while_running(error: EngineError) -> Self {
        match error {
            EngineError::Query {
                message,
                code,
                position,
            } => Self::Statement {
                message,
                code,
                position,
            },
            EngineError::Unsupported(what) => Self::Unsupported(what),
            EngineError::TimedOut(limit) => Self::TimedOut(limit),
            EngineError::Cancelled => Self::Cancelled,
            EngineError::StopUnconfirmed(stop) => Self::StopUnconfirmed(stop),
            EngineError::Lost => Self::Lost,
            EngineError::SignInRefused => Self::CannotSignIn,
            EngineError::AwsSessionExpired { .. } => Self::AwsSessionExpired,
            EngineError::Unreachable { .. }
            | EngineError::Certificate { .. }
            | EngineError::MissingTool(_) => Self::CannotConnect,
            EngineError::Refused(_)
            | EngineError::EditConflict { .. }
            | EngineError::PartlySaved { .. }
            | EngineError::Reconnected
            | EngineError::Driver(_) => Self::Internal,
        }
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Self::Store(Arc::new(error))
    }
}

/// The person hears the rest where they look at the same data.
impl From<StoreError> for BrokerError {
    fn from(_: StoreError) -> Self {
        Self::Failed(AgentFailure::Internal)
    }
}

impl From<StoreError> for DecideError {
    fn from(error: StoreError) -> Self {
        Self::Store(Arc::new(error))
    }
}
