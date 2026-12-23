use datawicket_core::{
    connection::{AgentId, ConnectionId},
    engine::EngineError,
};

use super::ConnectionError;

/// Who a session is for. Two owners never share one, so an agent cannot see a person's temporary
/// tables, or another agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    Person,
    Agent(AgentId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub connection: ConnectionId,
    pub owner: Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    AwsSession,
    Tunnel,
    /// Engines check it while signing in, so it is never the step in progress.
    Certificate,
    /// Reaching the server is part of this.
    SignIn,
}

#[derive(Debug, Clone)]
pub enum ConnectionState {
    Closed,
    Opening(Step),
    Open,
    NeedsAwsSignIn {
        profile: String,
    },
    /// Holds [`EngineError::Lost`] after the tunnel or the server went away.
    Failed(ConnectionError),
}

/// Why a session is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    Closed,
    Lost,
}

impl From<&ConnectionError> for ConnectionState {
    fn from(error: &ConnectionError) -> Self {
        match (error.expired_profile(), error) {
            (Some(profile), _) => Self::NeedsAwsSignIn {
                profile: profile.to_owned(),
            },
            (None, ConnectionError::ClosedWhileOpening) => Self::Closed,
            (None, _) => Self::Failed(error.clone()),
        }
    }
}

impl From<Ending> for ConnectionState {
    fn from(ending: Ending) -> Self {
        match ending {
            Ending::Closed => Self::Closed,
            Ending::Lost => Self::Failed(EngineError::Lost.into()),
        }
    }
}
