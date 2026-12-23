mod credentials;
mod error;
mod keychain;
#[cfg(debug_assertions)]
mod memory;
mod seal;

use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{APP_NAME, connection::ConnectionId};
use secrecy::{SecretBox, SecretString};

pub use credentials::KeychainCredentials;
pub use error::SecretsError;
pub use keychain::KeychainSecrets;
#[cfg(debug_assertions)]
pub use memory::MemorySecrets;
pub use seal::KeychainSealer;

pub type SealKey = SecretBox<[u8; 32]>;

pub struct SavedPassword {
    pub connection: ConnectionId,
    pub password: SecretString,
}

#[async_trait]
pub trait Secrets: Send + Sync {
    async fn get(&self, connection: ConnectionId) -> Result<Option<SecretString>, SecretsError>;

    /// Replaces the password saved before, if any.
    async fn set(&self, saved: SavedPassword) -> Result<(), SecretsError>;

    /// Succeeds when there is nothing to delete.
    async fn delete(&self, connection: ConnectionId) -> Result<(), SecretsError>;

    /// Made on first use and the same from then on.
    async fn seal_key(&self) -> Result<SealKey, SecretsError>;
}

/// The Keychain, or memory in a debug build started with `DATAWICKET_DEV_SECRETS=1`.
/// Unsigned builds get a Keychain prompt after every rebuild.
pub fn open() -> Arc<dyn Secrets> {
    #[cfg(debug_assertions)]
    if std::env::var_os("DATAWICKET_DEV_SECRETS").is_some_and(|value| value == "1") {
        return Arc::new(MemorySecrets::default());
    }
    Arc::new(KeychainSecrets::new(APP_NAME))
}
