use std::{collections::BTreeSet, net::SocketAddr, sync::Arc};

use datawicket_aws::{AwsError, AwsSession, SessionState};
use datawicket_core::{
    APP_NAME,
    connection::{Connection, Route, SignIn},
    engine::{ConnectRequest, Engine, Session},
};
use time::OffsetDateTime;

use super::{
    ConnectionError, EngineRegistry,
    credentials::{CheckedCredentials, CredentialSources},
};

/// The manager of opening a connection that a saved one and a test have in common.
pub(super) struct Connector {
    pub engines: EngineRegistry,
    pub credentials: CredentialSources,
}

pub(super) struct SignInTo {
    pub engine: Arc<dyn Engine>,
    pub connection: Connection,
    pub dial: Option<SocketAddr>,
    pub credentials: Arc<CheckedCredentials>,
}

impl Connector {
    /// Refuses what the engine cannot do before anything is sent anywhere.
    pub(super) fn engine_for(
        &self,
        connection: &Connection,
    ) -> Result<Arc<dyn Engine>, ConnectionError> {
        let engine = self
            .engines
            .find(&connection.engine)
            .ok_or_else(|| ConnectionError::UnknownEngine(connection.engine.clone()))?;
        engine.validate(connection)?;
        Ok(Arc::clone(engine))
    }

    /// Returns when the profile's keys stop working, if they do.
    pub(super) async fn check_aws(
        &self,
        profile: String,
    ) -> Result<Option<OffsetDateTime>, AwsError> {
        let session = AwsSession {
            profiles: self.credentials.aws.clone(),
        };
        match session.check(&profile).await {
            SessionState::Valid { expires_at } => Ok(expires_at),
            SessionState::Expired => Err(AwsError::SessionExpired { profile }),
            SessionState::Broken(fault) => Err(AwsError::Broken { profile, fault }),
        }
    }
}

impl SignInTo {
    pub(super) async fn connect(self) -> Result<Arc<dyn Session>, ConnectionError> {
        let request = ConnectRequest {
            connection: self.connection,
            dial: self.dial,
            credentials: Arc::<CheckedCredentials>::clone(&self.credentials),
            application_name: APP_NAME.to_owned(),
        };
        self.engine
            .connect(request)
            .await
            .map_err(|error| self.credentials.explain(error))
    }
}

/// Every AWS profile it takes to reach the server and to sign in.
pub(super) fn aws_profiles(connection: &Connection) -> BTreeSet<String> {
    let for_sign_in = match &connection.sign_in {
        SignIn::AwsIam { profile, .. } => Some(profile),
        SignIn::None | SignIn::Password => None,
    };
    let for_route = match &connection.route {
        Route::AwsSsm { profile, .. } => Some(profile),
        Route::Direct | Route::Ssh { .. } => None,
    };
    for_sign_in.into_iter().chain(for_route).cloned().collect()
}
