// Adapted from dbflux crates/dbflux_aws/src/rds_iam.rs and
// crates/dbflux_driver_postgres/src/driver/rds_iam_profile.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use aws_config::{Region, SdkConfig};
use aws_credential_types::Credentials;
use aws_sdk_rds::auth_token::{AuthTokenGenerator, Config};
use aws_smithy_async::time::SystemTimeSource;
use secrecy::SecretString;

use crate::{error::AwsError, keys::FreshKeys, profiles::AwsProfiles};

/// `host` and `port` are the database's own, even when the socket goes to a tunnel.
#[derive(Debug, Clone, Copy)]
pub struct TokenRequest<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub profile: &'a str,
    /// `None` takes it from the host name, then from the profile.
    pub region: Option<&'a str>,
}

/// A token lasts 15 minutes and is only checked at sign-in, so make one per connection.
pub struct RdsTokens {
    pub profiles: AwsProfiles,
}

impl RdsTokens {
    pub async fn sign(&self, request: TokenRequest<'_>) -> Result<SecretString, AwsError> {
        let FreshKeys {
            keys,
            region: profile_region,
        } = self
            .profiles
            .fresh_keys(request.profile)
            .await
            .map_err(|error| error.for_profile(request.profile))?;
        let region = request
            .region
            .map(str::to_owned)
            .or_else(|| region_of(request.host))
            .or(profile_region)
            .ok_or(AwsError::MissingRegion)?;
        sign_with(request, SigningKeys { keys, region }).await
    }
}

struct SigningKeys {
    keys: Credentials,
    region: String,
}

async fn sign_with(
    request: TokenRequest<'_>,
    SigningKeys { keys, region }: SigningKeys,
) -> Result<SecretString, AwsError> {
    let endpoint = Config::builder()
        .hostname(request.host)
        .port(request.port.into())
        .username(request.user)
        .region(Region::new(region))
        .credentials(keys)
        .build()
        .or(Err(AwsError::Signing))?;
    let clock = SdkConfig::builder()
        .time_source(SystemTimeSource::new())
        .build();
    let token = AuthTokenGenerator::new(endpoint).auth_token(&clock).await;
    token
        .map(|token| token.as_str().into())
        .or(Err(AwsError::Signing))
}

/// The region in an RDS host name. China puts it after `rds`, everywhere else before.
pub fn region_of(host: &str) -> Option<String> {
    let host = host.to_ascii_lowercase();
    let name = host
        .strip_suffix(".amazonaws.com.cn")
        .or_else(|| host.strip_suffix(".amazonaws.com"))?;
    let (_, region) = match name.strip_suffix(".rds") {
        Some(name) => name.rsplit_once('.')?,
        None => name.rsplit_once(".rds.")?,
    };
    (!region.contains('.') && region.contains('-')).then(|| region.to_owned())
}
