use datawicket_core::{
    connection::{Connection, Tls},
    engine::{EngineError, ServerInfo},
};
use secrecy::SecretString;
use time::OffsetDateTime;
use tokio::sync::mpsc;

use super::{
    ConnectionError,
    connector::{SignInTo, aws_profiles},
    credentials::Password,
    opening::SessionManager,
};

/// A connection as it is in the form, saved or not.
pub struct ConnectionTest {
    pub connection: Connection,
    /// What was typed. Never replaced by a saved password.
    pub password: Option<SecretString>,
    /// Gets each step that went well. The first that did not is in the error.
    pub passed: mpsc::Sender<PassedStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassedStep {
    AwsSession {
        profile: String,
        /// When its keys stop working.
        expires_at: Option<OffsetDateTime>,
    },
    Tunnel,
    /// Only sent when the connection asks for a check.
    Certificate,
    SignIn(ServerInfo),
}

pub(super) async fn run(
    manager: &SessionManager,
    test: ConnectionTest,
) -> Result<(), ConnectionError> {
    let ConnectionTest {
        connection,
        password,
        passed,
    } = test;
    // Reporting fails only when nobody watches the steps, which does not stop the test.
    let connector = &manager.connector;
    let engine = connector.engine_for(&connection)?;
    let credentials = connector
        .credentials
        .find(&connection, Password::Typed(password))
        .await?;
    for profile in aws_profiles(&connection) {
        let expires_at = connector.check_aws(profile.clone()).await?;
        let step = PassedStep::AwsSession {
            profile,
            expires_at,
        };
        passed.send(step).await.ok();
    }
    let tunnel = manager.tunnels.open_own(&connection).await?;
    if tunnel.is_some() {
        passed.send(PassedStep::Tunnel).await.ok();
    }
    let has_certificate = matches!(connection.tls, Tls::Verified { .. });
    let request = SignInTo {
        engine,
        connection,
        dial: tunnel.as_ref().map(|tunnel| tunnel.local_address()),
        credentials,
    };
    let connected = request.connect().await;
    if has_certificate
        && connected
            .as_ref()
            .map_or_else(is_after_certificate, |_| true)
    {
        passed.send(PassedStep::Certificate).await.ok();
    }
    let session = connected?;
    let server = session.server().await;
    session.close().await;
    passed.send(PassedStep::SignIn(server?)).await.ok();
    Ok(())
}

/// Whether the server can only have said this over a connection whose certificate was right.
fn is_after_certificate(error: &ConnectionError) -> bool {
    matches!(
        error,
        ConnectionError::Engine(EngineError::SignInRefused | EngineError::Query { .. })
    )
}
