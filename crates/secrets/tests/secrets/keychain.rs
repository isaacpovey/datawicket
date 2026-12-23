use datawicket_secrets::{KeychainSecrets, Secrets};
use secrecy::ExposeSecret;
use security_framework::{
    item::{ItemClass, ItemSearchOptions},
    os::macos::keychain::SecKeychain,
};
use uuid::Uuid;

use crate::passwords::keeps_passwords_apart;

struct TestKeychain {
    service: String,
}

impl Drop for TestKeychain {
    fn drop(&mut self) {
        while ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(&self.service)
            .delete()
            .is_ok()
        {}
    }
}

#[tokio::test]
#[ignore = "needs an unlocked login Keychain"]
async fn the_keychain_keeps_passwords_and_one_seal_key() {
    let _no_prompts = SecKeychain::disable_user_interaction().unwrap();
    let keychain = TestKeychain {
        service: format!("datawicket-test-{}", Uuid::now_v7()),
    };
    let secrets = KeychainSecrets::new(&keychain.service);
    keeps_passwords_apart(&secrets).await;

    let (first, second) = tokio::join!(secrets.seal_key(), secrets.seal_key());
    let later = secrets.seal_key().await.unwrap();
    assert_eq!(first.unwrap().expose_secret(), later.expose_secret());
    assert_eq!(second.unwrap().expose_secret(), later.expose_secret());
}
