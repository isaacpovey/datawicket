use async_trait::async_trait;
use datawicket_core::{
    connection::Target,
    engine::{AwsKeys, Credentials, EngineError},
};
use secrecy::SecretString;

use crate::{
    profiles::AwsProfiles,
    rds::{RdsTokens, TokenRequest},
};

/// Signs one connection in with its AWS profile. `target` holds the database's real host, not
/// the tunnel's.
pub struct AwsCredentials {
    pub profiles: AwsProfiles,
    pub profile: String,
    pub region: Option<String>,
    pub target: Target,
}

#[async_trait]
impl Credentials for AwsCredentials {
    async fn password(&self) -> Result<SecretString, EngineError> {
        let (Some(database), Some(user)) = (self.target.hosts.first(), &self.target.user) else {
            return Err(EngineError::Unsupported(
                "an RDS token without a host and a user".into(),
            ));
        };
        let tokens = RdsTokens {
            profiles: self.profiles.clone(),
        };
        let token = tokens
            .sign(TokenRequest {
                host: &database.host,
                port: database.port,
                user,
                profile: &self.profile,
                region: self.region.as_deref(),
            })
            .await?;
        Ok(token)
    }

    async fn aws_keys(&self) -> Result<AwsKeys, EngineError> {
        Ok(self.profiles.profile_keys(&self.profile).await?)
    }
}
