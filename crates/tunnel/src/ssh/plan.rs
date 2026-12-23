#[cfg(test)]
mod tests;

use std::path::PathBuf;

use datawicket_core::connection::HostPort;

use super::{
    SSH_PORT,
    config::{HostSettings, Proxy, SshConfig, expand_home, expand_tokens, port},
    known_hosts::{KnownHosts, RecordedKeys, recorded_name},
};
use crate::{ConfigError, TunnelError};

const MAX_HOPS: usize = 8;
/// The longest name DNS allows.
const MAX_HOST_NAME_BYTES: usize = 253;

/// A host as typed, before the SSH config fills in the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Destination {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub key: Option<PathBuf>,
}

/// The SSH servers to go through, nearest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub first: Hop,
    pub rest: Vec<Hop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub address: HostPort,
    pub user: String,
    pub key: Option<PathBuf>,
    /// The name its key has in the known hosts files.
    pub recorded_name: String,
    pub recorded: RecordedKeys,
}

pub struct Planner<'a> {
    pub config: &'a SshConfig,
    pub known_hosts: &'a KnownHosts,
}

impl Destination {
    /// `[user@]host[:port]`, as `ProxyJump` writes it.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix("ssh://").unwrap_or(text);
        let (user, address) = match text.rsplit_once('@') {
            Some((user, address)) => (Some(user.to_owned()), address),
            None => (None, text),
        };
        let (host, port_text) = match address.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']')?;
                (host, after.strip_prefix(':'))
            }
            None => match address.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (address, None),
            },
        };
        Some(Self {
            host: host.to_owned(),
            user,
            port: match port_text {
                Some(text) => Some(port(text)?),
                None => None,
            },
            key: None,
        })
    }
}

impl Planner<'_> {
    /// Only the first host of a `ProxyJump` list uses its own `ProxyJump`, as
    /// in OpenSSH: the list already says how to reach the others.
    pub fn plan(&self, target: Destination) -> Result<Plan, TunnelError> {
        let mut nearest = target;
        let mut rest = Vec::new();
        loop {
            let settings = self.config.lookup(&nearest)?;
            let mut jumps = match settings.proxy.clone() {
                None | Some(Proxy::None) => Vec::new(),
                Some(Proxy::Jump(jumps)) => jumps,
                Some(Proxy::Command) => {
                    return Err(ConfigError::ProxyCommand { host: nearest.host }.into());
                }
            }
            .into_iter();
            let hop = self.hop(nearest, settings)?;
            let Some(first) = jumps.next() else {
                rest.reverse();
                return Ok(Plan { first: hop, rest });
            };
            if rest.len() + 1 + jumps.len() >= MAX_HOPS {
                return Err(ConfigError::TooManyJumps.into());
            }
            rest.push(hop);
            for jump in jumps.rev() {
                let settings = self.config.lookup(&jump)?;
                rest.push(self.hop(jump, settings)?);
            }
            nearest = first;
        }
    }

    fn hop(&self, wanted: Destination, found: HostSettings) -> Result<Hop, TunnelError> {
        let user = found.user.unwrap_or_else(|| self.config.local_user.clone());
        let host = host_name(found.host_name.unwrap_or_else(|| wanted.host.clone()))?;
        let alias = found.host_key_alias.map(host_name).transpose()?;
        let home = &self.config.home;
        let tokens = [
            ('d', &*home.to_string_lossy()),
            ('h', &host),
            ('k', alias.as_ref().unwrap_or(&wanted.host)),
            ('r', &user),
            ('u', &self.config.local_user),
        ];
        let path =
            |text: String| expand_tokens(&text, &tokens).map(|text| expand_home(&text, home));
        let unusable = || ConfigError::UnusablePath {
            host: wanted.host.clone(),
        };
        let key = match (wanted.key, found.identity_file) {
            (Some(key), _) => Some(key),
            (None, Some(file)) => Some(path(file).ok_or_else(unusable)?),
            (None, None) => None,
        };
        // A path that leads nowhere would be skipped, and a changed key with it.
        let files: Option<Vec<_>> = found
            .known_hosts_files
            .unwrap_or_default()
            .into_iter()
            .map(|file| path(file).filter(|path| path.is_absolute()))
            .collect();
        let known_hosts = self.known_hosts.read_with(&files.ok_or_else(unusable)?)?;
        let address = HostPort {
            host,
            port: found.port.unwrap_or(SSH_PORT),
        };
        let recorded_name = alias.unwrap_or_else(|| recorded_name(&address));
        Ok(Hop {
            recorded: RecordedKeys::find(&known_hosts, &recorded_name),
            recorded_name,
            user,
            key,
            address,
        })
    }
}

/// Also keeps anything out of the known hosts file that would add a line or a pattern to it.
fn host_name(name: String) -> Result<String, ConfigError> {
    let is_valid = (1..=MAX_HOST_NAME_BYTES).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:%".contains(c));
    is_valid.then_some(name).ok_or(ConfigError::InvalidHost)
}
