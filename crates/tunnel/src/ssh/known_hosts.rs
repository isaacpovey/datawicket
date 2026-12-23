#[cfg(test)]
mod tests;

use std::{
    fs::{DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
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
    pub fn find(known_hosts: &str, host: &HostPort) -> Self {
        let name = recorded_name(host).to_ascii_lowercase();
        let lines = || {
            known_hosts
                .lines()
                .filter_map(Line::parse)
                .filter(|line| line.covers(&name))
        };
        Self {
            trusted: lines()
                .filter(|line| line.marker.is_none())
                .map(|line| line.key)
                .collect(),
            revoked: lines()
                .filter(|line| line.marker == Some("@revoked"))
                .map(|line| line.key)
                .collect(),
        }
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

fn recorded_name(host: &HostPort) -> String {
    match host.port {
        SSH_PORT => host.host.clone(),
        port => format!("[{}]:{port}", host.host),
    }
}

pub fn read(path: &Path) -> Result<String, TunnelError> {
    match read_text(path, MAX_BYTES) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => read.map_err(|source| unusable(path, source)),
    }
}

/// Checks the file again, so trusting a key can never replace another one.
pub fn trust(path: &Path, key: HostKey) -> Result<(), TunnelError> {
    let recorded = read(path)?;
    match RecordedKeys::find(&recorded, &key.host).verify(key) {
        Err(TunnelError::UnknownHost(key)) => append(path, &recorded, &key),
        already_decided => already_decided,
    }
}

fn append(path: &Path, recorded: &str, key: &HostKey) -> Result<(), TunnelError> {
    let public_key = key.key.to_openssh().map_err(russh::Error::from)?;
    let separator = if recorded.is_empty() || recorded.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let line = format!("{separator}{} {public_key}\n", recorded_name(&key.host));
    write_line(path, &line).map_err(|source| unusable(path, source))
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
