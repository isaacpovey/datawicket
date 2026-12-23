use async_trait::async_trait;
use datawicket_core::{
    connection::ConnectionId,
    seal::{Seal, Sealer},
};
use datawicket_secrets::{KeychainSealer, SavedPassword, SealKey, Secrets, SecretsError};
use secrecy::{SecretBox, SecretString};

struct FixedKey(u8);

#[async_trait]
impl Secrets for FixedKey {
    async fn get(&self, _: ConnectionId) -> Result<Option<SecretString>, SecretsError> {
        Ok(None)
    }

    async fn set(&self, _: SavedPassword) -> Result<(), SecretsError> {
        Ok(())
    }

    async fn delete(&self, _: ConnectionId) -> Result<(), SecretsError> {
        Ok(())
    }

    async fn seal_key(&self) -> Result<SealKey, SecretsError> {
        Ok(SecretBox::new(Box::new([self.0; 32])))
    }
}

/// Expected value from `openssl dgst -sha256 -mac HMAC -macopt hexkey:0b0b…`.
#[tokio::test]
async fn a_seal_is_hmac_sha256_of_the_content() {
    let sealer = KeychainSealer::load(&FixedKey(0x0b)).await.unwrap();
    let Seal(bytes) = sealer.seal(b"Hi There");
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        hex,
        "198a607eb44bfbc69903a0f1cf2bbdc5ba0aa3f3d9ae3c1c7a3b1696a0b68cf7"
    );
}

#[tokio::test]
async fn a_seal_only_fits_the_same_content_and_key() {
    let sealer = KeychainSealer::load(&FixedKey(1)).await.unwrap();
    let other_key = KeychainSealer::load(&FixedKey(2)).await.unwrap();
    let seal = sealer.seal(b"read: allow");
    assert!(sealer.verify(b"read: allow", &seal));
    assert!(!sealer.verify(b"high: allow", &seal));
    assert!(!other_key.verify(b"read: allow", &seal));
    assert!(!sealer.verify(b"read: allow", &Seal(Vec::new())));
    assert!(!sealer.verify(b"read: allow", &Seal(seal.0[..31].to_vec())));
}
