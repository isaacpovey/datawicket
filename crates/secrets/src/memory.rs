use std::collections::HashMap;

use async_trait::async_trait;
use datawicket_core::connection::ConnectionId;
use secrecy::{SecretBox, SecretString};
use tokio::sync::Mutex;

use crate::{SavedPassword, SealKey, Secrets, SecretsError};

/// Not a secret. It is the same in every run, or saved connections would look tampered with after
/// each restart of a debug build.
const DEV_SEAL_KEY: [u8; 32] = *b"NOT SECRET debug builds only 000";

/// Forgets its passwords when it is dropped. Does not exist in release builds.
#[derive(Default)]
pub struct MemorySecrets {
    passwords: Mutex<HashMap<ConnectionId, SecretString>>,
}

#[async_trait]
impl Secrets for MemorySecrets {
    async fn get(&self, connection: ConnectionId) -> Result<Option<SecretString>, SecretsError> {
        Ok(self.passwords.lock().await.get(&connection).cloned())
    }

    async fn set(&self, saved: SavedPassword) -> Result<(), SecretsError> {
        self.passwords
            .lock()
            .await
            .insert(saved.connection, saved.password);
        Ok(())
    }

    async fn delete(&self, connection: ConnectionId) -> Result<(), SecretsError> {
        self.passwords.lock().await.remove(&connection);
        Ok(())
    }

    async fn seal_key(&self) -> Result<SealKey, SecretsError> {
        Ok(SecretBox::new(Box::new(DEV_SEAL_KEY)))
    }
}
