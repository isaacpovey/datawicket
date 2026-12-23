#[cfg(test)]
mod tests;

use std::path::PathBuf;

use datawicket_core::connection::HostPort;

use super::{
    SSH_PORT,
    config::{HostSettings, Proxy, SshConfig, expand_home, expand_tokens, port},
    known_hosts::RecordedKeys,
};
use crate::ConfigError;

const MAX_HOPS: usize = 8;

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
    pub recorded: RecordedKeys,
}

pub struct Planner<'a> {
    pub config: &'a SshConfig,
    pub known_hosts: &'a str,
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
    pub fn plan(&self, target: Destination) -> Result<Plan, ConfigError> {
        let mut nearest = target;
        let mut rest = Vec::new();
        loop {
            let settings = self.config.lookup(&nearest.host)?;
            let mut jumps = match settings.proxy.clone() {
                None | Some(Proxy::None) => Vec::new(),
                Some(Proxy::Jump(jumps)) => jumps,
                Some(Proxy::Command) => {
                    return Err(ConfigError::ProxyCommand { host: nearest.host });
                }
            }
            .into_iter();
            let hop = self.hop(nearest, settings)?;
            let Some(first) = jumps.next() else {
                rest.reverse();
                return Ok(Plan { first: hop, rest });
            };
            if rest.len() + 1 + jumps.len() >= MAX_HOPS {
                return Err(ConfigError::TooManyJumps);
            }
            rest.push(hop);
            for jump in jumps.rev() {
                let settings = self.config.lookup(&jump.host)?;
                rest.push(self.hop(jump, settings)?);
            }
            nearest = first;
        }
    }

    fn hop(&self, wanted: Destination, found: HostSettings) -> Result<Hop, ConfigError> {
        let user = wanted
            .user
            .or(found.user)
            .unwrap_or_else(|| self.config.local_user.clone());
        let expand = |text: &str, tokens: &[(char, &str)]| {
            expand_tokens(text, tokens).ok_or_else(|| ConfigError::UnknownToken {
                host: wanted.host.clone(),
            })
        };
        let host = match found.host_name {
            Some(name) => expand(&name, &[('h', &wanted.host)])?,
            None => wanted.host.clone(),
        };
        if !is_host_name(&host) {
            return Err(ConfigError::InvalidHost);
        }
        let home = &self.config.home;
        let key = match (wanted.key, found.identity_file) {
            (Some(key), _) => Some(key),
            (None, Some(file)) => {
                let tokens = [
                    ('d', &*home.to_string_lossy()),
                    ('h', &host),
                    ('r', &user),
                    ('u', &self.config.local_user),
                ];
                Some(expand_home(&expand(&file, &tokens)?, home))
            }
            (None, None) => None,
        };
        let address = HostPort {
            host,
            port: wanted.port.or(found.port).unwrap_or(SSH_PORT),
        };
        Ok(Hop {
            user,
            key,
            recorded: RecordedKeys::find(self.known_hosts, &address),
            address,
        })
    }
}

/// Also keeps anything out of the known hosts file that would add a line or a pattern to it.
fn is_host_name(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:%".contains(c))
}
