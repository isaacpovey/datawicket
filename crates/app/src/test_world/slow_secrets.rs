use std::time::Duration;

use async_trait::async_trait;
use datawicket_core::connection::ConnectionId;
use datawicket_secrets::{MemorySecrets, SavedPassword, SealKey, Secrets, SecretsError};
use secrecy::SecretString;
use tokio::{sync::Mutex, time::sleep};

/// Takes a while to answer once it has saved its first password.
#[derive(Default)]
pub struct SlowSecrets {
    passwords: MemorySecrets,
    saved: Mutex<usize>,
}

#[async_trait]
impl Secrets for SlowSecrets {
    async fn get(&self, id: ConnectionId) -> Result<Option<SecretString>, SecretsError> {
        self.passwords.get(id).await
    }

    async fn set(&self, password: SavedPassword) -> Result<(), SecretsError> {
        self.passwords.set(password).await?;
        let mut saved = self.saved.lock().await;
        *saved += 1;
        let is_first = *saved == 1;
        drop(saved);
        if is_first {
            sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    async fn delete(&self, id: ConnectionId) -> Result<(), SecretsError> {
        self.passwords.delete(id).await
    }

    async fn seal_key(&self) -> Result<SealKey, SecretsError> {
        self.passwords.seal_key().await
    }
}
