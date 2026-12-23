use std::{process::Stdio, time::Duration};

use time::OffsetDateTime;
use tokio::{process::Command, time::timeout};

use crate::{
    chain::key_chain,
    error::{AwsError, ProfileFault},
    keys::{FreshKeys, KeysError},
    profiles::AwsProfiles,
    tool::find_tool,
};

const SIGN_IN_TIME_LIMIT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    Valid {
        /// When the keys AWS just gave stop working. The SSO session often lasts longer, and
        /// saved access keys have no end.
        expires_at: Option<OffsetDateTime>,
    },
    /// Also when nobody has signed in yet.
    Expired,
    Broken(ProfileFault),
}

pub struct AwsSession {
    pub profiles: AwsProfiles,
}

impl AwsSession {
    /// Gets keys from the profile, which for SSO and roles means asking AWS.
    pub async fn check(&self, profile: &str) -> SessionState {
        match self.profiles.fresh_keys(profile).await {
            Ok(FreshKeys { keys, .. }) => SessionState::Valid {
                expires_at: keys.expiry().map(Into::into),
            },
            Err(KeysError::SessionExpired) => SessionState::Expired,
            Err(KeysError::Broken(fault)) => SessionState::Broken(fault),
        }
    }

    /// Opens the browser and waits for the user. Drop the future to cancel.
    pub async fn sign_in(&self, profile: &str) -> Result<(), AwsError> {
        let aws = find_tool("aws")?;
        let sso_profile = self
            .sso_profile(profile)
            .await
            .map_err(|fault| AwsError::Broken {
                profile: profile.to_owned(),
                fault,
            })?;
        let failed = || AwsError::SignInFailed {
            profile: profile.to_owned(),
        };
        let mut login = Command::new(aws)
            .args(["sso", "login", "--profile", &sso_profile])
            .envs(self.profiles.command_variables())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .or(Err(failed()))?;
        match timeout(SIGN_IN_TIME_LIMIT, login.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(_) => Err(failed()),
            Err(_) => Err(AwsError::SignInTimedOut(SIGN_IN_TIME_LIMIT)),
        }
    }

    /// `aws sso login` refuses a role profile, so sign in to the profile its keys come from.
    async fn sso_profile(&self, profile: &str) -> Result<String, ProfileFault> {
        let profiles = self.profiles.load().await?;
        let chain = key_chain(&profiles, profile)?;
        Ok(chain.base.name().to_owned())
    }
}
