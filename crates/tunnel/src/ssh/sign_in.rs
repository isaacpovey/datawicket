use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    str::from_utf8,
    sync::Arc,
};

use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey,
    agent::{AgentIdentity, client::AgentClient},
    decode_secret_key,
};
use secrecy::{ExposeSecret, SecretString};
use tokio::{sync::Mutex, task::spawn_blocking};

use super::{Session, plan::Hop};
use crate::{TunnelError, file::read_secret};

/// OpenSSH servers hang up after six tries by default. This leaves one for the key file.
const AGENT_TRIES: usize = 5;
const MAX_KEY_BYTES: usize = 64 * 1024;

pub struct SshKeys {
    agent: Option<PathBuf>,
    passphrases: Mutex<HashMap<PathBuf, SecretString>>,
}

pub struct UnlockKey {
    pub key: PathBuf,
    pub passphrase: SecretString,
}

impl SshKeys {
    pub fn new(agent: Option<PathBuf>) -> Self {
        Self {
            agent,
            passphrases: Mutex::default(),
        }
    }

    /// Remembers the passphrase if it opens the key.
    pub async fn unlock(&self, request: UnlockKey) -> Result<(), TunnelError> {
        let UnlockKey { key, passphrase } = request;
        load(key.clone(), Some(passphrase.clone())).await?;
        self.passphrases.lock().await.insert(key, passphrase);
        Ok(())
    }

    pub(super) async fn sign_in(
        &self,
        session: &mut Session,
        hop: &Hop,
    ) -> Result<(), TunnelError> {
        let signed_in = match (self.try_agent(session, &hop.user).await, &hop.key) {
            (Ok(true), _) => true,
            // Without a usable agent the key file may still do, as in OpenSSH.
            (_, Some(path)) => offer(session, &hop.user, self.open_key(path).await?).await?,
            (with_agent, None) => with_agent?,
        };
        if signed_in {
            Ok(())
        } else {
            Err(TunnelError::SignInRefused {
                host: hop.address.host.clone(),
            })
        }
    }

    async fn try_agent(&self, session: &mut Session, user: &str) -> Result<bool, TunnelError> {
        let Some(socket) = &self.agent else {
            return Ok(false);
        };
        let mut agent = AgentClient::connect_uds(socket).await?;
        let identities = agent.request_identities().await?;
        for key in identities
            .into_iter()
            .filter_map(plain_key)
            .take(AGENT_TRIES)
        {
            let hash = signature_hash(session, &key).await?;
            let result = session
                .authenticate_publickey_with(user, key, hash, &mut agent)
                .await;
            // An agent may decline to use one key, for example when the person
            // refuses its prompt, and still offer the next.
            if result.is_ok_and(|result| result.success()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn open_key(&self, path: &Path) -> Result<PrivateKey, TunnelError> {
        let passphrase = self.passphrases.lock().await.get(path).cloned();
        load(path.to_owned(), passphrase).await
    }
}

async fn offer(session: &mut Session, user: &str, key: PrivateKey) -> Result<bool, russh::Error> {
    let hash = signature_hash(session, key.public_key()).await?;
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
    Ok(session.authenticate_publickey(user, key).await?.success())
}

fn plain_key(identity: AgentIdentity) -> Option<PublicKey> {
    match identity {
        AgentIdentity::PublicKey { key, .. } => Some(key),
        AgentIdentity::Certificate { .. } => None,
    }
}

/// Only RSA keys have a choice. SHA-1 is never one of them.
async fn signature_hash(
    session: &Session,
    key: &PublicKey,
) -> Result<Option<HashAlg>, russh::Error> {
    if !matches!(key.algorithm(), Algorithm::Rsa { .. }) {
        return Ok(None);
    }
    let supported = session.best_supported_rsa_hash().await?;
    Ok(supported.flatten().or(Some(HashAlg::Sha256)))
}

/// Opening a protected key is slow on purpose, so it runs off the async threads.
async fn load(path: PathBuf, passphrase: Option<SecretString>) -> Result<PrivateKey, TunnelError> {
    spawn_blocking(move || read_key(path, passphrase.as_ref())).await?
}

fn read_key(key: PathBuf, passphrase: Option<&SecretString>) -> Result<PrivateKey, TunnelError> {
    let Ok(bytes) = read_secret(&key, MAX_KEY_BYTES) else {
        return Err(TunnelError::UnreadableKey { key });
    };
    let Ok(text) = from_utf8(bytes.expose_secret()) else {
        return Err(TunnelError::UnreadableKey { key });
    };
    match (decode_secret_key(text, None), passphrase) {
        (Ok(opened), _) => Ok(opened),
        (Err(russh::keys::Error::KeyIsEncrypted), None) => {
            Err(TunnelError::KeyNeedsPassphrase { key })
        }
        (Err(russh::keys::Error::KeyIsEncrypted), Some(passphrase)) => {
            decode_secret_key(text, Some(passphrase.expose_secret()))
                .or(Err(TunnelError::WrongPassphrase { key }))
        }
        (Err(_), _) => Err(TunnelError::UnreadableKey { key }),
    }
}
