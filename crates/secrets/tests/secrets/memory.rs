use datawicket_secrets::{MemorySecrets, Secrets};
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
