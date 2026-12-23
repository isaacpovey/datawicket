use aws_config::profile::{Profile, ProfileSet};
use aws_credential_types::Credentials;

use crate::{
    error::ProfileFault,
    profiles::{ProfileKind, kind_of, setting},
};

/// Where a profile's keys start, and the roles that `source_profile` adds on top.
pub(crate) struct KeyChain<'a> {
    pub base: &'a Profile,
    pub source: KeySource<'a>,
    /// The role to assume last comes first.
    pub roles: Vec<&'a Profile>,
}

pub(crate) enum KeySource<'a> {
    Keys(Credentials),
    Process(&'a str),
    Sso,
    /// A role the SDK can assume without another profile.
    Role,
}

pub(crate) fn key_chain<'a>(
    profiles: &'a ProfileSet,
    name: &str,
) -> Result<KeyChain<'a>, ProfileFault> {
    let mut base = profiles.get_profile(name).ok_or(ProfileFault::Missing)?;
    let mut roles: Vec<&Profile> = Vec::new();
    while let Some(next) = source_profile(base) {
        if roles.iter().any(|role| role.name() == next) {
            return Err(ProfileFault::Settings);
        }
        roles.push(base);
        base = profiles.get_profile(next).ok_or(ProfileFault::Settings)?;
        // Like the AWS SDK and command, keys in a source profile win over its other settings.
        if let Some(keys) = static_keys(base) {
            let source = KeySource::Keys(keys);
            return Ok(KeyChain {
                base,
                source,
                roles,
            });
        }
    }
    let source = key_source(base).ok_or(ProfileFault::Settings)?;
    Ok(KeyChain {
        base,
        source,
        roles,
    })
}

/// A profile that names itself is left to the SDK, like one with a `credential_source`.
fn source_profile(profile: &Profile) -> Option<&str> {
    let has = |key| setting(profile, key).is_some();
    if !has("role_arn") || has("web_identity_token_file") || has("credential_source") {
        return None;
    }
    setting(profile, "source_profile").filter(|source| *source != profile.name())
}

fn key_source(profile: &Profile) -> Option<KeySource<'_>> {
    let command = setting(profile, "credential_process");
    match kind_of(profile) {
        // The SDK would run the command itself, with no limits and its output in the error.
        ProfileKind::Role => command.is_none().then_some(KeySource::Role),
        ProfileKind::Sso => Some(KeySource::Sso),
        ProfileKind::Process => command.map(KeySource::Process),
        ProfileKind::Keys => static_keys(profile).map(KeySource::Keys),
        ProfileKind::Unsupported => None,
    }
}

fn static_keys(profile: &Profile) -> Option<Credentials> {
    Some(Credentials::new(
        setting(profile, "aws_access_key_id")?,
        setting(profile, "aws_secret_access_key")?,
        setting(profile, "aws_session_token").map(str::to_owned),
        None,
        "profile",
    ))
}
