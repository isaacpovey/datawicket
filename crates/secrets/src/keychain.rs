use std::sync::Arc;

use async_trait::async_trait;
use core_foundation::data::CFData;
use datawicket_core::{APP_NAME, connection::ConnectionId};
use secrecy::{ExposeSecret, SecretSlice, SecretString};
use security_framework::{
    base::Error,
    item::{ItemAddOptions, ItemAddValue, ItemClass},
    passwords::{PasswordOptions, delete_generic_password, generic_password, set_generic_password},
};
use security_framework_sys::base::{errSecDuplicateItem, errSecItemNotFound};
use tokio::task::spawn_blocking;

use crate::{
    SavedPassword, SealKey, Secrets, SecretsError,
    seal::{WriteOnce, read_or_make_seal_key},
};

const SEAL_KEY_ACCOUNT: &str = "seal-key";

/// The Keychain, or memory in a debug build started with `DATAWICKET_DEV_SECRETS=1`.
/// Unsigned builds get a Keychain prompt after every rebuild.
pub fn open() -> Arc<dyn Secrets> {
    #[cfg(debug_assertions)]
    if std::env::var_os("DATAWICKET_DEV_SECRETS").is_some_and(|value| value == "1") {
        return Arc::new(crate::MemorySecrets::default());
    }
    Arc::new(KeychainSecrets::new(APP_NAME))
}

pub struct KeychainSecrets {
    service: String,
}

impl KeychainSecrets {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn item(&self, account: impl Into<String>) -> Item {
        Item {
            service: self.service.clone(),
            account: account.into(),
        }
    }

    fn password_item(&self, connection: ConnectionId) -> Item {
        self.item(connection.0.to_string())
    }
}

/// Its methods block, for as long as macOS waits for the user when it shows a prompt.
struct Item {
    service: String,
    account: String,
}

impl Item {
    fn write(&self, content: &[u8]) -> Result<(), SecretsError> {
        Ok(set_generic_password(&self.service, &self.account, content)?)
    }

    fn delete(&self) -> Result<(), SecretsError> {
        match delete_generic_password(&self.service, &self.account) {
            Err(error) if error.code() != errSecItemNotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

impl WriteOnce for Item {
    fn read(&self) -> Result<Option<SecretSlice<u8>>, SecretsError> {
        let options = PasswordOptions::new_generic_password(&self.service, &self.account);
        match generic_password(options) {
            Ok(content) => Ok(Some(content.into())),
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn add(&self, content: &[u8]) -> Result<(), SecretsError> {
        let added = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: CFData::from_buffer(content),
        })
        .set_service(&self.service)
        .set_account_name(&self.account)
        .add();
        match added {
            Err(error) if error.code() != errSecDuplicateItem => Err(error.into()),
            _ => Ok(()),
        }
    }
}

impl From<Error> for SecretsError {
    fn from(error: Error) -> Self {
        Self::Keychain { code: error.code() }
    }
}

#[async_trait]
impl Secrets for KeychainSecrets {
    async fn get(&self, connection: ConnectionId) -> Result<Option<SecretString>, SecretsError> {
        let item = self.password_item(connection);
        spawn_blocking(move || item.read())
            .await??
            .map(|saved| password_text(&saved))
            .transpose()
    }

    async fn set(&self, saved: SavedPassword) -> Result<(), SecretsError> {
        let item = self.password_item(saved.connection);
        spawn_blocking(move || item.write(saved.password.expose_secret().as_bytes())).await?
    }

    async fn delete(&self, connection: ConnectionId) -> Result<(), SecretsError> {
        let item = self.password_item(connection);
        spawn_blocking(move || item.delete()).await?
    }

    async fn seal_key(&self) -> Result<SealKey, SecretsError> {
        let item = self.item(SEAL_KEY_ACCOUNT);
        spawn_blocking(move || read_or_make_seal_key(&item)).await?
    }
}

fn password_text(saved: &SecretSlice<u8>) -> Result<SecretString, SecretsError> {
    str::from_utf8(saved.expose_secret())
        .map(SecretString::from)
        .or(Err(SecretsError::Damaged))
}
