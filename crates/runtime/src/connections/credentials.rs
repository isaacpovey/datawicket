use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use datawicket_aws::{AwsCredentials, AwsError, AwsProfiles, region_of};
use datawicket_core::{
    connection::{Connection, SignIn},
    engine::{AwsKeys, Credentials, EngineError},
};
use datawicket_secrets::{KeychainCredentials, Secrets};
use secrecy::SecretString;

use super::ConnectionError;

pub(super) enum Password {
    Saved,
    Typed(Option<SecretString>),
}

/// What an engine signs in with. Engines pass a missing region on as text only, so this keeps the
/// real reason.
pub(super) struct CheckedCredentials {
    source: Arc<dyn Credentials>,
    region: Region,
    refused: OnceLock<AwsError>,
}

enum Region {
    Known,
    /// Only matters when a token has to be signed. Raw keys need no region.
    Missing,
}

pub(super) struct CredentialSources {
    pub secrets: Arc<dyn Secrets>,
    pub aws: AwsProfiles,
}

impl CredentialSources {
    pub(super) async fn find(
        &self,
        connection: &Connection,
        password: Password,
    ) -> Result<Arc<CheckedCredentials>, ConnectionError> {
        let source: Arc<dyn Credentials> = match (&connection.sign_in, password) {
            (SignIn::None, _) => Arc::new(self.saved_password(connection)),
            (SignIn::Password, Password::Saved) => {
                let saved = self.secrets.get(connection.id).await?;
                saved.ok_or(ConnectionError::NoPassword)?;
                Arc::new(self.saved_password(connection))
            }
            (SignIn::Password, Password::Typed(typed)) => {
                Arc::new(TypedPassword(typed.ok_or(ConnectionError::NoPassword)?))
            }
            (SignIn::AwsIam { profile, region }, _) => Arc::new(AwsCredentials {
                profiles: self.aws.clone(),
                profile: profile.clone(),
                region: region.clone(),
                target: connection.target.clone(),
            }),
        };
        Ok(Arc::new(CheckedCredentials {
            source,
            region: self.region(connection).await?,
            refused: OnceLock::new(),
        }))
    }

    fn saved_password(&self, connection: &Connection) -> KeychainCredentials {
        KeychainCredentials {
            secrets: Arc::clone(&self.secrets),
            connection: connection.id,
        }
    }

    /// Looks where signing a token looks.
    async fn region(&self, connection: &Connection) -> Result<Region, AwsError> {
        let SignIn::AwsIam { profile, region } = &connection.sign_in else {
            return Ok(Region::Known);
        };
        let host = connection.target.hosts.first();
        if region.is_some() || host.and_then(|at| region_of(&at.host)).is_some() {
            return Ok(Region::Known);
        }
        let profiles = self.aws.list().await.map_err(|fault| AwsError::Broken {
            profile: profile.clone(),
            fault,
        })?;
        let has_region =
            |known: &datawicket_aws::AwsProfile| known.name == *profile && known.region.is_some();
        match profiles.iter().any(has_region) {
            true => Ok(Region::Known),
            false => Ok(Region::Missing),
        }
    }
}

impl CheckedCredentials {
    pub(super) fn explain(&self, error: EngineError) -> ConnectionError {
        match self.refused.get() {
            Some(reason) => reason.clone().into(),
            None => error.into(),
        }
    }
}

#[async_trait]
impl Credentials for CheckedCredentials {
    async fn password(&self) -> Result<SecretString, EngineError> {
        match self.region {
            Region::Known => self.source.password().await,
            Region::Missing => Err(self
                .refused
                .get_or_init(|| AwsError::MissingRegion)
                .clone()
                .into()),
        }
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        self.source.aws_keys().await
    }
}

struct TypedPassword(SecretString);

#[async_trait]
impl Credentials for TypedPassword {
    async fn password(&self) -> Result<SecretString, EngineError> {
        Ok(self.0.clone())
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Err(EngineError::Unsupported(
            "AWS keys with password sign-in".to_owned(),
        ))
    }
}
