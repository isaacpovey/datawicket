use std::{io, path::PathBuf, time::Duration};

use crate::ssh::HostKey;

#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    /// Show the fingerprint. If the person accepts it, pass the key to `Tunnels::trust_host`.
    #[error("the SSH host key of {} is not known", .0.host().host)]
    UnknownHost(Box<HostKey>),
    #[error("the SSH host key of {host} is not the one on record")]
    HostKeyChanged { host: String },
    #[error("the SSH host key of {host} was revoked")]
    HostKeyRevoked { host: String },
    /// Ask for the passphrase, pass it to `Tunnels::unlock_key`, then open again.
    #[error("the SSH key {} needs its passphrase", key.display())]
    KeyNeedsPassphrase { key: PathBuf },
    #[error("the passphrase does not open the SSH key {}", key.display())]
    WrongPassphrase { key: PathBuf },
    #[error("cannot read the SSH key {}", key.display())]
    UnreadableKey { key: PathBuf },
    #[error("the SSH agent did not answer")]
    Agent(#[from] russh::keys::Error),
    #[error("{host} refused the SSH sign-in")]
    SignInRefused { host: String },
    #[error("cannot reach {host}")]
    Unreachable { host: String },
    #[error("the SSH connection failed")]
    Ssh(#[from] russh::Error),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot use the known hosts file {}", path.display())]
    KnownHosts { path: PathBuf, source: io::Error },
    #[error("{0} is not installed")]
    MissingTool(&'static str),
    #[error("the AWS session for {profile} has expired")]
    AwsSessionExpired { profile: String },
    #[error("the AWS session ended before the tunnel was ready")]
    SessionEnded,
    #[error("another program took the port meant for the AWS session")]
    PortTaken,
    #[error("cannot check which program holds the port of the AWS session")]
    PortCheck(#[source] io::Error),
    #[error("cannot run the aws command")]
    Command(#[source] io::Error),
    #[error("cannot open a local socket")]
    LocalSocket(#[source] io::Error),
    #[error("the tunnel was not ready after {0:?}")]
    TimedOut(Duration),
    #[error("the app is shutting down")]
    ShuttingDown(#[from] tokio::task::JoinError),
}

/// Something in the SSH config that would make the tunnel take the wrong route.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("line {line} of {} is not valid", path.display())]
    Malformed { path: PathBuf, line: usize },
    /// `Match exec` and similar. Checking them would mean running a command.
    #[error("line {line} of {} depends on a condition DataWicket does not check", path.display())]
    Conditional { path: PathBuf, line: usize },
    #[error("{host} uses ProxyCommand, which DataWicket does not run")]
    ProxyCommand { host: String },
    #[error("the SSH config of {host} has a path DataWicket cannot work out")]
    UnusablePath { host: String },
    #[error("the SSH host name is not valid")]
    InvalidHost,
    #[error("the route goes through too many SSH hosts")]
    TooManyJumps,
}
