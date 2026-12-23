use std::path::PathBuf;

use aws_config::profile::{self, Profile, ProfileSet};
use aws_runtime::env_config::file::{EnvConfigFileKind, EnvConfigFiles};
use aws_types::os_shim_internal::{Env, Fs};

use crate::error::ProfileFault;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsProfile {
    pub name: String,
    pub kind: ProfileKind,
    pub region: Option<String>,
}

/// How a profile gets its keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Sso,
    Keys,
    Role,
    Process,
    /// Has no keys, or gets them in a way this app does not know.
    Unsupported,
}

pub struct AwsFiles {
    pub config: PathBuf,
    pub credentials: PathBuf,
}

/// Reads the files again on every call, so an edit counts at once.
#[derive(Debug, Clone, Default)]
pub struct AwsProfiles {
    pub(crate) files: EnvConfigFiles,
}

impl AwsProfiles {
    /// Use these instead of the files the `aws` command reads. Both must exist.
    pub fn in_files(files: AwsFiles) -> Self {
        Self {
            files: EnvConfigFiles::builder()
                .with_file(EnvConfigFileKind::Config, files.config)
                .with_file(EnvConfigFileKind::Credentials, files.credentials)
                .build(),
        }
    }

    pub async fn list(&self) -> Result<Vec<AwsProfile>, ProfileFault> {
        let profiles = self.load().await?;
        let mut names: Vec<_> = profiles.profiles().collect();
        names.sort_unstable();
        Ok(names
            .into_iter()
            .filter_map(|name| profiles.get_profile(name))
            .map(describe)
            .collect())
    }

    pub(crate) async fn load(&self) -> Result<ProfileSet, ProfileFault> {
        profile::load(&Fs::real(), &Env::real(), &self.files, None)
            .await
            .or(Err(ProfileFault::Files))
    }
}

fn describe(profile: &Profile) -> AwsProfile {
    AwsProfile {
        name: profile.name().to_owned(),
        kind: kind_of(profile),
        region: setting(profile, "region").map(str::to_owned),
    }
}

/// In the order the AWS SDK looks at them.
pub(crate) fn kind_of(profile: &Profile) -> ProfileKind {
    let has = |key| setting(profile, key).is_some();
    if has("role_arn") {
        ProfileKind::Role
    } else if has("sso_session") || has("sso_start_url") {
        ProfileKind::Sso
    } else if has("login_session") {
        ProfileKind::Unsupported
    } else if has("credential_process") {
        ProfileKind::Process
    } else if has("aws_access_key_id") {
        ProfileKind::Keys
    } else {
        ProfileKind::Unsupported
    }
}

pub(crate) fn setting<'a>(profile: &'a Profile, key: &str) -> Option<&'a str> {
    profile.get(key).filter(|value| !value.is_empty())
}
