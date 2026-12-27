use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use datawicket_aws::{AwsCredentials, AwsError, AwsProfile, AwsProfiles, region_of};
use datawicket_core::{
    connection::{Connection, ConnectionId, SignIn},
    engine::{AwsKeys, Credentials, EngineError},
};
use datawicket_secrets::Secrets;
use secrecy::SecretString;

use super::ConnectionError;

pub(super) enum Password {
    Saved,
    Typed(Option<SecretString>),
}

/// What an engine signs in with. Engines pass a missing password or region on as text only, so this
/// keeps the real reason.
pub(super) struct CheckedCredentials {
    source: Source,
    refused: OnceLock<ConnectionError>,
}

enum Source {
    Nothing,
    Saved {
        secrets: Arc<dyn Secrets>,
        connection: ConnectionId,
    },
    Typed(SecretString),
    Aws {
        credentials: Box<AwsCredentials>,
        region: Region,
    },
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
    ) -> Result<Arc<CheckedCredentials>, AwsError> {
        let source = match (&connection.sign_in, password) {
            (SignIn::None, _) | (SignIn::Password, Password::Typed(None)) => Source::Nothing,
            (SignIn::Password, Password::Typed(Some(typed))) => Source::Typed(typed),
            (SignIn::Password, Password::Saved) => Source::Saved {
                secrets: Arc::clone(&self.secrets),
                connection: connection.id,
            },
            (SignIn::AwsIam { profile, region }, _) => {
                let credentials = AwsCredentials {
                    profiles: self.aws.clone(),
                    profile: profile.clone(),
                    region: region.clone(),
                    target: connection.target.clone(),
                };
                let region = region_for(&credentials).await?;
                Source::Aws {
                    credentials: Box::new(credentials),
                    region,
                }
            }
        };
        Ok(Arc::new(CheckedCredentials {
            source,
            refused: OnceLock::new(),
        }))
    }
}

/// Looks where signing a token looks.
async fn region_for(credentials: &AwsCredentials) -> Result<Region, AwsError> {
    let profile = &credentials.profile;
    let host = credentials.target.hosts.first();
    if credentials.region.is_some() || host.and_then(|at| region_of(&at.host)).is_some() {
        return Ok(Region::Known);
    }
    let profiles = credentials.profiles.list().await;
    let profiles = profiles.map_err(|fault| AwsError::Broken {
        profile: profile.clone(),
        fault,
    })?;
    let has_region = |known: &AwsProfile| known.name == *profile && known.region.is_some();
    match profiles.iter().any(has_region) {
        true => Ok(Region::Known),
        false => Ok(Region::Missing),
    }
}

impl CheckedCredentials {
    pub(super) fn explain(&self, error: EngineError) -> ConnectionError {
        self.refused.get().cloned().unwrap_or_else(|| error.into())
    }

    fn refuse(&self, reason: impl Into<ConnectionError>) -> EngineError {
        let reason = self.refused.get_or_init(|| reason.into());
        EngineError::Driver(reason.to_string())
    }
}

#[async_trait]
impl Credentials for CheckedCredentials {
    async fn password(&self) -> Result<SecretString, EngineError> {
        match &self.source {
            Source::Nothing => Err(self.refuse(ConnectionError::NoPassword)),
            Source::Saved {
                secrets,
                connection,
            } => {
                let saved = secrets.get(*connection).await;
                let saved = saved.map_err(|error| self.refuse(error))?;
                saved.ok_or_else(|| self.refuse(ConnectionError::NoPassword))
            }
            Source::Typed(password) => Ok(password.clone()),
            Source::Aws {
                region: Region::Missing,
                ..
            } => Err(self.refuse(AwsError::MissingRegion)),
            Source::Aws {
                credentials,
                region: Region::Known,
            } => credentials.password().await,
        }
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        match &self.source {
            Source::Aws { credentials, .. } => credentials.aws_keys().await,
            Source::Nothing | Source::Saved { .. } | Source::Typed(_) => Err(
                EngineError::Unsupported("AWS keys with password sign-in".to_owned()),
            ),
        }
    }
}
