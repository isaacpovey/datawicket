// Adapted from dbflux crates/dbflux_aws/src/auth.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use std::{error::Error, iter, time::Duration};

use aws_config::{
    BehaviorVersion, Region, SdkConfig,
    profile::{Profile, ProfileFileCredentialsProvider},
    provider_config::ProviderConfig,
    sts::AssumeRoleProvider,
};
use aws_credential_types::{
    Credentials,
    provider::{ProvideCredentials, error::CredentialsError},
};
use datawicket_core::engine::AwsKeys;
use tokio::time::timeout;

use crate::{
    chain::{KeySource, key_chain},
    error::{AwsError, ProfileFault},
    process::run_credential_process,
    profiles::{AwsProfiles, setting},
};

/// Long enough to answer a prompt from a `credential_process`.
const KEYS_TIME_LIMIT: Duration = Duration::from_secs(60);

/// Where roles are assumed when the profile names no region, as the `aws` command does.
const DEFAULT_STS_REGION: &str = "us-east-1";

#[derive(Debug)]
pub(crate) enum KeysError {
    SessionExpired,
    Broken(ProfileFault),
}

impl From<ProfileFault> for KeysError {
    fn from(fault: ProfileFault) -> Self {
        Self::Broken(fault)
    }
}

impl KeysError {
    pub(crate) fn for_profile(self, profile: &str) -> AwsError {
        let profile = profile.to_owned();
        match self {
            Self::SessionExpired => AwsError::SessionExpired { profile },
            Self::Broken(fault) => AwsError::Broken { profile, fault },
        }
    }
}

pub(crate) struct FreshKeys {
    pub keys: Credentials,
    /// Of the profile, from the same read of the files as its keys.
    pub region: Option<String>,
}

impl AwsProfiles {
    /// Asks the profile again on every call, and never uses keys from the environment instead.
    pub async fn profile_keys(&self, profile: &str) -> Result<AwsKeys, AwsError> {
        let FreshKeys { keys, .. } = self
            .fresh_keys(profile)
            .await
            .map_err(|error| error.for_profile(profile))?;
        Ok(AwsKeys {
            access_key_id: keys.access_key_id().to_owned(),
            secret_access_key: keys.secret_access_key().into(),
            session_token: keys.session_token().map(Into::into),
            expires_at: keys.expiry().map(Into::into),
        })
    }

    pub(crate) async fn fresh_keys(&self, profile: &str) -> Result<FreshKeys, KeysError> {
        timeout(KEYS_TIME_LIMIT, Box::pin(self.resolve_keys(profile)))
            .await
            .unwrap_or(Err(ProfileFault::TimedOut.into()))
    }

    async fn resolve_keys(&self, name: &str) -> Result<FreshKeys, KeysError> {
        let profiles = self.load().await?;
        let chain = key_chain(&profiles, name)?;
        let region = profiles
            .get_profile(name)
            .and_then(|profile| setting(profile, "region"))
            .map(str::to_owned);
        let asked = SdkProfile {
            name,
            region: region
                .clone()
                .map_or(Region::from_static(DEFAULT_STS_REGION), Region::new),
        };
        let mut keys = match chain.source {
            KeySource::Keys(keys) => keys,
            KeySource::Process(command) => run_credential_process(command).await?,
            source @ (KeySource::Sso | KeySource::Role) => {
                let base = SdkProfile {
                    name: chain.base.name(),
                    region: asked.region.clone(),
                };
                self.sdk_keys(base)
                    .await
                    .map_err(|error| keys_error(&error, &source))?
            }
        };
        if chain.roles.is_empty() {
            return Ok(FreshKeys { keys, region });
        }
        let config = self.sdk_config(asked).await;
        for role in chain.roles.into_iter().rev() {
            keys = assume_role(AssumeRole {
                role,
                keys,
                config: &config,
            })
            .await?;
        }
        Ok(FreshKeys { keys, region })
    }

    async fn sdk_keys(&self, profile: SdkProfile<'_>) -> Result<Credentials, CredentialsError> {
        ProfileFileCredentialsProvider::builder()
            .configure(&ProviderConfig::without_region().with_region(Some(profile.region)))
            .profile_files(self.files.clone())
            .profile_name(profile.name)
            .build()
            .provide_credentials()
            .await
    }

    async fn sdk_config(&self, profile: SdkProfile<'_>) -> SdkConfig {
        aws_config::defaults(BehaviorVersion::latest())
            .no_credentials()
            .region(profile.region)
            .profile_files(self.files.clone())
            .profile_name(profile.name)
            .load()
            .await
    }
}

struct SdkProfile<'a> {
    name: &'a str,
    region: Region,
}

struct AssumeRole<'a> {
    role: &'a Profile,
    keys: Credentials,
    config: &'a SdkConfig,
}

async fn assume_role(request: AssumeRole<'_>) -> Result<Credentials, ProfileFault> {
    let AssumeRole { role, keys, config } = request;
    let arn = setting(role, "role_arn").ok_or(ProfileFault::Settings)?;
    let mut provider = AssumeRoleProvider::builder(arn).configure(config);
    if let Some(name) = setting(role, "role_session_name") {
        provider = provider.session_name(name);
    }
    if let Some(id) = setting(role, "external_id") {
        provider = provider.external_id(id);
    }
    provider
        .build_from_provider(keys)
        .await
        .provide_credentials()
        .await
        .or(Err(ProfileFault::NoKeys))
}

/// The SDK wraps the error that matters, so this looks at each cause in turn.
fn keys_error(error: &CredentialsError, source: &KeySource<'_>) -> KeysError {
    let outermost: &dyn Error = error;
    iter::successors(Some(outermost), |&error| error.source())
        .filter_map(|cause| cause.downcast_ref::<CredentialsError>())
        .find_map(|cause| match cause {
            CredentialsError::SourceExpired(_) => Some(KeysError::SessionExpired),
            // Never signed in, or AWS ended the session early. Signing in again fixes both.
            CredentialsError::NonRecoverable(_) if matches!(source, KeySource::Sso) => {
                Some(KeysError::SessionExpired)
            }
            CredentialsError::InvalidConfiguration(_)
            | CredentialsError::CredentialsNotLoaded(_) => Some(ProfileFault::Settings.into()),
            CredentialsError::ProviderTimedOut(_)
            | CredentialsError::ProviderError(_)
            | CredentialsError::Unhandled(_)
            | CredentialsError::NonRecoverable(_)
            | _ => None,
        })
        .unwrap_or(ProfileFault::NoKeys.into())
}
