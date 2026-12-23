#[cfg(test)]
mod tests;

use std::{
    fs::{DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use aws_lc_rs::hmac;
use datawicket_core::connection::HostPort;
use russh::keys::{
    HashAlg, PublicKey,
    ssh_key::{Algorithm, known_hosts::HostPatterns},
};

use super::{SSH_PORT, pattern::list_matches};
use crate::{TunnelError, file::read_text};

const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The key a server showed us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub(super) host: HostPort,
    /// Not the address when the SSH config has a `HostKeyAlias`.
    pub(super) recorded_name: String,
    pub(super) key: PublicKey,
}

impl HostKey {
    pub fn host(&self) -> &HostPort {
        &self.host
    }

    /// As `ssh-keygen -l` prints it: `SHA256:…`.
    pub fn fingerprint(&self) -> String {
        self.key.fingerprint(HashAlg::Sha256).to_string()
    }
}

/// What the known hosts file says about one host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedKeys {
    trusted: Vec<RecordedKey>,
    revoked: Vec<RecordedKey>,
}

/// Kept as written, so a key of a type we cannot read still counts as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedKey {
    kind: String,
    base64: String,
}

impl RecordedKeys {
    pub fn find(known_hosts: &str, name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let covering = known_hosts
            .lines()
            .filter_map(Line::parse)
            .filter(|line| line.covers(&name));
        let mut found = Self::default();
        for line in covering {
            match line.marker {
                None => found.trusted.push(line.key),
                Some("@revoked") => found.revoked.push(line.key),
                Some(_) => {}
            }
        }
        found
    }

    /// Any key on record that is not the one shown means the key changed,
    /// even when the two are of different types.
    pub fn verify(&self, shown: HostKey) -> Result<(), TunnelError> {
        let base64 = shown.key.to_openssh().map_err(russh::Error::from)?;
        let is_shown = |key: &RecordedKey| base64.split(' ').nth(1) == Some(&key.base64);
        let host = shown.host.host.clone();
        if self.revoked.iter().any(is_shown) {
            Err(TunnelError::HostKeyRevoked { host })
        } else if self.trusted.iter().any(is_shown) {
            Ok(())
        } else if self.trusted.is_empty() {
            Err(TunnelError::UnknownHost(Box::new(shown)))
        } else {
            Err(TunnelError::HostKeyChanged { host })
        }
    }

    /// Asks for the recorded types first. A server with several keys would
    /// otherwise show one that is not on record and look like it had changed.
    pub fn preferred(&self, algorithms: &[Algorithm]) -> Vec<Algorithm> {
        let is_recorded = |algorithm: &Algorithm| {
            let kind = if matches!(algorithm, Algorithm::Rsa { .. }) {
                "ssh-rsa"
            } else {
                algorithm.as_str()
            };
            self.trusted.iter().any(|key| key.kind == kind)
        };
        let (recorded, others): (Vec<_>, Vec<_>) =
            algorithms.iter().cloned().partition(is_recorded);
        [recorded, others].concat()
    }
}

struct Line<'a> {
    marker: Option<&'a str>,
    hosts: HostPatterns,
    key: RecordedKey,
}

impl<'a> Line<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut fields = line.split_ascii_whitespace().peekable();
        let marker = fields.next_if(|field| field.starts_with('@'));
        let hosts = fields.next().filter(|hosts| !hosts.starts_with('#'))?;
        Some(Self {
            marker,
            hosts: hosts.parse().ok()?,
            key: RecordedKey {
                kind: fields.next()?.to_owned(),
                base64: fields.next()?.to_owned(),
            },
        })
    }

    fn covers(&self, name: &str) -> bool {
        match &self.hosts {
            HostPatterns::Patterns(patterns) => {
                let patterns: Vec<_> = patterns.iter().map(|p| p.to_ascii_lowercase()).collect();
                list_matches(patterns.iter().map(String::as_str), name)
            }
            HostPatterns::HashedName { salt, hash } => {
                let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
                hmac::verify(&key, name.as_bytes(), hash).is_ok()
            }
        }
    }
}

pub fn recorded_name(host: &HostPort) -> String {
    match host.port {
        SSH_PORT => host.host.clone(),
        port => format!("[{}]:{port}", host.host),
    }
}

pub struct KnownHosts {
    path: PathBuf,
    appending: Mutex<()>,
}

impl KnownHosts {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            appending: Mutex::default(),
        }
    }

    fn read(&self) -> Result<String, TunnelError> {
        match read_text(&self.path, MAX_BYTES) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            read => read.map_err(|source| unusable(&self.path, source)),
        }
    }

    /// Also reads the files that `UserKnownHostsFile` names. Those may be
    /// missing, or `/dev/null`.
    pub fn read_with(&self, others: &[PathBuf]) -> Result<String, TunnelError> {
        others.iter().try_fold(self.read()?, |known_hosts, path| {
            let bytes_left =
                MAX_BYTES.saturating_sub(u64::try_from(known_hosts.len()).unwrap_or(u64::MAX));
            match read_text(path, bytes_left) {
                Ok(more) => Ok(format!("{known_hosts}\n{more}")),
                Err(error) if is_no_file(&error) => Ok(known_hosts),
                Err(source) => Err(unusable(path, source)),
            }
        })
    }

    /// Checks the file again, so trusting a key can never replace another one.
    pub fn trust(&self, key: HostKey) -> Result<(), TunnelError> {
        // Nothing is left half done when a thread panics while holding this.
        let _one_at_a_time = self
            .appending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let recorded = self.read()?;
        match RecordedKeys::find(&recorded, &key.recorded_name).verify(key) {
            Err(TunnelError::UnknownHost(key)) => self.append(&recorded, &key),
            already_decided => already_decided,
        }
    }

    fn append(&self, recorded: &str, key: &HostKey) -> Result<(), TunnelError> {
        let public_key = key.key.to_openssh().map_err(russh::Error::from)?;
        let separator = if recorded.is_empty() || recorded.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let line = format!("{separator}{} {public_key}\n", key.recorded_name);
        write_line(&self.path, &line).map_err(|source| unusable(&self.path, source))
    }
}

/// `read_text` calls anything but a regular file invalid input.
fn is_no_file(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidInput
    )
}

fn write_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?
        .write_all(line.as_bytes())
}

fn unusable(path: &Path, source: io::Error) -> TunnelError {
    TunnelError::KnownHosts {
        path: path.to_owned(),
        source,
    }
}
