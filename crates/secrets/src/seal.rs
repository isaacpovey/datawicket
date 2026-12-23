use aws_lc_rs::{
    hmac::{self, HMAC_SHA256},
    rand,
};
use datawicket_core::seal::{Seal, Sealer};
use secrecy::{ExposeSecret, SecretBox, SecretSlice};

use crate::{SealKey, Secrets, SecretsError};

pub struct KeychainSealer {
    key: hmac::Key,
}

impl KeychainSealer {
    pub async fn load(secrets: &dyn Secrets) -> Result<Self, SecretsError> {
        let key = secrets.seal_key().await?;
        Ok(Self {
            key: hmac::Key::new(HMAC_SHA256, key.expose_secret()),
        })
    }
}

impl Sealer for KeychainSealer {
    fn seal(&self, content: &[u8]) -> Seal {
        Seal(hmac::sign(&self.key, content).as_ref().to_vec())
    }

    fn verify(&self, content: &[u8], seal: &Seal) -> bool {
        hmac::verify(&self.key, content, &seal.0).is_ok()
    }
}

/// A Keychain item that is never overwritten.
pub(crate) trait WriteOnce {
    fn read(&self) -> Result<Option<SecretSlice<u8>>, SecretsError>;

    /// Leaves an item that is already there as it is, and succeeds.
    fn add(&self, content: &[u8]) -> Result<(), SecretsError>;
}

/// Everything sealed with a replaced key looks tampered with, so this makes a key only when the
/// item is known to be missing. It returns what is saved, which may come from another first use.
pub(crate) fn read_or_make_seal_key(item: &impl WriteOnce) -> Result<SealKey, SecretsError> {
    let saved = match item.read()? {
        Some(saved) => saved,
        None => {
            item.add(new_seal_key()?.expose_secret())?;
            item.read()?.ok_or(SecretsError::Damaged)?
        }
    };
    SecretBox::try_init_with(|| saved.expose_secret().try_into()).or(Err(SecretsError::Damaged))
}

fn new_seal_key() -> Result<SealKey, SecretsError> {
    let mut filled = Ok(());
    let key = SecretBox::init_with_mut(|key: &mut [u8; 32]| filled = rand::fill(key));
    filled.or(Err(SecretsError::NoRandomness))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const EXISTING: [u8; 32] = [7; 32];
    const REFUSED: i32 = -25308;

    #[derive(Default)]
    struct FakeItem {
        saved: RefCell<Option<Vec<u8>>>,
        read_fails: bool,
        /// Saved by another first use, between this one's read and add.
        added_meanwhile: Option<[u8; 32]>,
    }

    impl WriteOnce for FakeItem {
        fn read(&self) -> Result<Option<SecretSlice<u8>>, SecretsError> {
            if self.read_fails {
                return Err(SecretsError::Keychain { code: REFUSED });
            }
            Ok(self.saved.borrow().clone().map(Into::into))
        }

        fn add(&self, content: &[u8]) -> Result<(), SecretsError> {
            let first = self
                .added_meanwhile
                .map_or(content.to_vec(), |key| key.to_vec());
            self.saved.borrow_mut().get_or_insert(first);
            Ok(())
        }
    }

    #[test]
    fn a_missing_key_is_made_once() {
        let item = FakeItem::default();
        let first = read_or_make_seal_key(&item).unwrap();
        let second = read_or_make_seal_key(&item).unwrap();
        assert_ne!(first.expose_secret(), &[0; 32]);
        assert_eq!(first.expose_secret(), second.expose_secret());
    }

    #[test]
    fn a_key_that_cannot_be_read_is_never_replaced() {
        let unreadable = FakeItem {
            saved: RefCell::new(Some(EXISTING.to_vec())),
            read_fails: true,
            ..FakeItem::default()
        };
        assert!(matches!(
            read_or_make_seal_key(&unreadable),
            Err(SecretsError::Keychain { code: REFUSED })
        ));
        assert_eq!(unreadable.saved.into_inner(), Some(EXISTING.to_vec()));

        let hidden = FakeItem {
            read_fails: true,
            ..FakeItem::default()
        };
        assert!(read_or_make_seal_key(&hidden).is_err());
        assert_eq!(hidden.saved.into_inner(), None);

        let damaged = FakeItem {
            saved: RefCell::new(Some(vec![7; 31])),
            ..FakeItem::default()
        };
        assert!(matches!(
            read_or_make_seal_key(&damaged),
            Err(SecretsError::Damaged)
        ));
        assert_eq!(damaged.saved.into_inner(), Some(vec![7; 31]));
    }

    #[test]
    fn two_first_uses_at_once_end_with_the_same_key() {
        let item = FakeItem {
            added_meanwhile: Some(EXISTING),
            ..FakeItem::default()
        };
        let key = read_or_make_seal_key(&item).unwrap();
        assert_eq!(key.expose_secret(), &EXISTING);
    }
}
