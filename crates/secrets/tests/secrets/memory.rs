use std::sync::Arc;

use datawicket_core::{
    connection::ConnectionId,
    engine::{Credentials, EngineError},
};
use datawicket_secrets::{KeychainCredentials, MemorySecrets, SavedPassword, Secrets};
use secrecy::ExposeSecret;

use crate::passwords::keeps_passwords_apart;

#[tokio::test]
async fn memory_keeps_passwords_and_the_same_seal_key_after_a_restart() {
    keeps_passwords_apart(&MemorySecrets::default()).await;
    let [before, after] = [MemorySecrets::default(), MemorySecrets::default()];
    assert_eq!(
        before.seal_key().await.unwrap().expose_secret(),
        after.seal_key().await.unwrap().expose_secret()
    );
}

#[tokio::test]
async fn credentials_give_the_saved_password() {
    let secrets = Arc::new(MemorySecrets::default());
    let connection = ConnectionId::generate();
    let credentials = KeychainCredentials {
        secrets: Arc::<MemorySecrets>::clone(&secrets),
        connection,
    };
    assert!(matches!(
        credentials.password().await,
        Err(EngineError::Driver(_))
    ));
    secrets
        .set(SavedPassword {
            connection,
            password: "hunter2".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        credentials.password().await.unwrap().expose_secret(),
        "hunter2"
    );
    assert!(matches!(
        credentials.aws_keys().await,
        Err(EngineError::Unsupported(_))
    ));
}
