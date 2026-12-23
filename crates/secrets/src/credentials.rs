use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{
    connection::ConnectionId,
    engine::{AwsKeys, Credentials, EngineError},
};
use secrecy::SecretString;

use crate::{Secrets, SecretsError};

/// The saved password of one connection.
pub struct KeychainCredentials {
    pub secrets: Arc<dyn Secrets>,
    pub connection: ConnectionId,
}

#[async_trait]
impl Credentials for KeychainCredentials {
    async fn password(&self) -> Result<SecretString, EngineError> {
        let saved = self.secrets.get(self.connection).await?;
        Ok(saved.ok_or(SecretsError::NoPassword)?)
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(EngineError::Unsupported(
            "AWS keys with password sign-in".into(),
        ))
    }
}
