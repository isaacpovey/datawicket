use std::{fmt, sync::Arc};

use aws_credential_types::provider::{ProvideCredentials, error::CredentialsError, future};
use datawicket_core::engine::{AwsKeys, Credentials};
use secrecy::ExposeSecret;

use crate::error::Failures;

/// Asks for keys every time the driver signs in, and keeps none.
pub(crate) struct AwsKeySource {
    pub credentials: Arc<dyn Credentials>,
    pub failures: Arc<Failures>,
}

impl fmt::Debug for AwsKeySource {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("AwsKeySource")
    }
}

impl ProvideCredentials for AwsKeySource {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::new(async {
            let keys = self.credentials.aws_keys().await.map_err(|error| {
                self.failures.keep_aws_failure(error.clone());
                CredentialsError::provider_error(error)
            })?;
            Ok(credentials(keys))
        })
    }
}

fn credentials(keys: AwsKeys) -> aws_credential_types::Credentials {
    aws_credential_types::Credentials::new(
        keys.access_key_id,
        keys.secret_access_key.expose_secret(),
        keys.session_token
            .map(|token| token.expose_secret().to_owned()),
        keys.expires_at.map(Into::into),
        "datawicket",
    )
}
